//! Connectivity between the six boundaries of one terrain mesh.

use voxel_block::{BlockId, Face};
use voxel_chunk::{Chunk, LocalPos};

/// For each entry face, the set of exits reachable through transparent cells.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SectionPortals([u8; 6]);

impl SectionPortals {
    pub(super) const ALL: u8 = 0b11_1111;
    pub(super) const OPEN: Self = Self([Self::ALL; 6]);
    pub(super) const SEALED: Self = Self([0; 6]);

    /// Computes conservative connectivity on the mesh worker, with palette-only fast paths.
    #[expect(
        clippy::indexing_slicing,
        reason = "local cell indices and in-bounds neighbor rows address one 32³ chunk; Face has six variants"
    )]
    pub(crate) fn scan(
        chunk: &Chunk,
        opaque: impl Fn(BlockId) -> bool,
    ) -> Self {
        if !chunk.any_matching(|id| !opaque(id)) {
            return Self::SEALED;
        }
        if !chunk.any_matching(&opaque) {
            return Self::OPEN;
        }
        // One bit per cell. Flood only regions touching the shell; sealed pockets have no exits.
        let mut open = [0u32; Chunk::VOLUME / 32];
        chunk.for_each_matching(
            |id| !opaque(id),
            |p, _| {
                open[p.index() / 32] |= 1 << (p.index() % 32);
            },
        );
        let mut portals = Self::SEALED;
        let mut frontier = Vec::new();
        for seed in LocalPos::shell() {
            let i = seed.index();
            if open[i / 32] & (1 << (i % 32)) == 0 {
                continue;
            }
            frontier.push(i);
            let mut touched = 0;
            while let Some(i) = frontier.pop() {
                let row = i / 32;
                let x = i % 32;
                let remaining = open[row];
                if remaining & (1 << x) == 0 {
                    continue;
                }
                // Consume the entire connected X run at once and visit overlapping
                // runs in the four neighboring rows. Every set bit is cleared once.
                let left = (remaining << (31 - x)).leading_ones() as usize;
                let right = (remaining >> x).trailing_ones() as usize;
                let run = (u32::MAX << (x + 1 - left))
                    & (u32::MAX >> (32 - x - right));
                open[row] &= !run;
                if run & 1 != 0 {
                    touched |= 1 << Face::West.index();
                }
                if run >> 31 != 0 {
                    touched |= 1 << Face::East.index();
                }
                for (boundary, step, face) in [
                    (row % 32 == 0, -1, Face::North),
                    (row % 32 == 31, 1, Face::South),
                    (row < 32, -32, Face::Down),
                    (row >= 32 * 31, 32, Face::Up),
                ] {
                    if boundary {
                        touched |= 1 << face.index();
                        continue;
                    }
                    let next = row.wrapping_add_signed(step);
                    let mut overlap = open[next] & run;
                    while overlap != 0 {
                        let start = overlap.trailing_zeros();
                        frontier.push(next * 32 + start as usize);
                        // Drop this contiguous run, including a possible full-width row.
                        overlap &= overlap.wrapping_add(1 << start);
                    }
                }
                // One connected region now proves every entry/exit pair; pending runs cannot change the result.
                if touched == Self::ALL {
                    return Self::OPEN;
                }
            }
            for side in Face::ALL {
                if touched & (1 << side.index()) != 0 {
                    portals.0[side.index()] |= touched;
                }
            }
        }
        portals
    }

    /// Returns all exits connected to this entry, including the entry if it is open.
    #[expect(
        clippy::indexing_slicing,
        reason = "Face indexes its six-element connectivity table"
    )]
    pub(super) fn exits(self, entry: Face) -> u8 {
        self.0[entry.index()]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Parallel surface openings on either side of a wall must stay disconnected.
    #[test]
    fn cutting_one_window_connects_opposite_boundaries() {
        let solid = BlockId(1);
        let mut chunk = Chunk::from_fn(|p| {
            if p.as_ivec3().x == 15 {
                solid
            } else {
                BlockId::AIR
            }
        });
        let west = Face::West;
        let east = 1 << Face::East.index();
        let sealed = SectionPortals::scan(&chunk, |id| id == solid);
        assert_eq!(sealed.exits(west) & east, 0);
        assert_ne!(sealed.exits(west) & (1 << Face::Up.index()), 0);
        // A non-occluding model in a single cell opens the whole partition.
        chunk.set(LocalPos::new(15, 17, 27).unwrap(), BlockId(2));
        assert_eq!(
            SectionPortals::scan(&chunk, |id| id == solid),
            SectionPortals::OPEN
        );
    }

    /// A sealed internal cavity cannot create any boundary connections.
    #[test]
    fn enclosed_pocket_has_no_exits() {
        let solid = BlockId(1);
        let mut chunk = Chunk::Uniform(solid);
        chunk.set(LocalPos::new(10, 10, 10).unwrap(), BlockId::AIR);
        assert_eq!(
            SectionPortals::scan(&chunk, |id| id == solid),
            SectionPortals::SEALED
        );
    }

    /// A bent one-cell shaft and a disjoint tunnel must each publish only their own openings.
    #[test]
    fn narrow_runs_do_not_bridge_disconnected_tunnels() {
        let solid = BlockId(1);
        let chunk = Chunk::from_fn(|p| {
            let p = p.as_ivec3();
            let shaft = p.z == 3
                && ((p.y == 2 && p.x <= 19) || (p.x == 19 && p.y >= 2));
            let tunnel = p.x == 30 && p.y == 7;
            if shaft || tunnel { BlockId::AIR } else { solid }
        });
        let portals = SectionPortals::scan(&chunk, |id| id == solid);
        let west_up = (1 << Face::West.index()) | (1 << Face::Up.index());
        let north_south =
            (1 << Face::North.index()) | (1 << Face::South.index());
        for (entry, exits) in [
            (Face::West, west_up),
            (Face::Up, west_up),
            (Face::North, north_south),
            (Face::South, north_south),
            (Face::Down, 0),
            (Face::East, 0),
        ] {
            assert_eq!(portals.exits(entry), exits);
        }
    }
}
