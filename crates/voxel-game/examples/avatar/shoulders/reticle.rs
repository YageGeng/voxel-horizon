//! Pixel assertions for the actual shoulder camera framebuffer.
use bevy::prelude::*;
use std::io;

/// Which object or indicator should be visible at the eye-ray projection.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Sight {
    Clear,
    Blocked,
    ThroughAvatar,
}

/// Physical pixel coordinates of an independently projected eye-ray hit.
#[derive(Clone, Copy)]
pub(crate) struct ProjectedReticle {
    pub(super) center: Vec2,
    pub(super) scale: f32,
    pub(super) sight: Sight,
}

impl ProjectedReticle {
    /// Samples the image in logical pixels relative to the independently computed projection.
    fn sample(self, image: &Image, offset: Vec2) -> io::Result<Vec3> {
        let p = (self.center + offset * self.scale).round().as_uvec2();
        Ok(image
            .get_color_at(p.x, p.y)
            .map_err(io::Error::other)?
            .to_srgba()
            .to_vec3())
    }

    /// Checks all four arms and their gaps, and distinguishes the normal plus from a warning cross.
    pub(crate) fn validate(self, image: &Image) -> io::Result<()> {
        let blocked = self.sight == Sight::Blocked;
        let lit = |offset| -> io::Result<bool> {
            let color = self.sample(image, offset)?;
            Ok(if blocked {
                color.x > 0.90 && color.y < 0.81 && color.z < 0.48
            } else {
                color.min_element() > 0.78
            })
        };
        for cardinal in [Vec2::X, Vec2::NEG_X, Vec2::Y, Vec2::NEG_Y] {
            // On a diagonal, x and y advance by three physical pixels along the first four pixels of the arm.
            let axis = if blocked {
                (cardinal + cardinal.perp()).normalize()
            } else {
                cardinal
            };
            let mut arm = false;
            for delta in [-1., 0., 1.] {
                arm |= lit(axis * 4. + axis.perp() * delta)?;
            }
            if !arm || lit((axis + axis.perp()) * 4.)? {
                return Err(io::Error::other(format!(
                    "expected {} at projected target {}",
                    if blocked {
                        "occlusion warning"
                    } else {
                        "clear crosshair"
                    },
                    self.center
                )));
            }
        }
        if self.sight == Sight::ThroughAvatar {
            // This pose puts the reticle fully inside the head. Compare against bare stone in
            // the same frame, and require surrounding hair so hiding the entire avatar cannot pass.
            let wall = self.sample(image, Vec2::new(-80., 5.))?;
            let mut hair: f32 = 0.;
            for sign in [-1., 1.] {
                let inner = self.sample(image, Vec2::new(sign * 7., 5.))?;
                hair = hair.max(
                    self.sample(image, Vec2::new(sign * 32., 5.))?
                        .distance(wall),
                );
                if inner.distance(wall) > 0.17 {
                    return Err(io::Error::other(format!(
                        "skin covers near target at {} (stone {wall}, sampled {inner})",
                        self.center
                    )));
                }
            }
            if hair < 0.24 {
                return Err(io::Error::other(
                    "near target capture is missing the surrounding avatar",
                ));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A centered HUD cross or a plain white backdrop must not validate an off-center hit.
    #[test]
    fn verifies_cross_at_projected_pixel_only() {
        let mut image = Image::default();
        image.resize(bevy::render::render_resource::Extent3d {
            width: 100,
            height: 60,
            depth_or_array_layers: 1,
        });
        for y in 0u32..60 {
            for x in 0u32..100 {
                let dx = x.abs_diff(30);
                let dy = y.abs_diff(20);
                let color =
                    if (dx == 0 && dy < 8) || (dy == 0 && dx < 8) || x > 70 {
                        Color::WHITE
                    } else {
                        Color::BLACK
                    };
                image.set_color_at(x, y, color).unwrap();
            }
        }
        let check = |x| {
            ProjectedReticle {
                center: Vec2::new(x, 20.),
                scale: 1.,
                sight: Sight::Clear,
            }
            .validate(&image)
        };
        check(30.).unwrap();
        assert!(check(50.).is_err());
        assert!(check(82.).is_err());
    }
}
