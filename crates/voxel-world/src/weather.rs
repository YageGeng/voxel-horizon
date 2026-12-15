//! Server and standalone clients use the same bounded forecast cache. Neither
//! weather generation nor interest changes cause terrain streaming.
use crate::Generator;
use bevy::prelude::*;
use std::{
    collections::HashMap,
    sync::{Arc, Weak},
};
use voxel_core::{DayTime, Weather, WeatherCell, WeatherGrid, WeatherKey};
use voxel_worldgen::TerrainGenerator;

/// An ordered forecast installed by the authoritative connection.
#[derive(Resource)]
pub struct Forecast {
    pub issued: u64,
    pub grid: Box<WeatherGrid>,
}

/// A temporary circle of forecast cells. The center is in world blocks, and
/// radius zero selects the center cell alone. A cell is 512 blocks across.
#[derive(Debug, Clone, Copy)]
pub struct WeatherZone {
    pub center: IVec2,
    pub radius_cells: u16,
    pub conditions: Weather,
}

/// Store circles without allocating every covered cell, even across the signed coordinate seam.
struct TimedZone {
    footprint: (bevy::math::DVec2, f64),
    conditions: Weather,
    active: std::ops::Range<u64>,
}

/// Entries are shared across overlapping player windows and discarded on epoch change.
#[derive(Default)]
struct ForecastCache {
    source: Option<Weak<TerrainGenerator>>,
    epoch: u64,
    cells: HashMap<IVec2, WeatherCell>,
}

impl ForecastCache {
    /// A replacement generator invalidates the window even at an identical key.
    fn serves(&self, generator: &Generator) -> bool {
        self.source
            .as_ref()
            .is_some_and(|source| source.as_ptr() == Arc::as_ptr(&generator.0))
    }
}

/// The last forecast a single observer consumed or retained in its send queue.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct ForecastStamp(WeatherKey, u64);

/// The server owns the active zones. Only the resulting forecasts cross the wire.
#[derive(Default, Resource)]
pub struct WeatherSimulation {
    cache: ForecastCache,
    zones: Vec<TimedZone>,
    revision: u64,
}

impl WeatherSimulation {
    /// A newly created zone must refresh stationary clients even when time is paused.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Apply a zone now for the requested solar ticks, rounding its end up to a five-second
    /// boundary. The final interval blends back into the underlying weather. Last writer wins
    /// in overlapping cells and the previous zone resumes if it is still active.
    pub fn add_zone(
        &mut self,
        day: &DayTime,
        duration_ticks: u64,
        zone: WeatherZone,
    ) -> bool {
        const MAX_ZONES: usize = 64;
        let now = day.ticks;
        let air = zone.conditions;
        self.zones.retain(|z| z.active.end > now);
        if duration_ticks == 0
            || now == u64::MAX
            || !(0.0..=1.0).contains(&air.cloud)
            || !(0.0..=1.0).contains(&air.rain)
            || !air.wind.is_finite()
            || self.zones.len() >= MAX_ZONES
        {
            tracing::warn!(
                "rejecting weather zone at {} with duration {} ticks and {} active zones",
                zone.center,
                duration_ticks,
                self.zones.len()
            );
            return false;
        }
        let start = now - now % WeatherKey::INTERVAL;
        let end = now
            .saturating_add(duration_ticks)
            .div_ceil(WeatherKey::INTERVAL)
            .saturating_mul(WeatherKey::INTERVAL);
        tracing::info!(
            "applying {:?} around {} for {} cells from solar tick {} to {}",
            air.kind(),
            zone.center,
            zone.radius_cells,
            now,
            end
        );
        let center = zone.center.div_euclid(IVec2::splat(WeatherKey::SIZE));
        // Use double precision to square the distance between the two signed coordinate limits.
        self.zones.push(TimedZone {
            footprint: (
                center.as_dvec2(),
                f64::from(zone.radius_cells).powi(2),
            ),
            conditions: air,
            active: start..end,
        });
        self.cache.cells.clear();
        self.revision = self.revision.wrapping_add(1);
        true
    }

    /// Skip an unchanged observer without sharing that observer's state with
    /// other cameras or peers. Rebinding a world can advance the revision.
    pub fn window_since(
        &mut self,
        generator: &Generator,
        key: WeatherKey,
        previous: &mut Option<ForecastStamp>,
    ) -> Option<WeatherGrid> {
        if *previous == Some(ForecastStamp(key, self.revision))
            && self.cache.serves(generator)
        {
            return None;
        }
        let grid = self.window(generator, key);
        *previous = Some(ForecastStamp(key, self.revision));
        Some(grid)
    }

    /// Retain at most a fixed number of distinct forecast cells even if many
    /// players teleport during one interval. Evicting a cell cannot change it.
    pub fn window(
        &mut self,
        generator: &Generator,
        key: WeatherKey,
    ) -> WeatherGrid {
        const LIMIT: usize = 4096;
        let cache = &mut self.cache;
        if !cache.serves(generator) {
            tracing::debug!(
                "starting weather simulation for seed {}",
                generator.config().seed
            );
            // A server may create a zone before the first player subscribes.
            if cache.source.replace(Arc::downgrade(&generator.0)).is_some() {
                self.zones.clear();
                self.revision = self.revision.wrapping_add(1);
            }
            cache.cells.clear();
        }
        if cache.epoch != key.start
            || cache.cells.len() + WeatherGrid::SIDE.pow(2) > LIMIT
        {
            cache.cells.clear();
            cache.epoch = key.start;
            self.zones.retain(|z| z.active.end > key.start);
        }
        WeatherGrid::gather(key, |coord| {
            *cache.cells.entry(coord).or_insert_with(|| {
                let endpoints =
                    [key.start, key.start.saturating_add(WeatherKey::INTERVAL)]
                        .map(|tick| {
                            self.zones.iter().rev().find_map(|timed| {
                                let (center, radius_squared) = timed.footprint;
                                (timed.active.contains(&tick)
                                    && center
                                        .distance_squared(coord.as_dvec2())
                                        <= radius_squared)
                                    .then_some(timed.conditions)
                            })
                        });
                generator
                    .config()
                    .forecast_with(coord, key.start, endpoints)
            })
        })
    }

    /// Drop stale world data even if a later world starts in the same cell and solar interval.
    pub(crate) fn leave(
        mut commands: Commands<'_, '_>,
        mut weather: ResMut<'_, Self>,
    ) {
        commands.remove_resource::<Forecast>();
        *weather = Self::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use voxel_assets::ContentRules;
    use voxel_core::WorldSeed;

    /// Sharing, eviction and replacing a seed all work without generating a terrain region.
    #[test]
    fn adjacent_interests_reuse_cells_without_building_terrain() {
        let rules = ContentRules::load_dir(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/content"),
        )
        .unwrap();
        let world = |seed| {
            Generator::from_settings(
                &rules.worldgen,
                &rules.blocks.0,
                Some(WorldSeed(seed)),
            )
            .unwrap()
        };
        let a = world(7);
        let b = world(177);
        let mut simulation = WeatherSimulation::default();
        let at = |x| WeatherKey::at(IVec2::new(x, -1), 34500);
        let mut observer = None;
        let first = simulation.window_since(&a, at(0), &mut observer).unwrap();
        assert!(simulation.window_since(&a, at(0), &mut observer).is_none());
        let mut peer = None;
        assert_eq!(
            simulation.window_since(&a, at(0), &mut peer),
            Some(first.clone())
        );
        let _ = simulation.window(&a, at(-1));
        // A one-cell move replaces a single column, regardless of the horizon budget.
        let area = WeatherGrid::SIDE.pow(2);
        assert_eq!(simulation.cache.cells.len(), area + WeatherGrid::SIDE);
        for i in 1..=170 {
            let _ = simulation.window(&a, at(i * 4096));
            assert!(simulation.cache.cells.len() <= 4096);
        }
        assert_eq!(first, simulation.window(&a, at(0)));
        assert_eq!(a.0.erosion_cache_stats().builds, 0);
        let day = DayTime {
            ticks: 34_500,
            advance: false,
        };
        let zone = WeatherZone {
            center: IVec2::new(-1, -1),
            radius_cells: u16::MAX,
            conditions: voxel_core::WeatherKind::Storm.into(),
        };
        let edge = WeatherKey::at(IVec2::splat(i32::MIN), day.ticks);
        let far = simulation.window(&a, edge);
        assert!(!simulation.add_zone(&day, 0, zone));
        assert!(!simulation.add_zone(
            &day,
            450,
            WeatherZone {
                conditions: Weather {
                    rain: f32::NAN,
                    ..zone.conditions
                },
                ..zone
            }
        ));
        assert_eq!(simulation.revision(), 0);
        assert!(simulation.add_zone(&day, 450, zone));
        assert_eq!(far, simulation.window(&a, edge));
        let storm = simulation.window_since(&a, at(0), &mut observer).unwrap();
        assert_ne!(first, storm);
        assert_eq!(simulation.window_since(&a, at(0), &mut peer), Some(storm));
        assert!(simulation.cache.cells.len() <= 2 * area);
        let second = simulation.window_since(&b, at(0), &mut observer).unwrap();
        assert!(simulation.window_since(&b, at(0), &mut observer).is_none());
        assert_eq!(
            simulation.window_since(&b, at(0), &mut peer),
            Some(second.clone())
        );
        assert!(simulation.zones.is_empty());
        assert_eq!(simulation.cache.cells.len(), area);
        assert_eq!(second, WeatherSimulation::default().window(&b, at(0)));
        assert_eq!(b.0.erosion_cache_stats().builds, 0);
    }
}
