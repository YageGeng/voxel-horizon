//! Vanilla `LiquidBlockRenderer`: fluid surfaces sloped by per-corner averaged heights.

use std::f32::consts::FRAC_PI_2;

use glam::{IVec3, Vec2, Vec3};
use voxel_block::{
    BakedFace, BlockId, BlockRegistry, BlockState, Face, TextureRef,
};

use crate::SurfaceQuad;

/// One fluid cell and the cells around it, sampled by offset from the cell.
pub(crate) struct FluidSurface<'a, F> {
    registry: &'a BlockRegistry,
    state: &'a BlockState,
    sample: F,
    /// Vanilla `getHeight` of the cell itself.
    height: f32,
    /// Top corner heights, indexed by `x + 2 * z` of the corner.
    corners: [f32; 4],
}

impl<'a, F: Fn(IVec3) -> BlockId> FluidSurface<'a, F> {
    /// Weight the vanilla game gives heights of at least 0.8 when averaging a corner.
    const FULL_WEIGHT: f32 = 10.0;

    /// Averages each top corner over the four cells that share it, like vanilla.
    pub(crate) fn new(
        registry: &'a BlockRegistry,
        state: &'a BlockState,
        sample: F,
    ) -> Self {
        let mut surface = Self {
            registry,
            state,
            sample,
            height: 1.0,
            corners: [1.0; 4],
        };
        surface.height = surface.neighbor_height(IVec3::ZERO);
        if surface.height < 1.0 {
            let side = |x, z| surface.neighbor_height(IVec3::new(x, 0, z));
            let (north, south) = (side(0, -1), side(0, 1));
            let (west, east) = (side(-1, 0), side(1, 0));
            surface.corners = [
                surface.corner(north, west, IVec3::new(-1, 0, -1)),
                surface.corner(north, east, IVec3::new(1, 0, -1)),
                surface.corner(south, west, IVec3::new(-1, 0, 1)),
                surface.corner(south, east, IVec3::new(1, 0, 1)),
            ];
        }
        surface
    }

    /// The cell's own surface height, which bounds its optical volume.
    pub(crate) fn height(&self) -> f32 {
        self.height
    }

    /// Vanilla `getHeight` at `offset`: the fluid's height there, 0 for an open cell and -1
    /// for a solid one, which corner averages skip.
    fn neighbor_height(&self, offset: IVec3) -> f32 {
        let id = (self.sample)(offset);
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
    fn corner(&self, a: f32, b: f32, diagonal: IVec3) -> f32 {
        if a >= 1.0 || b >= 1.0 {
            return 1.0;
        }
        let mut heights = [self.height, a, b, -1.0];
        if a > 0.0 || b > 0.0 {
            let across = self.neighbor_height(diagonal);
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

    /// Vanilla shape of one face of the fluid's cube model, or `None` when hidden: the
    /// same fluid or a full face beside it hides it, the top slopes through the corner
    /// heights and sides rise to them. Sides and a flowing top sample `flow_texture`
    /// when it exists, whose fluid array layer the second value gives.
    pub(crate) fn quad(
        &self,
        face: &BakedFace,
        flow_texture: Option<TextureRef>,
    ) -> Option<(SurfaceQuad, Option<u16>)> {
        let side = face.cull?;
        let neighbor = self.registry.state((self.sample)(side.normal()));
        let covered =
            side != Face::Up || self.corners.iter().all(|h| *h >= 1.0);
        if neighbor.block == self.state.block
            || (covered
                && neighbor
                    .occludes
                    .get(side.opposite().index())
                    .copied()
                    .unwrap_or(false))
        {
            return None;
        }
        let mut corners = face.corners;
        let mut uvs = face.uvs;
        match side {
            Face::Down => return Some((SurfaceQuad { corners, uvs }, None)),
            Face::Up => {
                for corner in &mut corners {
                    corner.y = self.corner_at(*corner);
                }
                let flow = self.registry.fluid_flow(&self.sample);
                if flow_texture.is_none() || (flow.x == 0.0 && flow.z == 0.0) {
                    return Some((SurfaceQuad { corners, uvs }, None));
                }
                // Vanilla turns the middle half of the flow sprite to face downstream.
                let angle = flow.z.atan2(flow.x) - FRAC_PI_2;
                let (sin, cos) = angle.sin_cos();
                let (s, c) = (sin * 0.25, cos * 0.25);
                uvs = corners.map(|p| {
                    let (dx, dz) = (p.x - 0.5, p.z - 0.5);
                    Vec2::new(
                        0.5 + 2.0 * (c * dx + s * dz),
                        0.5 + 2.0 * (c * dz - s * dx),
                    )
                });
            },
            _ => {
                for (corner, uv) in corners.iter_mut().zip(&mut uvs) {
                    let top = corner.y > 0.5;
                    let height =
                        if top { self.corner_at(*corner) } else { 0.0 };
                    // Vanilla samples the flow sprite's top-left quarter, down to the surface.
                    *uv = if flow_texture.is_some() {
                        Vec2::new(
                            uv.x * 0.5,
                            if top { (1.0 - height) * 0.5 } else { 0.5 },
                        )
                    } else {
                        Vec2::new(
                            uv.x,
                            uv.y + if top { 1.0 - height } else { 0.0 },
                        )
                    };
                    corner.y = height;
                }
            },
        }
        Some((
            SurfaceQuad { corners, uvs },
            flow_texture.map(|texture| texture.base_layer),
        ))
    }
}
