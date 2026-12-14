//! One compact plant placement. Picking and rendering resolve the same pose.
use glam::IVec3;
use voxel_block::{BiomeTint, PlantModel, PlantVariants};
use voxel_chunk::{Chunk, LocalPos};

const _: () = assert!(Chunk::SIZE == 32);

/// The first word stores the local cell, turn and incident light; the other
/// addresses a model and its wind response in every pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlantInstance {
    /// Local root, also used to compute conservative animated chunk bounds.
    pub cell: LocalPos,
    /// Low bits are the atlas row, then four wind bits, three biome bits
    /// and the high byte for the independent transition rank.
    pub model: u32,
    /// Light byte followed by the two-bit quarter turn.
    pub lighting: u16,
}

impl PlantInstance {
    /// Pack the shared pose, plant pigment channel and root illumination.
    pub(crate) fn new(
        cell: IVec3,
        world: IVec3,
        model: PlantModel,
        variants: PlantVariants,
        light: u8,
    ) -> Self {
        let [x, y, z] = cell.as_uvec3().to_array();
        let cell =
            LocalPos::new(x, y, z).expect("a meshed plant is inside the chunk");
        let pose = variants.pose(world);
        // Turf is a soil rendering mode, backed by the ordinary grass swatch.
        let tint = match model.tint {
            Some(BiomeTint::Turf) => BiomeTint::Grass as u32,
            Some(role) => role as u32,
            None => 0,
        };
        Self {
            cell,
            model: u32::from(pose.row)
                | (u32::from(variants.wind) << 16)
                | (tint << 20)
                | (u32::from(pose.rank) << 24),
            lighting: u16::from(light) | (u16::from(pose.turn) << 8),
        }
    }
}
