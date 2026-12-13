//! Relief tuning shared by the erosion lattice and block-scale detail.
use super::field::{Band, Geology, noise, relief};
use glam::DVec2;

// Continental noise controls the shoreline. The independent belt field controls
// the extent of each landform, so changing its height need not move its boundary.
const INLAND: Band = Band(-0.18, -0.105);
const HILLS: Band = Band(0.31, 0.42);
const PLATEAU: Band = Band(0.535, 0.60);
const MOUNTAINS: Band = Band(0.595, 0.78);
const SUMMITS: Band = Band(0.80, 1.);

// Additive uplift and broad noise amplitudes, in blocks before erosion.
const HILL_RISE: f32 = 42.;
const PLATEAU_RISE: f32 = 52.;
const MOUNTAIN_RISE: f32 = 51.;
const RIDGE_RISE: f32 = 75.;
const SUMMIT_RISE: f32 = 75.;
const HARD_ROCK_RISE: f32 = 140.;
const PLAIN_ROUGHNESS: f32 = 1.15;
const HILL_ROUGHNESS: f32 = 8.;
const PLATEAU_ROUGHNESS: f32 = 1.8;
const MOUNTAIN_ROUGHNESS: f32 = 27.;

// After erosion the bands measure height above sea level. Each band adds
// its amplitude to the previous one, flattening the top of the plateau.
const HILL_DETAIL: Band = Band(35., 65.);
const PLATEAU_DETAIL: Band = Band(82., 110.);
const MOUNTAIN_DETAIL: Band = Band(135., 290.);
const PLAIN_AMPLITUDE: f32 = 0.65;
const HILL_GAIN: f32 = 1.4;
const PLATEAU_DAMPING: f32 = 1.;
const MOUNTAIN_GAIN: f32 = 6.;

/// Scale local noise without roughening construction sites on plains and plateaus.
pub(super) fn detail_scale(height: f32) -> f32 {
    PLAIN_AMPLITUDE + HILL_GAIN * HILL_DETAIL.weight(height)
        - PLATEAU_DAMPING * PLATEAU_DETAIL.weight(height)
        + MOUNTAIN_GAIN * MOUNTAIN_DETAIL.weight(height)
}

impl Geology {
    /// Blend open lowlands, rolling hills, plateau benches and concentrated ridges.
    /// The broad belt controls which features can contribute, so fine folds never
    /// raise mountains on every continent or roughen the floor of a plain.
    pub(super) fn landform(
        seed: i32,
        scale: DVec2,
        ridge: DVec2,
        continent: f32,
        hardness: f32,
    ) -> (f32, f32) {
        let inland = INLAND.weight(continent);
        if inland == 0. {
            return (0., 0.);
        }
        let belt =
            0.49 + relief(seed, scale * 1.32 + DVec2::new(7.7, 12.3), 11);
        let hills = HILLS.weight(belt);
        let plateau = PLATEAU.weight(belt);
        let range = MOUNTAINS.weight(belt);
        let summit = SUMMITS.weight(belt);
        let mut rise = HILL_RISE * hills + PLATEAU_RISE * plateau;
        if range > 0. {
            // Confine the expensive fault warp to mountain belts. Rock resistance
            // controls peak prominence without scaling the entire landscape.
            let fault = DVec2::new(
                f64::from(noise(seed, ridge * 2.2, 23)),
                f64::from(noise(seed, ridge * 2.2, 24)),
            );
            let fold =
                1. - relief(seed, ridge + fault * 0.17, 17).abs().min(1.);
            rise += MOUNTAIN_RISE * range
                + fold
                    * fold
                    * (RIDGE_RISE * range
                        + summit * (SUMMIT_RISE + HARD_ROCK_RISE * hardness));
        }
        // A flatter plateau top separates the foothills from the steep ridges.
        let amplitude = PLAIN_ROUGHNESS
            + HILL_ROUGHNESS * hills * (1. - plateau)
            + PLATEAU_ROUGHNESS * plateau
            + MOUNTAIN_ROUGHNESS * range;
        rise += relief(seed, ridge * 4.8, 25) * amplitude;
        (inland * rise, inland * range)
    }
}
