//! Relief tuning shared by the erosion lattice and block-scale detail.
use super::field::{Band, Geology, noise, relief};
use crate::WorldgenConfig;
use glam::DVec2;

// Continental noise controls the shoreline. The independent belt field controls
// the extent of each landform, so changing its height need not move its boundary.
const INLAND: Band = Band(-0.18, -0.105);
const HILLS: Band = Band(0.31, 0.42);
const PLATEAU: Band = Band(0.535, 0.60);
const MOUNTAINS: Band = Band(0.595, 0.78);
const SUMMITS: Band = Band(0.80, 1.);

// Additive uplift and broad noise amplitudes, in blocks before erosion.
// Revision 14: scaled by k=0.6 from revision 13.
const HILL_RISE: f32 = 25.2;
const PLATEAU_RISE: f32 = 31.2;
const MOUNTAIN_RISE: f32 = 30.6;
const RIDGE_RISE: f32 = 45.;
const SUMMIT_RISE: f32 = 45.;
const HARD_ROCK_RISE: f32 = 84.;
const PLAIN_ROUGHNESS: f32 = 0.69;
const HILL_ROUGHNESS: f32 = 4.8;
const PLATEAU_ROUGHNESS: f32 = 1.08;
const MOUNTAIN_ROUGHNESS: f32 = 16.2;

// After erosion the bands measure height above sea level. Each band adds
// its amplitude to the previous one, flattening the top of the plateau.
// Revision 14: scaled by k=0.6 from revision 13.
const HILL_DETAIL: Band = Band(21., 39.);
const PLATEAU_DETAIL: Band = Band(49.2, 66.);
const MOUNTAIN_DETAIL: Band = Band(81., 174.);
const PLAIN_AMPLITUDE: f32 = 0.39;
const HILL_GAIN: f32 = 0.84;
const PLATEAU_DAMPING: f32 = 0.6;
const MOUNTAIN_GAIN: f32 = 3.6;

/// The weathered face of a single column. The drainage solve and the
/// erosion stencil stay immutable while small-scale ledges change soil retention.
pub(super) struct Hillside {
    pub height: f32,
    pub slope: f32,
    pub hardness: f32,
}

impl Hillside {
    /// Cut joints and resistant beds only into steep, exposed rock. A strata
    /// boundary follows the same signed world elevation across every region.
    pub(super) fn weather(
        &mut self,
        config: &WorldgenConfig,
        world: DVec2,
        water: f32,
    ) {
        if config.detail_frequency == 0. {
            return;
        }
        let detail = world * f64::from(config.detail_frequency);
        let variation = noise(config.seed, detail, 35);
        let ripple = noise(config.seed, detail * 3.4, 36);
        let scale = PLAIN_AMPLITUDE
            + HILL_GAIN * HILL_DETAIL.weight(self.height)
            - PLATEAU_DAMPING * PLATEAU_DETAIL.weight(self.height)
            + MOUNTAIN_GAIN * MOUNTAIN_DETAIL.weight(self.height);
        // Revision 14: scaled by k=0.6 from revision 13: slope and height bands.
        let exposed = Band(0.162, 0.558).weight(self.slope)
            * Band(12.6, 70.8).weight(self.height)
            * (1. - Band(0., 0.6).weight(water - self.height));
        self.height += (variation + 0.28 * ripple) * scale;
        if exposed == 0. {
            return;
        }

        // Long folds break into short buttresses along transverse fractures.
        // Soft beds erode back faster and hard rock has deeper open joints.
        let warped =
            detail + DVec2::new(f64::from(ripple), f64::from(variation)) * 0.13;
        let fold = noise(config.seed, warped * 0.68, 48);
        let fracture = noise(config.seed, warped * 2.75, 49).abs();
        let notch = 1. - Band(0.02, 0.33).weight(fracture);
        let shoulder = Band(-0.32, 0.30).weight(fold + 0.18 * ripple);
        self.height += exposed
            * ((shoulder - 0.5) * 10.2
                - (notch - 0.35) * (1.2 + 2.4 * self.hardness));

        // Flatten the shelves between scarps. The derivative of the smooth
        // step controls soil retention, so grass grows on ledges, not walls.
        // Alternate thick and thin beds, then vary their exposure over a
        // wider geological district. Both displacement and its derivative
        // agree on either side of each period boundary.
        let district = noise(config.seed, detail * 0.32, 50);
        // Revision 14: scaled by k=0.6 from revision 13: bed offsets, the 37.8 cycle and its four beds.
        let bedding =
            (self.height + variation * 4.8 + fold * 3. + district * 6.6)
                .rem_euclid(37.8);
        let (base, period) = if bedding < 6.6 {
            (0., 6.6)
        } else if bedding < 21.6 {
            (6.6, 15.)
        } else if bedding < 26.4 {
            (21.6, 4.8)
        } else {
            (26.4, 11.4)
        };
        let layer = (bedding - base) / period;
        let u = ((layer - 0.24) / 0.52).clamp(0., 1.);
        let continuity = Band(-0.38, 0.18).weight(district + 0.37 * fold);
        let strength = exposed
            * (0.52 + 0.35 * self.hardness)
            * (0.21 + 0.79 * continuity);
        self.height += strength * period * (u * u * (3. - 2. * u) - layer);
        self.slope *= 1. + strength * (6. * u * (1. - u) / 0.52 - 1.);
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Steep slopes alternate between cliff faces and shelves. Submerging
    /// the same slope must suppress both effects without moving its lake bed.
    #[test]
    fn scarps_preserve_drainage_and_ordered_layers() {
        let config: WorldgenConfig = serde_json::from_str(include_str!(
            "../../../../assets/content/data/horizon/worldgen/settings.json"
        ))
        .expect("shipping relief");
        let weathered = |point, height, slope, depth| {
            let mut face = Hillside {
                height,
                slope,
                hardness: 0.84,
            };
            face.weather(&config, point, height + depth);
            face
        };
        let mut shelves = 0;
        let mut cliffs = 0;
        for i in 0..10 {
            let point = DVec2::new(-3861. + f64::from(i) * 79., 2050.);
            let mut previous = f32::NEG_INFINITY;
            for step in 0..320 {
                let height = 148. + 0.25 * step as f32;
                let plain = weathered(point, height, 0.1, 0.);
                let lake = weathered(point, height, 1., 2.);
                assert_eq!(plain.height, lake.height);
                assert_eq!(lake.slope, 1.);
                let face = weathered(point, height, 1., 0.);
                assert!(face.height > previous, "folded bed at {height}");
                previous = face.height;
                shelves += usize::from(face.slope < 0.5);
                cliffs += usize::from(face.slope > 1.5);
            }
        }
        assert!(shelves > 200 && cliffs > 200);
    }
}
