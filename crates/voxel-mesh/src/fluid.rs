//! Vanilla `LiquidBlockRenderer`: fluid surfaces sloped by per-corner averaged heights.

use glam::{IVec3, Vec2, Vec3, Vec3Swizzles};
use typed_builder::TypedBuilder;
use voxel_block::{
    BakedFace, BlockId, BlockRegistry, BlockState, Face, TextureRef,
};

use crate::SurfaceQuad;

/// A clipped face, its optional flow layer and the current strength at each vertex.
pub(crate) struct FluidQuad {
    pub surface: SurfaceQuad,
    pub layer: Option<u16>,
    /// Water has no corner AO. Its two spare bits fade a landing into a still pool.
    pub strength: [u16; 4],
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
}

impl<'a, F: Fn(IVec3) -> BlockId> FluidSurface<'a, F> {
    /// Weight the vanilla game gives heights of at least 0.8 when averaging a corner.
    const FULL_WEIGHT: f32 = 10.0;

    /// Average exposed corners using the six neighbors already read for culling.
    pub(crate) fn new(
        registry: &'a BlockRegistry,
        id: BlockId,
        world_cell: IVec3,
        neighbors: [BlockId; 6],
        sample: F,
    ) -> Self {
        let [above, ..] = neighbors;
        let height = registry.fluid_height(id, above).unwrap_or(1.0);
        let mut surface = Self::builder()
            .registry(registry)
            .state(registry.state(id))
            .neighbors(neighbors)
            .world_cell(world_cell)
            .sample(sample)
            .height(height)
            // A submerged cell fills all four corners. Only exposed tops need averaging.
            .corners([1.0; 4])
            .build();
        if height < 1.0 {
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

    /// Return the horizontal current and fade only the landing's vertices into a still pool.
    fn surface_flow(&self, quad: &mut FluidQuad) -> Vec2 {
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
        if outward != Vec2::ZERO {
            quad.strength =
                quad.surface.corners.map(|p| if p.y >= 1.0 { 3 } else { 0 });
        }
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
            strength: [3; 4],
        };
        if let Some(texture) = flow_texture {
            let direction = match side {
                Face::Up => self.surface_flow(&mut quad),
                Face::Down => Vec2::ZERO,
                // On a wall the outward projection is constant, so V runs straight down.
                _ => side.normal().as_vec3().xz(),
            };
            if direction != Vec2::ZERO {
                quad.surface.uvs = self.flow_uvs(corners, direction);
                quad.layer = Some(texture.base_layer);
            }
        }
        Some(quad)
    }
}
