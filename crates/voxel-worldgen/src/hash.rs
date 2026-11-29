//! Stateless coordinate hashing for deterministic feature placement.

/// A deterministic 64-bit hash of a world column (or cell, via a salt).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ColumnHash(pub(crate) u64);

impl ColumnHash {
    /// Hashes column (`x`, `z`) of the world with `seed`; `salt`
    /// separates independent decisions (trees, ores, heights).
    pub(crate) fn new(seed: i32, x: i32, z: i32, salt: u32) -> Self {
        let mut h =
            Self::mix(u64::from(seed.cast_unsigned()) ^ 0x9e37_79b9_7f4a_7c15);
        h = Self::mix(h ^ u64::from(x.cast_unsigned()));
        h = Self::mix(h ^ (u64::from(z.cast_unsigned()) << 32));
        Self(Self::mix(h ^ u64::from(salt)))
    }

    /// Maps the hash to `0.0..1.0` using its top 24 bits.
    pub(crate) fn unit(self) -> f32 {
        // 24 bits fit an f32 mantissa exactly.
        (self.0 >> 40) as f32 / (1u32 << 24) as f32
    }

    /// SplitMix64 finaliser.
    fn mix(mut z: u64) -> u64 {
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
}
