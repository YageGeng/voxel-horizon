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
