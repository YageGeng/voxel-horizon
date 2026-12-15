// Shore foam: broken white foam where water is shallow, as in Complementary, judged by the
// length of water the view ray crosses to the bed behind the surface in the opaque scene's
// depth. Unlike the height over that bed point, the length does not shrink at grazing
// views, where a bank far behind the surface would otherwise foam a wide band in front of
// it. A height pattern from the ripple normal map breaks the foam band into patches and
// flecks.
import voxel_render::water_normals::foam_height;
import voxel_render::water_optics::{water_normal, water_normal_sampler, sky_light};
import super::water_refraction::WaterBed;

// Linear color of foam, a little blue like Complementary's.
const FOAM: vec3<f32> = vec3(0.9, 0.95, 1.05);
// Water length, in blocks, below which foam starts. The shallowest voxel water stands about
// 0.89 above its bed, so only the edges where a bank rises right behind the water foam,
// not whole one-block terraces.
const FOAM_DEPTH: f32 = 0.9;
// Gain on the foam band before the pattern's height (0..1) is taken off it: foam is thick
// at the bank, where the band exceeds the pattern everywhere, and breaks into flecks where
// the band falls to the pattern's highs.
const FOAM_SPREAD: f32 = 1.68;
// Foam on water under the open sky, and the share of it covered water keeps: sheltered
// water is calmer and foams less.
const SHELTERED_FOAM: f32 = 0.4;

// A falling column seeds a moving fringe on the neighboring surface. Two
// counter-moving scales of the existing wave height break the solid band into
// rolling lobes and short-lived flecks, independently of the pool's depth.
fn impact_foam(p: vec3<f32>, current: vec4<f32>, time: f32) -> f32 {
    // The receiving surface meets the column at an integer height. Keep the
    // froth around that joint, even between consecutive one-block steps.
    let height = abs(fract(p.y + 0.5) - 0.5);
    let band = 1.0 - smoothstep(0.06, 0.44, height);
    let mask = current.w * band * (1.0 - smoothstep(0.40, 0.86, -current.y));
    // Fold the pattern around the landing so a vertical face never stretches it.
    let position = p.xz + vec2(0.5, -0.75) * p.y;
    let drift = vec2(0.19, -0.32) * time;
    let surge = foam_height(water_normal, water_normal_sampler, position * 0.75 + drift);
    let bubbles = foam_height(water_normal, water_normal_sampler, position * 2.5 - drift.yx * 1.75);
    // Leave dark gaps even near the jet, with a moving strand of bubbles
    // carried beyond the denser patch where the column meets the surface.
    let froth = mask * 0.90 + (surge - 0.5) * 1.45 + (bubbles - 0.5) * 1.35;
    let lace = 1.0 - smoothstep(0.0, 0.09, abs(froth - 0.39));
    return smoothstep(0.0, 0.40, mask) * (0.11 * mask + 0.56 * smoothstep(0.51, 1.06, froth) + 0.18 * lace);
}

// Share (0..1) of an upward water face at `position`, with face normal `normal`, that foam
// covers, over `bed`, the bed straight behind it, under sky light `sky_light` (0..1). Only
// views with a scene color copy foam; everything else gets 0.
fn foam_cover(position: vec3<f32>, normal: vec3<f32>, bed: WaterBed, skylight: f32) -> f32 {
    var foam = 0.0;
    @if(VIEW_TRANSMISSION_TEXTURE && DEPTH_PREPASS) {
        // A point above the surface is not this water's bed, and bottomless water under the
        // sky never foams.
        if normal.y > 0.5 && bed.point.y <= position.y {
            let edge = saturate(1.0 - bed.path / FOAM_DEPTH);
            // The pattern eats into the foam band, breaking it into patches and flecks.
            let breakup = foam_height(water_normal, water_normal_sampler, position.xz);
            // Breakers spread farther upwind, but sheltered pools stay calm.
            let chop = saturate(length(sky_light.air.xy) * 0.04);
            foam = saturate(edge * (FOAM_SPREAD + chop * 0.34) - breakup)
                * mix(SHELTERED_FOAM, 1.0, skylight);
        }
    }
    return foam;
}
