//! Layer-major RGBA8 mipmaps for blended and alpha-tested voxel textures.

/// One animation frame and the filtering selected for its texture.
#[derive(Debug)]
pub(super) struct TextureLayer {
    pub(super) pixels: Vec<u8>,
    pub(super) animation: [u32; 2],
    pub(super) preserve_coverage: bool,
}

impl TextureLayer {
    /// Appends the original pixels and the complete chain, correcting only the uploaded cutout mips.
    pub(super) fn append_mips(self, mut edge: usize, data: &mut Vec<u8>) {
        let mut level = self.pixels;
        let coverage = self.preserve_coverage.then(|| {
            let texels = level.as_chunks::<4>().0;
            (
                texels.iter().filter(|p| p[3] >= 128).count() as u64,
                texels.len().max(1) as u64,
            )
        });
        data.extend_from_slice(&level);
        while edge > 1 {
            let texels = level.as_chunks::<4>().0;
            let next = match (self.preserve_coverage, edge % 2) {
                (false, _) => Self::downsample::<false>(texels, edge),
                (true, 0) => Self::downsample::<true>(texels, edge),
                (true, _) => Self::downsample_odd_cutout(texels, edge),
            };
            let start = data.len();
            data.extend_from_slice(&next);
            if let Some((visible, total)) = coverage {
                // The next level must average physical opacity, not the adjusted alpha sent to the GPU.
                let count =
                    ((next.len() / 4) as u64 * visible + total / 2) / total;
                Self::restore_coverage(
                    data.get_mut(start..).expect("just appended mip"),
                    count as usize,
                );
            }
            level = next;
            edge /= 2;
        }
    }

    /// Box-filters four texels at a time. The ordinary path compiles to straight channel averages.
    fn downsample<const CUTOUT: bool>(
        texels: &[[u8; 4]],
        edge: usize,
    ) -> Vec<u8> {
        let half = edge / 2;
        let mut next = Vec::with_capacity(half * half * 4);
        for y in 0..half {
            for x in 0..half {
                let i = 2 * (y * edge + x);
                let mut rgb = [0_u32; 3];
                let mut alpha = 0;
                for offset in [0, 1, edge, edge + 1] {
                    let [r, g, b, a] =
                        texels.get(i + offset).copied().unwrap_or_default();
                    alpha += u32::from(a);
                    // Empty texels carry no pigment in a cutout. Weighting by opacity keeps
                    // their black RGB from darkening the distant leaves and flowers.
                    let weight = if CUTOUT { u32::from(a) } else { 1 };
                    for (sum, channel) in rgb.iter_mut().zip([r, g, b]) {
                        *sum += weight * u32::from(channel);
                    }
                }
                let weight = if CUTOUT { alpha.max(1) } else { 4 };
                next.extend(rgb.map(|sum| (sum / weight) as u8));
                next.push((alpha / 4) as u8);
            }
        }
        next
    }

    /// Integrates coverage and pigment over each destination texel's full fractional source area.
    fn downsample_odd_cutout(texels: &[[u8; 4]], edge: usize) -> Vec<u8> {
        let half = edge / 2;
        let mut next = Vec::with_capacity(half * half * 4);
        // An odd edge is 2*half+1. In units of 1/half, destination x overlaps
        // source columns 2*x..=2*x+2 by half-x, half and x+1 respectively.
        let widths = |x: usize| [half - x, half, x + 1];
        let area = (edge as u64).pow(2);
        for y in 0..half {
            for x in 0..half {
                let mut rgb = [0_u64; 3];
                let mut alpha = 0;
                for (dy, h) in widths(y).into_iter().enumerate() {
                    for (dx, w) in widths(x).into_iter().enumerate() {
                        let i = (2 * y + dy) * edge + 2 * x + dx;
                        let [r, g, b, a] =
                            texels.get(i).copied().unwrap_or_default();
                        let opacity = u64::from(a) * w as u64 * h as u64;
                        alpha += opacity;
                        for (sum, channel) in rgb.iter_mut().zip([r, g, b]) {
                            *sum += opacity * u64::from(channel);
                        }
                    }
                }
                next.extend(rgb.map(|sum| (sum / alpha.max(1)) as u8));
                next.push((alpha / area) as u8);
            }
        }
        next
    }

    /// Makes the nearest representable number of texels pass the renderer's half-alpha threshold.
    fn restore_coverage(level: &mut [u8], wanted: usize) {
        let pixels = level.as_chunks_mut::<4>().0;
        let mut histogram = [0_usize; 256];
        for [.., alpha] in pixels.iter() {
            *histogram
                .get_mut(usize::from(*alpha))
                .expect("u8 alpha bin") += 1;
        }
        // Faint input alphas can round to zero. Transparent holes stay empty.
        let wanted = wanted.min(pixels.len() - histogram[0]);
        if histogram[128..].iter().sum::<usize>() == wanted {
            return;
        }
        if wanted == 0 {
            for [.., alpha] in pixels {
                *alpha = (*alpha).min(127);
            }
            return;
        }
        // Rank nonempty texels by opacity. Equal contributions at the boundary are common
        // with binary masks, so distribute the remaining visible texels across those ties.
        let mut keep = wanted;
        for (cutoff, &ties) in histogram.iter().enumerate().skip(1).rev() {
            if keep > ties {
                keep -= ties;
                continue;
            }
            let mut phase = 0;
            for [.., alpha] in pixels {
                if usize::from(*alpha) == cutoff {
                    phase += keep;
                    *alpha = if phase >= ties {
                        phase -= ties;
                        128
                    } else {
                        127
                    };
                } else {
                    *alpha =
                        (usize::from(*alpha) * 128 / cutoff).min(255) as u8;
                }
            }
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Opaque strips on either edge cover the same area through odd-sized mip transitions.
    #[test]
    fn odd_cutout_mips_include_the_outer_row_and_column() {
        for (edge, expected) in
            [(3_usize, &[141][..]), (5, &[0, 204, 204, 244, 163][..])]
        {
            for mirrored in [false, true] {
                let pixels = (0..edge * edge)
                    .flat_map(|i| {
                        let (x, y) = if mirrored {
                            (edge - 1 - i % edge, edge - 1 - i / edge)
                        } else {
                            (i % edge, i / edge)
                        };
                        let visible = x > edge / 2 || y > edge / 2;
                        [36, 211, 80, if visible { 255 } else { 0 }]
                    })
                    .collect();
                let layer = TextureLayer {
                    pixels,
                    animation: [1, 1],
                    preserve_coverage: true,
                };
                let mut output = Vec::new();
                layer.append_mips(edge, &mut output);
                let mut alpha: Vec<_> = output[edge * edge * 4..]
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|p| p[3])
                    .collect();
                if mirrored {
                    alpha[..(edge / 2).pow(2)].reverse();
                }
                assert_eq!(alpha, expected, "edge {edge}, mirrored {mirrored}");
            }
        }
    }

    /// Cutout filtering keeps a sparse red silhouette without changing blended RGBA or the base mip.
    #[test]
    fn cutout_coverage_filters_color_and_keeps_unbiased_source_opacity() {
        // Three quadrants each contain one red texel. The invisible background carries blue RGB.
        let pixels: Vec<_> = (0..16)
            .flat_map(|i| {
                if [0, 2, 8].contains(&i) {
                    [200, 0, 0, 255]
                } else {
                    [0, 0, 200, 0]
                }
            })
            .collect();
        for preserve_coverage in [false, true] {
            let layer = TextureLayer {
                pixels: pixels.clone(),
                animation: [1, 1],
                preserve_coverage,
            };
            let mut data = Vec::new();
            layer.append_mips(4, &mut data);
            assert_eq!(&data[..64], &pixels);
            let mip = data[64..80].as_chunks::<4>().0;
            if preserve_coverage {
                assert_eq!(mip.iter().filter(|p| p[3] >= 128).count(), 1);
                assert!(mip[..3].iter().all(|p| p[..3] == [200, 0, 0]));
                assert_eq!(mip[3], [0; 4]);
                assert_eq!(&data[80..], &[200, 0, 0, 47]);
            } else {
                assert_eq!(mip[0], [50, 0, 150, 63]);
                assert_eq!(&data[80..], &[37, 0, 162, 47]);
            }
        }
    }
}
