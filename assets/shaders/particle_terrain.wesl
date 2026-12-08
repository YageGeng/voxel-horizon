// `TerrainMotion` prepends DEBRIS_GRAVITY, DEBRIS_MAX_STEP and DEBRIS_TERMINAL, which the CPU
// light bounds share.
// The effect module supplies material slots 0/1 and the per-instance terrain origin and page.
// Match Aabb::collision_cell_bounds and VoxelCollider's separated Y/X/Z sweep, including
// obstacles reaching half a block above their owner cell.
fn debris_cell(cell: vec3<i32>) -> vec4<u32> {
    let props = properties[properties_array_index];
    let local_cell = cell - props.terrain_origin;
    if any(local_cell < vec3<i32>(0)) || any(local_cell >= vec3<i32>(32)) {
        return vec4<u32>(0u); // Outside this envelope, unloaded cells are solid.
    }
    // World X/Z form a 2D rectangle; consecutive array layers represent consecutive world Y.
    let uv = vec2<i32>(local_cell.x, local_cell.z + 32 * i32(props.terrain_page));
    return vec4<u32>(round(textureLoad(material_texture_0, uv, local_cell.y, 0) * 255.0));
}

// The table stores exact float bits, including arbitrary authored sub-block coordinates.
fn debris_word(index: u32) -> u32 {
    let width = textureDimensions(material_texture_1).x;
    let uv = vec2<i32>(i32(index % width), i32(index / width));
    let b = vec4<u32>(round(textureLoad(material_texture_1, uv, 0) * 255.0));
    return b.x | (b.y << 8u) | (b.z << 16u) | (b.w << 24u);
}

// Decode three consecutive table words into one corner of a baked collision box.
fn debris_corner(index: u32) -> vec3<f32> {
    return bitcast<vec3<f32>>(vec3<u32>(debris_word(index), debris_word(index + 1u), debris_word(index + 2u)));
}

// Bodies already overlapping an obstacle are ignored, as in the gameplay sweep.
fn debris_clip(lo: vec3<f32>, hi: vec3<f32>, box_lo: vec3<f32>, box_hi: vec3<f32>, axis: u32, motion: f32) -> f32 {
    let a = (axis + 1u) % 3u;
    let b = (axis + 2u) % 3u;
    let epsilon = 0.00001;
    let skin = 0.0001;
    if box_lo[a] >= hi[a] - epsilon || lo[a] >= box_hi[a] - epsilon ||
       box_lo[b] >= hi[b] - epsilon || lo[b] >= box_hi[b] - epsilon {
        return motion;
    }
    if motion > 0.0 && box_lo[axis] >= hi[axis] - epsilon {
        return min(motion, max(0.0, box_lo[axis] - hi[axis] - skin));
    }
    if motion < 0.0 && box_hi[axis] <= lo[axis] + epsilon {
        return max(motion, min(0.0, box_hi[axis] - lo[axis] + skin));
    }
    return motion;
}

// Clip one axis of the chip's motion against every owner cell whose geometry can reach the sweep.
fn debris_sweep(center: vec3<f32>, half_size: f32, axis: u32, motion: f32) -> f32 {
    if abs(motion) < 0.00000012 { return motion; }
    let lo = center - vec3<f32>(half_size);
    let hi = center + vec3<f32>(half_size);
    var step = vec3<f32>(0.0);
    step[axis] = motion;
    let swept_lo = min(lo, lo + step);
    var first = vec3<i32>(floor(swept_lo));
    if swept_lo.y - f32(first.y) <= 0.5 {
        first.y -= 1;
    }
    let end = vec3<i32>(ceil(max(hi, hi + step)));
    var allowed = motion;
    for (var y = first.y; y < end.y; y++) {
        for (var z = first.z; z < end.z; z++) {
            for (var x = first.x; x < end.x; x++) {
                let cell = vec3<i32>(x,y,z);
                let bytes = debris_cell(cell);
                let kind = bytes.w & 6u;
                if kind == 2u { continue; } // Empty cells, including out-of-world air.
                let cell_lo = vec3<f32>(cell);
                if kind == 0u {
                    allowed = debris_clip(lo,hi,cell_lo,cell_lo+vec3<f32>(1.0),axis,allowed);
                } else {
                    let start = debris_word(bytes.x | (bytes.y << 8u));
                    let count = debris_word(start);
                    for (var n = 0u; n < count; n++) {
                        let index = start + 1u + 6u * n;
                        allowed = debris_clip(lo,hi,cell_lo + debris_corner(index),
                            cell_lo + debris_corner(index+3u),axis,allowed);
                    }
                }
                if allowed == 0.0 { return 0.0; }
            }
        }
    }
    return allowed;
}

// Advance the chip on the bounded physics clock, then sample the light at its destination.
fn update_debris_terrain(piece: ptr<function,Particle>) {
    let dt = min(sim_params.delta_time, DEBRIS_MAX_STEP);
    // Hanabi ages particles before applying update modifiers. Restore the bounded simulation clock.
    (*piece).age = (*piece).age - max(0.0, sim_params.delta_time - dt);
    (*piece).velocity.y = max(-DEBRIS_TERMINAL, (*piece).velocity.y - DEBRIS_GRAVITY * dt);
    let delta = (*piece).velocity * dt;
    let half_size = (*piece).f32_0 * 0.5;
    let axes = vec3<u32>(1u,0u,2u);
    var grounded = false;
    for (var i = 0u; i < 3u; i++) {
        let axis = axes[i];
        let moved = debris_sweep((*piece).position, half_size, axis, delta[axis]);
        (*piece).position[axis] += moved;
        if abs(moved - delta[axis]) > 0.00000012 {
            (*piece).velocity[axis] = 0.0;
            if axis == 1u { grounded = true; }
        }
    }
    if grounded {
        let grip = max(0.0, 1.0 - 12.0 * dt);
        (*piece).velocity.x *= grip;
        (*piece).velocity.z *= grip;
    }
    let light = debris_cell(vec3<i32>(floor((*piece).position)));
    if (light.w & 1u) != 0u {
        (*piece).u32_0 = light.z | 256u;
    }
    // A newly emitted chip remains hidden until its first valid light sample, including in caves.
    let fade = clamp(((*piece).lifetime - (*piece).age) / 0.15, 0.0, 1.0);
    (*piece).size = select(0.0, (*piece).f32_0 * fade, (*piece).u32_0 != 0u);
    (*piece).f32x4_0 = properties[properties_array_index].sunlight;
}
