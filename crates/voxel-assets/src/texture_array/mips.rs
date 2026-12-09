//! Layer-major RGBA8 mipmaps for blended and alpha-tested voxel textures.

/// One animation frame, the filtering selected for its texture and its per-layer tables.
#[derive(Debug, typed_builder::TypedBuilder)]
pub(super) struct TextureLayer {
    /// RGBA8 texels of this frame, edge × edge.
    pub(super) pixels: Vec<u8>,
    /// `[frames, frame_ms]` of the texture this frame belongs to.
    pub(super) animation: [u32; 2],
    /// Keeps the cutout silhouette while filtering mips.
    #[builder(default)]
    pub(super) preserve_coverage: bool,
    /// `[strength, threshold]` of the texture's emission; zero for unlit textures.
    #[builder(default)]
    pub(super) emission: [f32; 2],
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
            // Pushing checks that the edge is a power of two, so every level halves evenly.
            let next = if self.preserve_coverage {
                Self::downsample::<true>(texels, edge)
            } else {
                Self::downsample::<false>(texels, edge)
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
            let layer = TextureLayer::builder()
                .pixels(pixels.clone())
                .animation([1, 1])
                .preserve_coverage(preserve_coverage)
                .build();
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
