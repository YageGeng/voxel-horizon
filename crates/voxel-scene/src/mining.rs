//! Mining feedback shared by the player and any scene effect observers.

use bevy::prelude::{Event, IVec3, Vec3};
use voxel_block::{BlockId, Face};

/// What mining did to a block, so the world can throw matching fragments.
#[derive(Clone, Copy, Debug, Event)]
pub enum MiningDebris {
    /// A struck face sheds a few chips while the block holds.
    Hit {
        /// State being mined.
        state: BlockId,
        /// Where the player's ray meets the block.
        point: Vec3,
        /// Face the player is striking.
        face: Face,
    },
    /// A hard surface sheds fine fragments alongside the larger impact particles.
    Chips {
        /// What the flakes are made of.
        state: BlockId,
        /// Where the tool touched the rock.
        point: Vec3,
        /// Unit direction pointing away from the exposed face.
        away: Vec3,
    },
    /// A removed block bursts into fragments filling its cell.
    Break {
        /// State that was removed.
        state: BlockId,
        /// The hit cell, which can still hold water after removing a cover.
        cell: IVec3,
    },
}
