//! Ownership of complete coarse columns in bounded Voronoi watersheds.

use crate::hash::ColumnHash;

/// Returns the jittered site without narrowing coordinates at a world edge.
pub(super) fn site(seed: i32, tile: (i32, i32)) -> (i64, i64) {
    let hash = ColumnHash::new(seed, tile.0, tile.1, 0x6261_736e).0;
    (
        i64::from(tile.0) * 512 + 128 + (hash % 257) as i64,
        i64::from(tile.1) * 512 + 128 + ((hash >> 16) % 257) as i64,
    )
}

/// Returns the nearest jittered watershed site for the world column's coarse cell.
pub(super) fn owner(seed: i32, x: i32, z: i32) -> (i32, i32) {
    let (x, z) = (x.div_euclid(32) * 32 + 16, z.div_euclid(32) * 32 + 16);
    let (tx, tz) = (x.div_euclid(512), z.div_euclid(512));
    let mut best = (i64::MAX, (tx, tz));
    // The local site is at most sqrt(2)*384 away. Sites beyond this halo are at least 640 away.
    for a in tx - 1..=tx + 1 {
        for b in tz - 1..=tz + 1 {
            let (px, pz) = site(seed, (a, b));
            let distance =
                (i64::from(x) - px).pow(2) + (i64::from(z) - pz).pow(2);
            best = best.min((distance, (a, b)));
        }
    }
    best.1
}

#[cfg(test)]
mod tests {
    use super::owner;

    /// A watershed spans game chunks, and its divide moves when the seed changes.
    #[test]
    fn seeded_divides_are_shared_by_whole_chunks() {
        let mut moved = 0;
        for x in -20..20 {
            for z in -20..20 {
                let point = (x * 32, z * 32);
                let a = owner(1, point.0, point.1);
                assert_eq!(a, owner(1, point.0 + 31, point.1 + 31));
                moved += usize::from(a != owner(2, point.0, point.1));
            }
        }
        assert!(moved > 0, "watershed divides must depend on the seed");
    }
}
