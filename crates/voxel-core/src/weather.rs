//! Weather is addressed in absolute 512-block cells. The wire representation
//! and interpolation are shared without depending on a renderer or simulation.
use glam::{DVec2, IVec2, Vec2};
use serde::{Deserialize, Serialize};

/// Local cloud and precipitation coverage in [0,1], with wind in horizontal blocks per second.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Weather {
    pub cloud: f32,
    pub rain: f32,
    pub wind: Vec2,
}

/// Display categories derived from continuous fields, also used by reproducible camera tours.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum WeatherKind {
    Clear,
    Cloudy,
    Rain,
    Storm,
}

impl Weather {
    /// Translation along each horizontal axis in blocks per solar second.
    pub const ADVECTION: f64 = 0.1;

    /// Clouds move across the map continuously even while the classification stays unchanged.
    pub fn kind(self) -> WeatherKind {
        if self.wind.length_squared() >= 24.5 * 24.5 {
            WeatherKind::Storm
        } else if self.rain >= 0.1 {
            WeatherKind::Rain
        } else if self.cloud >= 0.2 {
            WeatherKind::Cloudy
        } else {
            WeatherKind::Clear
        }
    }

    /// Interpolate components before deriving headings, speeds or weather categories.
    fn lerp(self, other: Self, t: f32) -> Self {
        Self {
            cloud: self.cloud + (other.cloud - self.cloud) * t,
            rain: self.rain + (other.rain - self.rain) * t,
            wind: self.wind.lerp(other.wind, t),
        }
    }
}

/// A consistent atmospheric preset for previews, independent of the world's forecast.
impl From<WeatherKind> for Weather {
    /// Include a light breeze even in clear weather to keep the water surface moving.
    fn from(kind: WeatherKind) -> Self {
        match kind {
            WeatherKind::Clear => Self {
                cloud: 0.085,
                rain: 0.,
                wind: Vec2::new(1.6, 0.45),
            },
            WeatherKind::Cloudy => Self {
                cloud: 0.61,
                rain: 0.,
                wind: Vec2::new(4., 2.),
            },
            WeatherKind::Rain => Self {
                cloud: 0.86,
                rain: 0.55,
                wind: Vec2::new(-4.5, 3.2),
            },
            WeatherKind::Storm => Self {
                cloud: 1.,
                rain: 1.,
                wind: Vec2::new(24., -10.),
            },
        }
    }
}

/// Each forecast endpoint needs two coverage bytes and two signed wind components.
#[derive(
    Clone, Copy, Default, Debug, PartialEq, Eq, Deserialize, Serialize,
)]
pub struct WeatherCode {
    cloud: u8,
    rain: u8,
    wind: [i16; 2],
}

impl From<Weather> for WeatherCode {
    /// Saturating float casts also bound unusually strong pressure gradients.
    #[expect(
        clippy::cast_sign_loss,
        reason = "Coverage saturates to the unsigned 0..255 wire range."
    )]
    fn from(value: Weather) -> Self {
        Self {
            cloud: (value.cloud * 255.).round() as u8,
            rain: (value.rain * 255.).round() as u8,
            wind: value.wind.to_array().map(|v| (v * 128.).round() as i16),
        }
    }
}

impl From<WeatherCode> for Weather {
    /// Decode before interpolating so opposite winds cancel smoothly.
    fn from(value: WeatherCode) -> Self {
        Self {
            cloud: f32::from(value.cloud) / 255.,
            rain: f32::from(value.rain) / 255.,
            wind: Vec2::from_array(value.wind.map(f32::from)) / 128.,
        }
    }
}

/// Absolute game tick and horizontal impact position. Clients resolve the visible ground.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct Lightning {
    pub tick: u64,
    pub point: [i32; 2],
}

/// A cell forecasts the endpoint of its interval, so even a 5 s cadence animates smoothly.
#[derive(
    Clone, Copy, Default, Debug, PartialEq, Eq, Deserialize, Serialize,
)]
pub struct WeatherCell {
    pub now: WeatherCode,
    pub next: WeatherCode,
    pub strike: Option<Lightning>,
}

/// Shared interest key for the integrated and dedicated servers.
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq, Deserialize, Serialize)]
pub struct WeatherKey {
    pub center: [i32; 2],
    pub start: u64,
}

impl WeatherKey {
    /// Each cell covers sixteen 32-block chunks per side.
    pub const SIZE: i32 = 512;
    /// Five real seconds at the normal simulation pace.
    pub const INTERVAL: u64 = 5 * crate::TICKS_PER_SECOND as u64;

    /// Negative positions belong to the cell to the left of zero. The use of
    /// integer Euclidean division also handles the last representable world block.
    pub fn at(point: IVec2, tick: u64) -> Self {
        Self {
            center: point.to_array().map(|x| x.div_euclid(Self::SIZE)),
            start: tick - tick % Self::INTERVAL,
        }
    }

    /// A client never needs to allocate a peer-controlled grid or interpret an invalid center.
    pub fn valid(self) -> bool {
        self.start.is_multiple_of(Self::INTERVAL)
            && self.center.into_iter().all(|v| {
                (i32::MIN / Self::SIZE..=i32::MAX / Self::SIZE).contains(&v)
            })
    }
}

/// Fixed-size interest window. The outer cells allow movement and cover the visible horizon.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
pub struct WeatherGrid {
    pub key: WeatherKey,
    cells: [WeatherCell; Self::SIDE * Self::SIDE],
}

impl WeatherGrid {
    pub const SIDE: usize = 5;
    const RADIUS: i32 = Self::SIDE as i32 / 2;

    /// Visit absolute cell coordinates in stable row-major order.
    pub fn gather(
        key: WeatherKey,
        mut get: impl FnMut(IVec2) -> WeatherCell,
    ) -> Self {
        let center = IVec2::from_array(key.center);
        Self {
            key,
            // A decoded, invalid key may name an extreme integer. Keep its
            // identity for validation without overflowing neighbor arithmetic.
            cells: std::array::from_fn(|i| {
                let offset = IVec2::new(
                    (i % Self::SIDE) as i32,
                    (i / Self::SIDE) as i32,
                ) - IVec2::splat(Self::RADIUS);
                get(center.saturating_add(offset))
            }),
        }
    }

    /// Bilinearly sample *cell centers* and blend the two endpoints. If a new
    /// window is late, hold the edge value instead of extrapolating a gust.
    #[expect(
        clippy::indexing_slicing,
        clippy::cast_sign_loss,
        reason = "The lower corner is clamped to SIDE - 2 before reading four cells."
    )]
    pub fn sample(&self, point: DVec2, tick: f64) -> Weather {
        let grid = point / f64::from(WeatherKey::SIZE)
            - IVec2::from_array(self.key.center).as_dvec2()
            + (f64::from(Self::RADIUS) - 0.5);
        let local =
            grid.clamp(DVec2::ZERO, DVec2::splat((Self::SIDE - 1) as f64));
        let base = local.floor().min(DVec2::splat((Self::SIDE - 2) as f64));
        let blend = (local - base).as_vec2();
        let t = ((tick - self.key.start as f64) / WeatherKey::INTERVAL as f64)
            .clamp(0., 1.) as f32;
        let i = base.y as usize * Self::SIDE + base.x as usize;
        let at = |cell: WeatherCell| {
            Weather::from(cell.now).lerp(cell.next.into(), t)
        };
        let row = |offset| {
            at(self.cells[offset]).lerp(at(self.cells[offset + 1]), blend.x)
        };
        row(i).lerp(row(i + Self::SIDE), blend.y)
    }

    /// The same strike appears in every window covering its parent cell.
    pub fn strikes(&self) -> impl Iterator<Item = Lightning> + '_ {
        self.cells.iter().filter_map(|cell| cell.strike)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Adjacent interest windows have identical spatial and temporal interpolation,
    /// including centers at negative coordinates and future packets arriving early.
    #[test]
    fn grid_centers_edges_and_time_are_continuous() {
        let left = WeatherKey::at(IVec2::splat(-1), 151);
        assert_eq!((left.center, left.start), ([-1, -1], 150));
        let make = |key| {
            WeatherGrid::gather(key, |p| {
                let now = Weather {
                    cloud: if p.x < 0 { 1. } else { 0. },
                    rain: if p.y < 0 { 1. } else { 0. },
                    wind: Vec2::new(8., -5.),
                };
                WeatherCell {
                    now: now.into(),
                    next: Weather::default().into(),
                    strike: None,
                }
            })
        };
        let a = make(left);
        let b = make(WeatherKey::at(IVec2::ZERO, 299));
        assert_eq!(a.sample(DVec2::splat(-256.), 125.).rain, 1.);
        assert_eq!(b.sample(DVec2::splat(256.), 150.).rain, 0.);
        assert_eq!(
            a.sample(DVec2::ZERO, 225.),
            Weather {
                cloud: 0.25,
                rain: 0.25,
                wind: Vec2::new(4., -2.5)
            }
        );
        assert_eq!(a.sample(DVec2::splat(1e12), 310.), Weather::default());
        for x in -500..=500 {
            let p = DVec2::new(f64::from(x), f64::from(x) * -0.5);
            assert_eq!(a.sample(p, 201.25), b.sample(p, 201.25));
        }
    }

    /// Quantization preserves ordinary wind direction, storm speeds and all four categories.
    #[test]
    fn weather_roundtrip_preserves_categories() {
        for kind in [
            WeatherKind::Clear,
            WeatherKind::Cloudy,
            WeatherKind::Rain,
            WeatherKind::Storm,
        ] {
            let air = Weather::from(kind);
            let decoded = Weather::from(WeatherCode::from(air));
            assert_eq!(decoded.kind(), kind);
            assert!(decoded.wind.abs_diff_eq(air.wind, 0.004));
            assert!((decoded.cloud - air.cloud).abs() < 0.002);
            assert!((decoded.rain - air.rain).abs() < 0.002);
        }
    }
}
