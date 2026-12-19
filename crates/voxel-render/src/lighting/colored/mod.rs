//! Colored block light: the occupancy of the cells around the eye, which the render world
//! floods with the colors of the light sources in it. Block light keeps its brightness from
//! the world's light levels; the flood only colors it.

use std::collections::HashMap;
use std::sync::Arc;

use bevy::prelude::*;
use bevy::render::extract_resource::ExtractResource;
use typed_builder::TypedBuilder;
use voxel_block::{BlockId, BlockRegistry};
use voxel_chunk::{Chunk, ChunkPos, LocalPos};

mod flood;
mod volume;

pub(crate) use flood::ColoredLightFlood;
pub use volume::ColoredLightImage;

/// What colored light needs of a block state.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StateLight {
    /// Whether the state fills its cell, stopping light.
    pub occluder: bool,
    /// Block light level (0..=15) the state emits.
    pub level: u8,
    /// Linear color of the light it emits.
    pub color: Vec3,
}

/// The occupancy code of every block state, by [`BlockId`]: 0 lets light through, 1 stops it,
/// and `2 + i` emits palette entry `i`; and the palette of light source values.
#[derive(Clone, Debug)]
pub struct LightCodes {
    codes: Arc<[u8]>,
    palette: Arc<[Vec4]>,
    /// The occupancy of a chunk that lets light through everywhere, shared by every chunk
    /// the volume holds no data for.
    clear: Arc<[u8]>,
}

impl LightCodes {
    /// Code of cells that let light through.
    pub const CLEAR: u8 = 0;
    /// Code of cells that stop light.
    pub const OCCLUDER: u8 = 1;
    /// First source code.
    const FIRST_SOURCE: u8 = 2;
    /// Scale of source values: the flood loses about half a source's light per block, and
    /// half floats keep it only above about 6e-5, so unscaled sources would fade to nothing
    /// within 12 blocks, before their light level does. Sources reach about 15 times their
    /// value where light gathers, far below the half float limit.
    pub const SOURCE_SCALE: f32 = 1000.;

    /// Codes by [`BlockId`].
    #[must_use]
    pub fn codes(&self) -> &[u8] {
        &self.codes
    }

    /// The occupancy of `chunk`'s cells in chunk storage order (x, then z, then y).
    #[must_use]
    pub fn encode(&self, chunk: &Chunk) -> Arc<[u8]> {
        let code = |id: BlockId| {
            self.codes
                .get(usize::from(id.0))
                .copied()
                .unwrap_or(Self::CLEAR)
        };
        match chunk.uniform() {
            Some(id) if code(id) == Self::CLEAR => Arc::clone(&self.clear),
            Some(id) => std::iter::repeat_n(code(id), Chunk::VOLUME).collect(),
            None => (0..Chunk::VOLUME)
                .filter_map(LocalPos::from_index)
                .map(|cell| code(chunk.get(cell)))
                .collect(),
        }
    }

    /// The occupancy of a chunk that lets light through everywhere, as for chunks not loaded
    /// yet, so the light of a chunk that left its place in the volume does not linger.
    #[must_use]
    pub fn clear_chunk(&self) -> Arc<[u8]> {
        Arc::clone(&self.clear)
    }

    /// Light source values by source code minus 2: color² × level / 15 ×
    /// [`Self::SOURCE_SCALE`].
    #[must_use]
    pub fn palette(&self) -> &Arc<[Vec4]> {
        &self.palette
    }
}

impl FromIterator<StateLight> for LightCodes {
    /// Codes the states in order. Each distinct light source value takes a palette entry, so
    /// the states of one source, such as a torch's facings, share it; past the 254 codes a
    /// byte holds, the remaining sources share the last entry, with a warning.
    fn from_iter<I: IntoIterator<Item = StateLight>>(states: I) -> Self {
        let mut palette: Vec<Vec4> = Vec::new();
        let mut clamped = 0usize;
        let codes = states
            .into_iter()
            .map(|state| {
                if state.level == 0 {
                    return if state.occluder {
                        Self::OCCLUDER
                    } else {
                        Self::CLEAR
                    };
                }
                // Squared, as the shaders read the square root of the flooded light: a lone
                // source then shows exactly its authored color.
                let value = (state.color
                    * state.color
                    * (f32::from(state.level) / 15.)
                    * Self::SOURCE_SCALE)
                    .extend(0.);
                let room = usize::from(u8::MAX - Self::FIRST_SOURCE);
                let entry = match palette.iter().position(|v| *v == value) {
                    Some(entry) => entry,
                    None if palette.len() <= room => {
                        palette.push(value);
                        palette.len() - 1
                    },
                    None => {
                        clamped += 1;
                        room
                    },
                };
                // The palette holds at most `room + 1` entries, so the code fits a byte.
                Self::FIRST_SOURCE
                    + u8::try_from(entry)
                        .unwrap_or(u8::MAX - Self::FIRST_SOURCE)
            })
            .collect();
        if clamped > 0 {
            tracing::warn!(
                "colored light: {} light-emitting states beyond the 254 colors share the last one",
                clamped
            );
        }
        Self {
            codes,
            palette: palette.into(),
            clear: std::iter::repeat_n(Self::CLEAR, Chunk::VOLUME).collect(),
        }
    }
}

impl From<&BlockRegistry> for LightCodes {
    /// Codes every state of `blocks`: full occluders stop light, as they stop block light.
    fn from(blocks: &BlockRegistry) -> Self {
        (0..blocks.state_count())
            .map(|index| {
                let id = BlockId(u16::try_from(index).unwrap_or(u16::MAX));
                StateLight {
                    occluder: blocks.state(id).is_full_occluder(),
                    level: blocks.emissions().level(id),
                    color: blocks.light_color(id),
                }
            })
            .collect()
    }
}

/// The cells of the colored light volume around the eye and the chunks waiting for upload.
/// Present only while colored light is on.
#[derive(Debug, Resource, TypedBuilder)]
pub struct ColoredLightVolume {
    /// Cells of the volume along world x, y and z, whole chunks on every axis.
    extent: UVec3,
    /// The chunk corner the window is centered on, once the eye placed it.
    #[builder(default)]
    corner: Option<IVec3>,
    /// The codes the chunks are written with.
    codes: LightCodes,
    /// Chunk occupancy waiting for upload, by chunk position.
    #[builder(default)]
    pending: HashMap<IVec3, Arc<[u8]>>,
    /// Block emitters indexed once per occupancy update. Empty chunks cost no storage.
    #[builder(default)]
    sources: HashMap<IVec3, Vec<(u16, u8)>>,
    /// Whether the window jumped too far to keep any light, so the render world clears it.
    #[builder(default)]
    reset: bool,
}

/// The chunks one frame uploads, extracted to the render world.
#[derive(Clone, Debug, Default, ExtractResource, Resource)]
#[extract_app(bevy::render::RenderApp)]
pub struct ColoredLightUploads {
    /// Whether the volume's light must be cleared first.
    pub reset: bool,
    /// Chunk positions and their occupancy, in chunk storage order (x, then z, then y).
    pub chunks: Vec<(IVec3, Arc<[u8]>)>,
}

impl ColoredLightVolume {
    /// A volume of `extent` cells coding cells by the states of `blocks`, not yet placed.
    #[must_use]
    pub fn new(extent: UVec3, blocks: &BlockRegistry) -> Self {
        Self::builder()
            .extent(extent)
            .codes(LightCodes::from(blocks))
            .build()
    }

    /// The codes chunks are written with.
    #[must_use]
    pub fn codes(&self) -> &LightCodes {
        &self.codes
    }

    /// Cells of the volume along world x, y and z.
    #[must_use]
    pub fn extent(&self) -> UVec3 {
        self.extent
    }

    /// The chunk corner the window is centered on, once placed.
    #[must_use]
    pub fn corner(&self) -> Option<IVec3> {
        self.corner
    }

    /// Chunks from the center to the window's edge on each axis.
    fn half(&self) -> IVec3 {
        self.extent.as_ivec3() / (2 * Chunk::SIZE)
    }

    /// The chunks of the window centered on `corner`, as a half-open range, cut to the
    /// world's chunk rows.
    fn window(&self, corner: IVec3) -> (IVec3, IVec3) {
        let half = self.half();
        let mut min = corner - half;
        let mut max = corner + half;
        min.y = min.y.max(ChunkPos::MIN_Y);
        max.y = max.y.min(ChunkPos::MAX_Y);
        (min, max)
    }

    /// The world cells of the window, as its lowest cell and its size, once placed. The
    /// window is cut to the world's chunk rows, so it may be lower than the volume.
    #[must_use]
    pub fn window_cells(&self) -> Option<(IVec3, IVec3)> {
        let (min, max) = self.window(self.corner?);
        Some((min * Chunk::SIZE, (max - min) * Chunk::SIZE))
    }

    /// Whether `chunk` lies inside the window.
    #[must_use]
    pub fn contains(&self, chunk: IVec3) -> bool {
        self.corner.is_some_and(|corner| {
            let (min, max) = self.window(corner);
            chunk.cmpge(min).all() && chunk.cmplt(max).all()
        })
    }

    /// Centers the window on the chunk corner nearest the eye at `eye` and returns the chunks
    /// whose occupancy must now be written: those newly inside, or every chunk of the window
    /// after a jump of more than half the window on some axis, which also drops the pending
    /// chunks and clears the light.
    pub fn recenter(&mut self, eye: Vec3) -> Vec<IVec3> {
        let corner = (eye / Chunk::SIZE as f32).round().as_ivec3();
        let previous = self.corner.replace(corner);
        if previous == Some(corner) {
            return Vec::new();
        }
        let far = previous
            .is_none_or(|old| (corner - old).abs().cmpgt(self.half()).any());
        if far {
            self.pending.clear();
            self.sources.clear();
            self.reset = true;
        }
        let (min, max) = self.window(corner);
        if !far {
            // Chunks that left the window have nowhere to go.
            self.sources.retain(|chunk, _| {
                chunk.cmpge(min).all() && chunk.cmplt(max).all()
            });
            self.pending.retain(|chunk, _| {
                chunk.cmpge(min).all() && chunk.cmplt(max).all()
            });
        }
        let old = previous.filter(|_| !far).map(|old| self.window(old));
        let mut chunks = Vec::new();
        for y in min.y..max.y {
            for z in min.z..max.z {
                for x in min.x..max.x {
                    let chunk = IVec3::new(x, y, z);
                    let kept = old.is_some_and(|(lo, hi)| {
                        chunk.cmpge(lo).all() && chunk.cmplt(hi).all()
                    });
                    if !kept {
                        chunks.push(chunk);
                    }
                }
            }
        }
        chunks
    }

    /// Queues `cells`, the codes of `chunk`'s 32³ cells in chunk storage order (x, then z,
    /// then y), for upload while the chunk lies in the window.
    pub fn write_chunk(&mut self, chunk: IVec3, cells: Arc<[u8]>) {
        if self.contains(chunk) {
            let mut sources = Vec::new();
            if !Arc::ptr_eq(&cells, &self.codes.clear) {
                for (index, &code) in cells.iter().enumerate() {
                    if code >= LightCodes::FIRST_SOURCE
                        && let Ok(local) = u16::try_from(index)
                    {
                        sources.push((local, code));
                    }
                }
            }
            if sources.is_empty() {
                self.sources.remove(&chunk);
            } else {
                self.sources.insert(chunk, sources);
            }
            self.pending.insert(chunk, cells);
        }
    }

    /// Select the nearest shadow caster among already resident sources. A
    /// one-block preference for the previous source avoids flicker at bisectors.
    /// Lexicographic tie-breaking keeps equal distances independent of hashing.
    pub(super) fn nearest(
        &self,
        eye: Vec3,
        previous: Option<Vec3>,
    ) -> Option<(Vec3, Vec3)> {
        let mut best: Option<(f32, IVec3, u8)> = None;
        for (&chunk, entries) in &self.sources {
            let origin = ChunkPos(chunk).origin();
            let closest = eye
                .clamp(origin.as_vec3(), origin.as_vec3() + Chunk::SIZE as f32);
            if eye.distance_squared(closest) >= 18. * 18. {
                continue;
            }
            for &(index, code) in entries {
                let Some(local) = LocalPos::from_index(usize::from(index))
                else {
                    continue;
                };
                let cell = origin + local.as_ivec3();
                let point = cell.as_vec3() + 0.5;
                let distance = point.distance(eye);
                if distance >= 18. {
                    continue;
                }
                let score = if previous == Some(point) {
                    distance - 1.
                } else {
                    distance
                };
                if best.is_none_or(|(min, other, _)| {
                    (score, cell.to_array()) < (min, other.to_array())
                }) {
                    best = Some((score, cell, code));
                }
            }
        }
        let (_, cell, code) = best?;
        let radiance = self
            .codes
            .palette
            .get(usize::from(code - LightCodes::FIRST_SOURCE))?
            .truncate();
        let tint = (radiance / LightCodes::SOURCE_SCALE).map(f32::sqrt);
        Some((cell.as_vec3() + 0.5, tint))
    }

    /// Takes this frame's uploads, leaving nothing pending.
    fn take_uploads(&mut self) -> ColoredLightUploads {
        ColoredLightUploads {
            reset: std::mem::take(&mut self.reset),
            chunks: self.pending.drain().collect(),
        }
    }

    /// Inserts a volume of the extent the options ask for, coded from the content's blocks, or
    /// removes it while colored light is off; a volume of the right extent stays while the
    /// blocks stay the same.
    pub(crate) fn follow_options(
        mut commands: Commands<'_, '_>,
        options: Res<'_, crate::ShaderOptions>,
        blocks: Res<'_, voxel_assets::Blocks>,
        volume: Option<Res<'_, Self>>,
    ) {
        let wanted = options.lighting.colored_light.extent();
        if volume.as_ref().map(|volume| volume.extent) == wanted
            && !blocks.is_changed()
        {
            return;
        }
        match wanted {
            Some(extent) => {
                commands.insert_resource(Self::new(extent, &blocks.0));
            },
            None => commands.remove_resource::<Self>(),
        }
        tracing::info!("colored light volume now {:?}", wanted);
    }

    /// Moves the pending chunks into this frame's [`ColoredLightUploads`], which the render
    /// world extracts; empty while colored light is off.
    pub fn drain(
        volume: Option<ResMut<'_, Self>>,
        mut uploads: ResMut<'_, ColoredLightUploads>,
    ) {
        *uploads = volume
            .map(|mut volume| volume.take_uploads())
            .unwrap_or_default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A near volume coding `states`.
    fn volume(states: &[StateLight]) -> ColoredLightVolume {
        ColoredLightVolume::builder()
            .extent(UVec3::new(128, 64, 128))
            .codes(states.iter().copied().collect())
            .build()
    }

    /// A state that neither stops nor emits light.
    const CLEAR: StateLight = StateLight {
        occluder: false,
        level: 0,
        color: Vec3::ONE,
    };

    /// Clear states code 0, occluders 1 and sources a palette entry of their scaled color,
    /// even sources that fill their cell, which share the entry of an equal light.
    #[test]
    fn codes_separate_clear_occluders_and_sources() {
        let torch = StateLight {
            occluder: false,
            level: 15,
            color: Vec3::new(1., 0.5, 0.25),
        };
        let lamp = StateLight {
            occluder: true,
            ..torch
        };
        let stone = StateLight {
            occluder: true,
            ..CLEAR
        };
        let codes: LightCodes =
            [CLEAR, stone, torch, lamp].into_iter().collect();
        assert_eq!(codes.codes(), &[0, 1, 2, 2]);
        assert_eq!(codes.palette()[0], Vec4::new(1000., 250., 62.5, 0.));
    }

    /// Sources beyond the 254 codes a byte holds share the last color.
    #[test]
    fn palette_clamps_extra_sources() {
        let sources = (0..300).map(|i| StateLight {
            occluder: false,
            level: 15,
            color: Vec3::splat(i as f32),
        });
        let codes: LightCodes = sources.collect();
        assert_eq!(codes.palette().len(), 254);
        assert_eq!(codes.codes()[253], 255);
        assert_eq!(codes.codes()[299], 255);
    }

    /// The window centers on the chunk corner nearest the eye.
    #[test]
    fn window_centers_on_the_nearest_chunk_corner() {
        let mut volume = volume(&[CLEAR]);
        volume.recenter(Vec3::new(40., 70., -10.));
        assert_eq!(volume.corner(), Some(IVec3::new(1, 2, 0)));
        assert!(volume.contains(IVec3::new(-1, 1, -2)));
        assert!(volume.contains(IVec3::new(2, 2, 1)));
        assert!(!volume.contains(IVec3::new(3, 2, 0)));
        assert!(!volume.contains(IVec3::new(1, 3, 0)));
    }

    /// Moving to the next corner returns only the slab of chunks newly inside.
    #[test]
    fn recenter_returns_new_slabs_only() {
        let mut volume = volume(&[CLEAR]);
        assert_eq!(volume.recenter(Vec3::new(40., 70., -10.)).len(), 4 * 2 * 4);
        assert!(volume.take_uploads().reset);
        let slab = volume.recenter(Vec3::new(72., 70., -10.));
        assert_eq!(slab.len(), 2 * 4);
        assert!(slab.iter().all(|chunk| chunk.x == 3));
        assert!(!volume.take_uploads().reset);
        assert!(volume.recenter(Vec3::new(75., 70., -10.)).is_empty());
    }

    /// A jump far beyond the window returns all of it, drops what was pending and clears
    /// the light.
    #[test]
    fn jumping_far_resets_the_volume() {
        let mut volume = volume(&[CLEAR]);
        // Stay high enough that the floor of the world never cuts the window.
        volume.recenter(Vec3::new(0., 64., 0.));
        volume.take_uploads();
        volume.write_chunk(IVec3::new(0, 2, 0), Arc::from([0u8; 4]));
        let all = volume.recenter(Vec3::new(3200., 64., 0.));
        assert_eq!(all.len(), 4 * 2 * 4);
        let uploads = volume.take_uploads();
        assert!(uploads.reset);
        assert!(uploads.chunks.is_empty());
    }

    /// States emitting the same light share one palette entry.
    #[test]
    fn equal_sources_share_a_color() {
        let torch = StateLight {
            occluder: false,
            level: 14,
            color: Vec3::new(1., 0.55, 0.25),
        };
        let codes: LightCodes =
            [CLEAR, torch, torch, torch].into_iter().collect();
        assert_eq!(codes.codes(), &[0, 2, 2, 2]);
        assert_eq!(codes.palette().len(), 1);
    }

    /// Chunks encode in storage order, and clear chunks of one block share one occupancy.
    #[test]
    fn chunks_encode_in_storage_order() {
        let stone = StateLight {
            occluder: true,
            ..CLEAR
        };
        let codes: LightCodes = [CLEAR, stone].into_iter().collect();
        let cell = LocalPos::from_index(1 + 32 * 3 + 1024 * 2).expect("cell");
        let chunk = Chunk::from_fn(|p| BlockId(u16::from(p == cell)));
        let cells = codes.encode(&chunk);
        assert_eq!(cells[cell.index()], LightCodes::OCCLUDER);
        assert_eq!(cells.iter().filter(|c| **c != 0).count(), 1);
        let air = Chunk::Uniform(BlockId::AIR);
        assert!(Arc::ptr_eq(&codes.encode(&air), &codes.clear_chunk()));
        let rock = codes.encode(&Chunk::Uniform(BlockId(1)));
        assert!(rock.iter().all(|c| *c == LightCodes::OCCLUDER));
    }

    /// Two nearby sources are chosen stably as the eye moves. Air updates and
    /// long jumps evict the shadow candidates as well as their flood data.
    #[test]
    fn shadow_focus_uses_resident_emitters_with_hysteresis() {
        let torch = StateLight {
            level: 15,
            color: Vec3::new(1., 0.3, 0.1),
            occluder: false,
        };
        let mut volume = volume(&[CLEAR, torch]);
        volume.recenter(Vec3::ZERO);
        let emitters = Chunk::from_fn(|cell| {
            BlockId(u16::from(matches!(cell.index(), 0 | 4)))
        });
        let codes = volume.codes().encode(&emitters);
        volume.write_chunk(IVec3::ZERO, codes);
        let first = Vec3::splat(0.5);
        let last = first + 4. * Vec3::X;
        let at = |x| Vec3::new(x, 0.5, 0.5);
        let (light, color) = volume.nearest(at(2.5), None).unwrap();
        assert_eq!(light, first);
        assert!(color.abs_diff_eq(torch.color, 1e-5));
        assert_eq!(volume.nearest(at(2.7), Some(first)).unwrap().0, first);
        assert_eq!(volume.nearest(at(3.5), Some(first)).unwrap().0, last);
        assert!(volume.nearest(at(40.), None).is_none());
        volume.write_chunk(IVec3::ZERO, volume.codes().clear_chunk());
        assert!(volume.nearest(at(2.5), None).is_none());
        volume.write_chunk(IVec3::ZERO, volume.codes().encode(&emitters));
        volume.recenter(Vec3::splat(-2000.));
        assert!(volume.nearest(at(2.5), None).is_none());
    }

    /// Draining hands over the pending chunks once; chunks outside the window never queue.
    #[test]
    fn drain_empties_the_pending_chunks() {
        let mut volume = volume(&[CLEAR]);
        volume.recenter(Vec3::ZERO);
        volume.take_uploads();
        volume.write_chunk(IVec3::ZERO, Arc::from([0u8; 4]));
        volume.write_chunk(IVec3::new(9, 0, 0), Arc::from([0u8; 4]));
        let uploads = volume.take_uploads();
        assert_eq!(uploads.chunks.len(), 1);
        assert!(volume.take_uploads().chunks.is_empty());
    }
}
