//! Spaghetti caves sampled on a coarse grid and interpolated.

use glam::IVec3;

use crate::noise::TerrainNoise;

/// Two cave noises sampled at 5×5×5 points of one chunk.
pub(crate) struct CaveField {
    a: [f32; CaveField::POINTS * CaveField::POINTS * CaveField::POINTS],
    b: [f32; CaveField::POINTS * CaveField::POINTS * CaveField::POINTS],
}

impl CaveField {
    /// Blocks between grid points.
    const SPACING: i32 = 8;

    /// Grid points per axis: every 8 blocks across 0..=32.
    const POINTS: usize = 5;

    /// Flat index of grid point (`x`, `y`, `z`).
    fn point(x: usize, y: usize, z: usize) -> usize {
        x + z * CaveField::POINTS + y * CaveField::POINTS * CaveField::POINTS
    }

    /// Samples both noises on the grid of the chunk at world `origin`.
    pub(crate) fn sample(noise: &TerrainNoise, origin: IVec3) -> Self {
        // The outer grid plane lies one cell beyond the chunk's last block.
        let origin = origin.as_i64vec3();
        let at = |i: usize| {
            let g = IVec3::new(
                (i % CaveField::POINTS) as i32,
                (i / (CaveField::POINTS * CaveField::POINTS)) as i32,
                ((i / CaveField::POINTS) % CaveField::POINTS) as i32,
            );
            (origin + (g * CaveField::SPACING).as_i64vec3()).as_vec3()
        };
        Self {
            a: std::array::from_fn(|i| {
                let p = at(i);
                noise.cave_a.get_noise_3d(p.x, p.y, p.z)
            }),
            b: std::array::from_fn(|i| {
                let p = at(i);
                noise.cave_b.get_noise_3d(p.x, p.y, p.z)
            }),
        }
    }

    /// Whether chunk-local cell `local` is carved: both interpolated
    /// noises lie within `threshold` of zero, tracing tunnels.
    pub(crate) fn is_cave(&self, local: IVec3, threshold: f32) -> bool {
        let g = local / CaveField::SPACING;
        let f =
            (local % CaveField::SPACING).as_vec3() / CaveField::SPACING as f32;
        let (gx, gy, gz) = (
            g.x.unsigned_abs() as usize,
            g.y.unsigned_abs() as usize,
            g.z.unsigned_abs() as usize,
        );
        let lerp3 = |values: &[f32; CaveField::POINTS
                          * CaveField::POINTS
                          * CaveField::POINTS]| {
            let v = |dx: usize, dy: usize, dz: usize| {
                values
                    .get(Self::point(gx + dx, gy + dy, gz + dz))
                    .copied()
                    .unwrap_or(1.0)
            };
            let x00 = v(0, 0, 0) + (v(1, 0, 0) - v(0, 0, 0)) * f.x;
            let x10 = v(0, 1, 0) + (v(1, 1, 0) - v(0, 1, 0)) * f.x;
            let x01 = v(0, 0, 1) + (v(1, 0, 1) - v(0, 0, 1)) * f.x;
            let x11 = v(0, 1, 1) + (v(1, 1, 1) - v(0, 1, 1)) * f.x;
            let y0 = x00 + (x10 - x00) * f.y;
            let y1 = x01 + (x11 - x01) * f.y;
            y0 + (y1 - y0) * f.z
        };
        lerp3(&self.a).abs() < threshold && lerp3(&self.b).abs() < threshold
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::WorldgenConfig;
    use voxel_block::FromJson;

    /// The last interpolation endpoint samples beyond the maximum cell on the same side.
    #[test]
    fn cave_grid_at_horizontal_world_edge_keeps_its_positive_endpoint() {
        let mut config = WorldgenConfig::from_json(include_str!(
            "../../../assets/content/data/horizon/worldgen/settings.json"
        ))
        .unwrap();
        // These settings give opposite world edges distinct nonzero samples.
        config.seed = 0;
        config.cave_frequency = 3e-10;
        let noise = TerrainNoise::new(&config);
        let origin = IVec3::new(i32::MAX - 31, 0, 0);
        let field = CaveField::sample(&noise, origin);
        let endpoint = CaveField::point(4, 0, 0);
        let expected = noise.cave_a.get_noise_3d(2_147_483_648., 0., 0.);
        assert_eq!(
            field.a.get(endpoint).copied().map(f32::to_bits),
            Some(expected.to_bits())
        );
    }
}
