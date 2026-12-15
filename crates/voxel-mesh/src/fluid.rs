//! Vanilla `LiquidBlockRenderer`: fluid surfaces sloped by per-corner averaged heights.

use std::cell::Cell;

use glam::{IVec3, Vec2, Vec3, Vec3Swizzles};
use typed_builder::TypedBuilder;
use voxel_block::{
    BakedFace, BlockId, BlockRegistry, BlockState, Face, FluidLevel, TextureRef,
};

use crate::{LightLevels, SurfaceQuad, WaterCurrent};

/// One exposed water cell, irrespective of how many faces the model emits.
/// Sparse source samples still need the column's biome to identify rivers.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WaterFlow {
    pub cell: IVec3,
    pub level: FluidLevel,
    /// Mean downward roll of the surface currents, from flat water to a lip.
    pub slope: f32,
}

/// One receiving column, owned by the chunk containing the wet cell at its foot.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WaterImpact {
    /// The receiving water cell, in world coordinates.
    pub cell: IVec3,
    /// Offset from the center of that cell to the exposed edge of the sheet.
    pub offset: Vec3,
    /// Incident light at the lip of the receiving pool.
    pub light: LightLevels,
}

/// A clipped face, its optional flow layer and a shared current at each moving vertex.
pub(crate) struct FluidQuad {
    pub surface: SurfaceQuad,
    pub layer: Option<u16>,
    pub currents: Option<[WaterCurrent; 4]>,
}

impl FluidQuad {
    /// Average the four downward currents in vertex order. A still top has zero slope.
    pub(crate) fn slope(&self) -> f32 {
        self.currents.as_ref().map_or(0., |corners| {
            corners.iter().map(|c| -c.velocity.y).sum::<f32>() * 0.25
        })
    }
}

/// Water head and contact information in one column of a shared corner.
#[derive(Clone, Copy)]
enum Head {
    Wall,
    Air,
    Outlet,
    Surface { height: f32, lip: bool },
    Column { falling: bool, impact: bool },
}

impl Head {
    /// Project the same measure on both sides of a joint. At an integer-height
    /// fold only the upper sheet matters, elsewhere use connected lower levels.
    fn height(self, column: bool, lip: bool) -> Option<f32> {
        match self {
            Self::Wall => None,
            Self::Column { .. } => Some(1.),
            _ if column => Some(0.),
            Self::Surface { height, .. } => Some(height),
            Self::Air if !lip => None,
            _ => Some(0.),
        }
    }
}

/// One fluid cell and the cells around it, sampled by offset from the cell.
#[derive(TypedBuilder)]
pub(crate) struct FluidSurface<'a, F> {
    registry: &'a BlockRegistry,
    pub(crate) state: &'a BlockState,
    /// Face::ALL order, shared by culling, corner interpolation and the current.
    neighbors: [BlockId; 6],
    /// Absolute cell coordinate for matching flow phase across independently built chunks.
    world_cell: IVec3,
    sample: F,
    /// Vanilla `getHeight` of the cell itself.
    height: f32,
    /// Top corner heights, indexed by `x + 2 * z` of the corner.
    corners: [f32; 4],
    /// A source wall only needs currents when a moving neighbor reaches it.
    moving_walls: bool,
    /// The same clipped corners are visited by the top and up to two walls.
    #[builder(default = [const { Cell::new(None) }; 8], setter(skip))]
    currents: [Cell<Option<WaterCurrent>>; 8],
}

impl<'a, F: Fn(IVec3) -> BlockId> FluidSurface<'a, F> {
    /// Weight the vanilla game gives heights of at least 0.8 when averaging a corner.
    const FULL_WEIGHT: f32 = 10.0;

    // Landing offsets place spray just beyond the pool edge or just above a dry bed.
    const POOL_REACH: f32 = 0.58;
    const BED_REACH: f32 = 0.51;
    const BED_DROP: f32 = 0.43;
    // Water turns sharply over a lip but rolls only partway on a continuous slope.
    const LIP_ROLL: f32 = 0.86;
    const SLOPE_ROLL: f32 = 0.48;
    const MAX_SLOPE_ROLL: f32 = 0.44;
    const MIN_HEAD_DROP: f32 = 0.125;

    // Sample one staggered source in four and discard cells with too few connections.
    const SOURCE_LATTICE_MASK: i32 = 3;
    const MIN_SOURCE_NEIGHBORS: usize = 2;

    /// Reuse the same six neighbors for culling, current eligibility and corner heights.
    #[inline(always)]
    pub(crate) fn new(
        registry: &'a BlockRegistry,
        id: BlockId,
        world_cell: IVec3,
        neighbors: [BlockId; 6],
        sample: F,
    ) -> Self {
        let [above, _, north, south, east, west] = neighbors;
        let height = registry.fluid_height(id, above).unwrap_or(1.0);
        let state = registry.state(id);
        // A source surrounded horizontally by identical water cannot emit a
        // wall. Skip the registry scan in the interior of a lake or sea.
        let source_patch = state.fluid == Some(FluidLevel::SOURCE)
            && [north, south, east, west] == [id; 4];
        let moving_walls = state.fluid != Some(FluidLevel::SOURCE)
            || (!source_patch
                && neighbors.iter().any(|&other| {
                    other != id
                        && other != BlockId::AIR
                        && registry
                            .state(other)
                            .fluid
                            .is_some_and(|level| !level.is_source())
                }));
        let mut surface = Self::builder()
            .registry(registry)
            .state(state)
            .moving_walls(moving_walls)
            .neighbors(neighbors)
            .world_cell(world_cell)
            .sample(sample)
            .height(height)
            // A submerged cell fills all four corners. Only exposed tops need averaging.
            .corners([1.0; 4])
            .build();
        if height < 1.0 {
            // A level patch still needs its diagonals and caps, but a completely
            // open source interior has the same head at every corner.
            if source_patch
                && Face::HORIZONTAL.iter().all(|side| {
                    let at = side.normal();
                    let diagonal = at + IVec3::new(-at.z, 0, at.x);
                    (surface.sample)(diagonal) == id
                        && (surface.sample)(at + IVec3::Y) == BlockId::AIR
                        && (surface.sample)(diagonal + IVec3::Y) == BlockId::AIR
                })
            {
                // Match corner()'s accumulation order. Using the raw source
                // height here would differ by one ULP at a patch boundary.
                let weighted = height * Self::FULL_WEIGHT;
                let sum = weighted + weighted + weighted + weighted;
                surface.corners = [sum / (4. * Self::FULL_WEIGHT); 4];
                return surface;
            }
            let side = |face: Face| {
                surface.neighbor_height(surface.neighbor(face), face.normal())
            };
            let (north, south) = (side(Face::North), side(Face::South));
            let (west, east) = (side(Face::West), side(Face::East));
            surface.corners = [
                surface.corner(north, west, IVec3::new(-1, 0, -1)),
                surface.corner(north, east, IVec3::new(1, 0, -1)),
                surface.corner(south, west, IVec3::new(-1, 0, 1)),
                surface.corner(south, east, IVec3::new(1, 0, 1)),
            ];
        }
        surface
    }

    /// Read a cached face in the same order used for the initial enclosure check.
    #[inline]
    #[expect(
        clippy::indexing_slicing,
        reason = "Face::index enumerates the six sampled faces"
    )]
    fn neighbor(&self, side: Face) -> BlockId {
        self.neighbors[side.index()]
    }

    /// The cell's own surface height, which bounds its optical volume.
    pub(crate) fn height(&self) -> f32 {
        self.height
    }

    /// Keep exposed runs and curtains, plus one in four connected source tops.
    /// A staggered lattice samples narrow riverbeds without indexing every lake cell.
    pub(crate) fn flow(
        &self,
        top: Option<f32>,
        wall: bool,
    ) -> Option<WaterFlow> {
        let level = self.state.fluid?;
        let cell = self.world_cell;
        let slope = if level.is_falling() {
            if !wall {
                return None;
            }
            1.
        } else {
            let slope = top?;
            if level.is_source() {
                let connected = || {
                    Face::HORIZONTAL
                        .into_iter()
                        .filter(|&side| {
                            self.registry.is_fluid_source(self.neighbor(side))
                        })
                        .count()
                        >= Self::MIN_SOURCE_NEIGHBORS
                };
                if (cell.x ^ cell.z) & Self::SOURCE_LATTICE_MASK != 0
                    || !connected()
                {
                    return None;
                }
            }
            slope
        };
        Some(WaterFlow { cell, level, slope })
    }

    /// Only sample above a known fluid. Open cells contribute zero, solids are skipped.
    fn neighbor_height(&self, id: BlockId, offset: IVec3) -> f32 {
        let state = self.registry.state(id);
        if state.block == self.state.block {
            self.registry
                .fluid_height(id, (self.sample)(offset + IVec3::Y))
                .unwrap_or(1.0)
        } else if state.solid {
            -1.0
        } else {
            0.0
        }
    }

    /// Vanilla `calculateAverageHeight` of the corner shared with side neighbors `a` and `b`
    /// and the cell at `diagonal`: any full cell lifts it to the top, and heights of at
    /// least 0.8 weigh ten times as much as lower ones.
    // A constant diagonal compiles into a fixed offset in the padded chunk.
    #[inline(always)]
    fn corner(&self, a: f32, b: f32, diagonal: IVec3) -> f32 {
        if a >= 1.0 || b >= 1.0 {
            return 1.0;
        }
        let mut heights = [self.height, a, b, -1.0];
        if a > 0.0 || b > 0.0 {
            // The diagonal is outside the face cache and matters only beside another fluid.
            let across =
                self.neighbor_height((self.sample)(diagonal), diagonal);
            if across >= 1.0 {
                return 1.0;
            }
            heights[3] = across;
        }
        let (sum, weight) = heights.into_iter().filter(|h| *h >= 0.0).fold(
            (0.0, 0.0),
            |(sum, weight), h| {
                let w = if h >= 0.8 { Self::FULL_WEIGHT } else { 1.0 };
                (sum + h * w, weight + w)
            },
        );
        sum / weight
    }

    /// Height of the top corner above chunk-local point `p` of a unit cube face.
    fn corner_at(&self, p: Vec3) -> f32 {
        let index = usize::from(p.x > 0.5) + 2 * usize::from(p.z > 0.5);
        self.corners.get(index).copied().unwrap_or(1.0)
    }

    /// Publish only this column's landing, never one discovered in the halo.
    /// The bottom falling cell owns a ground hit, while the first non-falling
    /// receiver owns a pool hit. Source stacks alone can never emit spray.
    pub(crate) fn impact(&self) -> Option<(Vec3, Face)> {
        let above = self.registry.state(self.neighbor(Face::Up));
        if above.block != self.state.block {
            return None;
        }
        let ground = self.state.fluid?.is_falling();
        if ground {
            if !self.registry.state(self.neighbor(Face::Down)).solid {
                return None;
            }
        } else if !above.fluid?.is_falling() {
            return None;
        }
        let mut exposed = None;
        let mut direction = Vec3::ZERO;
        let mut raised = None;
        let mut dry = None;
        for side in Face::HORIZONTAL {
            let adjacent = self.registry.state(self.neighbor(side));
            let cap =
                self.registry.state((self.sample)(side.normal() + IVec3::Y));
            if cap.block == self.state.block {
                // A thin secondary outflow can cover the receiving pool.
                // Its upper surface gets spray only if no lower edge is open.
                // A fully buried ground hit has no free exit. In particular
                // do not spray through the crest that feeds a short fall.
                if !ground
                    && cap
                        .fluid
                        .is_some_and(|l| !l.is_falling() && !l.is_source())
                {
                    raised = Some(side);
                }
                continue;
            }
            if cap.solid {
                continue;
            }
            if adjacent.block == self.state.block {
                exposed = Some(side);
                direction += side.normal().as_vec3();
            } else if !adjacent.solid {
                dry = Some(side);
            }
        }
        if let Some(side) = exposed {
            // Symmetric pools still need a visible exit when opposite currents cancel.
            let outward =
                direction.try_normalize().unwrap_or(side.normal().as_vec3());
            Some((Vec3::Y * 0.5 + outward * Self::POOL_REACH, side))
        } else if let Some(side) = raised {
            Some((
                Vec3::Y * 1.5 + side.normal().as_vec3() * Self::POOL_REACH,
                side,
            ))
        } else {
            // Before the first runoff tick the foot itself may be the only wet cell.
            dry.map(|side| {
                (
                    side.normal().as_vec3() * Self::BED_REACH
                        - Vec3::Y * Self::BED_DROP,
                    side,
                )
            })
        }
    }

    /// Classify a column using the already known middle cell. Only off-axis
    /// vertical samples require another read from the one-cell mesh halo.
    // Constant axis offsets let the compiler remove the center/neighbor test.
    #[inline(always)]
    fn head(&self, offset: IVec3, middle: &BlockState, bottom: bool) -> Head {
        let vertical = |side: Face| {
            let id = if offset == IVec3::ZERO {
                self.neighbor(side)
            } else {
                (self.sample)(offset + side.normal())
            };
            self.registry.state(id)
        };
        let cell = if bottom { vertical(Face::Down) } else { middle };
        if cell.block != self.state.block {
            return if cell.solid {
                Head::Wall
            } else if !bottom && vertical(Face::Down).block == self.state.block
            {
                Head::Outlet
            } else {
                Head::Air
            };
        }
        let Some(level) = cell.fluid else {
            return Head::Wall;
        };
        let cap = if bottom { middle } else { vertical(Face::Up) };
        if cap.block != self.state.block {
            // Even an edge over empty air rolls over when fed from this lip.
            let lip = !bottom
                && !level.is_source()
                && vertical(Face::Down)
                    .fluid
                    .is_some_and(FluidLevel::is_falling);
            return Head::Surface {
                height: level.height(),
                lip,
            };
        }
        let falling = level.is_falling();
        // Wet runoff can cover the cell that owns a pool impact. Carry
        // the contact to its exposed edge, without creating another emitter.
        let impact = if falling {
            bottom || {
                let below = vertical(Face::Down);
                below.solid || below.fluid.is_some_and(|l| !l.is_falling())
            }
        } else {
            cap.fluid.is_some_and(FluidLevel::is_falling)
        };
        Head::Column { falling, impact }
    }

    /// Cache the eight possible corner currents for this fluid cell. Face
    /// materials may vary while the shared physical velocity stays identical.
    #[inline]
    fn current_at(&self, p: Vec3, still_layer: u16) -> WaterCurrent {
        let bottom = p.y == 0.;
        let east = p.x > 0.5;
        let south = p.z > 0.5;
        let index = usize::from(east)
            + 2 * usize::from(south)
            + 4 * usize::from(bottom);
        let slot = self.currents.get(index).expect("three corner bits");
        if let Some(current) = slot.get() {
            // Custom packs can assign different still textures to adjacent faces.
            return WaterCurrent {
                still_layer,
                ..current
            };
        }

        let current = self.measure_current(p, still_layer);
        slot.set(Some(current));
        current
    }

    /// Measure each connected edge only on the first visit to a corner.
    /// Either side of a chunk boundary samples the same four columns.
    fn measure_current(&self, p: Vec3, still_layer: u16) -> WaterCurrent {
        let bottom = p.y == 0.;
        let east = p.x > 0.5;
        let south = p.z > 0.5;
        // Supply the known axis cells directly instead of classifying offsets
        // during each stencil read. Only the diagonal is outside the face cache.
        let x = if east { Face::East } else { Face::West };
        let z = if south { Face::South } else { Face::North };
        let diagonal = x.normal() + z.normal();
        let mut heads = [
            self.head(IVec3::ZERO, self.state, bottom),
            self.head(
                x.normal(),
                self.registry.state(self.neighbor(x)),
                bottom,
            ),
            self.head(
                z.normal(),
                self.registry.state(self.neighbor(z)),
                bottom,
            ),
            self.head(
                diagonal,
                self.registry.state((self.sample)(diagonal)),
                bottom,
            ),
        ];
        // Only the two descending strands around a cliff corner share a
        // vertical edge. Unrelated pools touching at a point stay independent.
        let [a, b, c, d] = heads;
        let wet = |h| matches!(h, Head::Surface { .. } | Head::Column { .. });
        let curtain = matches!(b, Head::Wall) != matches!(c, Head::Wall)
            && [a, d]
                .iter()
                .all(|h| matches!(h, Head::Column { falling: true, .. }));
        if !wet(b) && !wet(c) && !curtain {
            heads[3] = Head::Wall;
        }
        let column = heads.iter().any(|h| matches!(h, Head::Column { .. }));
        let exposed = heads.iter().any(|h| matches!(h, Head::Surface { .. }));
        // Before the runoff spreads, a falling cell may have no adjacent
        // surface yet. Keep a little foam on the edge resting on the floor.
        let floor_hit = bottom
            && matches!(a, Head::Wall)
            && self.height >= 1.
            && self.state.fluid.is_some_and(FluidLevel::is_falling);
        let impact = floor_hit
            || (exposed
                && heads
                    .iter()
                    .any(|h| matches!(h, Head::Column { impact: true, .. })));
        let lip = !column
            && heads
                .iter()
                .any(|h| matches!(h, Head::Surface { lip: true, .. }));
        let [here, along_x, along_z, across] =
            heads.map(|h| h.height(column, lip));
        let drop = |a: Option<f32>, b| a.zip(b).map_or(0., |(a, b)| a - b);
        let gradient = Vec2::new(
            (drop(here, along_x) + drop(along_z, across)) * x.normal().x as f32,
            (drop(here, along_z) + drop(along_x, across)) * z.normal().z as f32,
        );
        // Roll by physical drop from the crest, not progress within a
        // triangle. A diagonal lip alternates between high and low corners.
        let slope = gradient.length();
        let vertical = if column && !exposed {
            1.
        } else if lip {
            1. - Self::LIP_ROLL * p.y
        } else {
            (slope * Self::SLOPE_ROLL).min(Self::MAX_SLOPE_ROLL)
        };
        let velocity = gradient * (1. / slope.max(Self::MIN_HEAD_DROP));
        WaterCurrent {
            velocity: Vec3::new(velocity.x, -vertical, velocity.y),
            impact,
            still_layer,
        }
    }

    /// Keep the original strip basis for editable meshes. The streamed shader
    /// blends fixed world projections with the shared corner currents instead.
    fn surface_flow(&self) -> Vec2 {
        let flow = self.registry.fluid_flow_from(
            self.state,
            |side| self.neighbor(side),
            &self.sample,
        );
        if flow != Vec3::ZERO {
            // A purely vertical waterfall has no horizontal texture direction.
            return flow.xz().normalize_or_zero();
        }
        // Ordinary still water needs neither a landing calculation nor normalization.
        if !self.corners.contains(&1.0) {
            return Vec2::ZERO;
        }
        // Only corners touching a column reach full height. Opposing falls cancel and
        // leave the ordinary still-water lighting unchanged.
        let [nw, ne, sw, se] = self.corners.map(|h| f32::from(h >= 1.0));
        let outward = Vec2::new(nw + sw - ne - se, nw + ne - sw - se);
        outward.normalize_or_zero()
    }

    /// Wraps the flow strip from an inclined top down its leading wall and onto the bed.
    fn flow_uvs(&self, corners: [Vec3; 4], direction: Vec2) -> [Vec2; 4] {
        // Unlike a sprite tiled twice inside one frame, our 64px frame only repeats
        // after two blocks. Snap the basis to the packed UV grid before taking the
        // world phase so even distant, diagonal neighbors agree at their shared edge.
        let scale = TextureRef::UV_SCALE;
        let along = (direction * (0.5 * scale)).round() / scale;
        let across = Vec2::new(along.y, -along.x);
        let project = |p: Vec3| {
            Vec2::new(across.dot(p.xz()), along.dot(p.xz()) - 0.5 * p.y)
        };
        // Whole repeats are immaterial. Keep the origin small for float precision,
        // and wrap it only once per face so interpolation never reverses at a seam.
        let local = self.world_cell & IVec3::splat(scale as i32 - 1);
        let phase = project(local.as_vec3());
        // A diagonal can subtract sqrt(2)/2 along the floor plus 1/2 down the wall.
        // Two whole repeats keep even that corner non-negative in the unsigned UV fields.
        let origin = Vec2::splat(2.0) + (phase - phase.floor());
        corners.map(|p| origin + project(p))
    }

    /// Vanilla shape of one face of the fluid's cube model, or `None` when hidden: the
    /// same fluid or a full face beside it hides it, the top slopes through the corner
    /// heights and sides rise to them. Sides and a flowing top sample `flow_texture`
    /// when it exists.
    pub(crate) fn quad(
        &self,
        face: &BakedFace,
        flow_texture: Option<TextureRef>,
    ) -> Option<FluidQuad> {
        let side = face.cull?;
        let neighbor = self.registry.state(self.neighbor(side));
        if neighbor.block == self.state.block {
            return None;
        }
        let mut corners = face.corners;
        let mut uvs = face.uvs;
        // Clip the upper edge once. These same endpoints drive both face coverage
        // and texture coordinates, preventing mismatches at a sloped lip.
        for (corner, uv) in corners.iter_mut().zip(&mut uvs) {
            if corner.y > 0.5 {
                corner.y = self.corner_at(*corner);
                if side != Face::Up && flow_texture.is_none() {
                    uv.y += 1.0 - corner.y;
                }
            }
        }
        // The neighbor decides coverage from the clipped edge, including ceiling contact.
        if neighbor.occludes_fluid(side.opposite(), &corners) {
            return None;
        }
        let mut quad = FluidQuad {
            surface: SurfaceQuad { corners, uvs },
            layer: None,
            currents: None,
        };
        if let Some(texture) = flow_texture
            && side != Face::Down
        {
            let mut direction = match side {
                Face::Up => self.surface_flow(),
                // On a wall the outward projection is constant, so V runs straight down.
                _ => side.normal().as_vec3().xz(),
            };
            // Uniform patches, including equal levels in a shallow stream,
            // have no head difference to resolve. An isolated still-water
            // wall retains the pack's ordinary vertical animation.
            if side == Face::Up
                && direction == Vec2::ZERO
                && self.corners.iter().all(|h| (h - self.height).abs() < 1e-5)
            {
                return Some(quad);
            }
            if side == Face::Up || self.moving_walls {
                // The top, wall and receiving surface carry the same foam
                // value along their common edges, including a short cascade.
                let still_layer = face.texture.base_layer;
                let currents = corners.map(|p| self.current_at(p, still_layer));
                if direction == Vec2::ZERO {
                    let Some(moving) = currents
                        .iter()
                        .find(|c| c.velocity != Vec3::ZERO || c.impact)
                    else {
                        return Some(quad);
                    };
                    direction =
                        moving.velocity.xz().try_normalize().unwrap_or(Vec2::X);
                }
                quad.currents = Some(currents);
            }
            quad.surface.uvs = self.flow_uvs(corners, direction);
            quad.layer = Some(texture.base_layer);
        }
        Some(quad)
    }
}
