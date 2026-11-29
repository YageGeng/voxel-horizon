# Greedy Meshing Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Merge adjacent identical full-side faces into large tiled quads in the chunk mesher, bringing radius-12 VRAM peak to ≤ 1.5 GB with unchanged visuals.

**Architecture:** Baking tags every face that covers a whole cell side with a `TileKey` (side, orientation, texture layer). The mesher records such faces with uniform AO into a per-thread `FaceMask` instead of emitting them, then a greedy pass per side and slice turns maximal rectangles into single quads whose UVs tile (sampler set to `Repeat`). All other faces are emitted exactly as today.

**Tech Stack:** Rust 2024, glam, Bevy 0.20.1 (`ImageSamplerDescriptor`), criterion benches.

**Spec:** `docs/superpowers/specs/2026-11-29-greedy-meshing-design.md`

## Global Constraints

- Radius 12; tour ×3 on RTX 4060 Laptop: game VRAM peak ≤ 1.5 GB (raw `nvidia-smi` peak, same method as last round), 0 Out of Memory.
- Visuals unchanged: texture orientation, AO, animation, leaf cutout, glass/water translucency (`static_chunk` and tour screenshots).
- `mesh_surface` / `mesh_noise` bench ≤ 1.5× the pre-change baseline (currently `mesh_surface` 0.54–0.58 ms).
- Initial load (5292 chunks, currently 2.1–2.5 s) no more than 20% slower.
- Only faces with `on_boundary && full` merge; slabs, stairs, cross plants are emitted per face as today.
- Merge only faces whose four AO levels are equal, and equal between the merged faces.
- AGENTS.md: English doc comment on every new function, typed-builder for structs with > 3 fields, fully qualified `tracing::` macros, rule 13 (types + `impl`, no free helpers), tests only in `#[cfg(test)] mod tests` or `tests/`.
- No `git commit` unless the user explicitly allows it (AGENTS.md rule 2); commit steps below are "ask, then commit".

## Review Focus

1. A meshing task panics mid-build → the thread-local mask keeps stale cells → the next chunk on that thread must not show ghost faces (Task 3 `begin_clears_cells_left_by_a_panicked_build`).
2. Rotated full faces (logs lying on X or Z) → merged UVs must scale along the face's own `r`/`u` axes so the texture keeps its direction (Task 2 `push_tile_scales_uv_along_rotated_axes`).
3. Solid and translucent faces with the same texture layer at adjacent cells → must never merge across render layers (Task 3 `translucent_and_solid_never_merge`).
4. Faces culled by a neighbour chunk at the chunk border → must not be recorded in the mask (existing `neighbor_chunk_blocks_cull_border_face`, kept passing in Task 3).
5. Random dense terrain → merged area equals the number of visible faces, no face lost or doubled (Task 3 `merged_area_matches_visible_faces`).

---

### Task 1: `TileKey` baked on full boundary faces

**Files:**
- Modify: `crates/voxel-block/src/state.rs` (add `TileKey`, `BakedFace.tile`)
- Modify: `crates/voxel-block/src/bake.rs:305-313` (set `tile`)
- Modify: `crates/voxel-block/src/lib.rs` (export `TileKey`)
- Test: `crates/voxel-block/src/bake.rs` (`mod tests`), `crates/voxel-block/src/state.rs` (`mod tests`)

**Interfaces:**
- Produces (in `voxel_block`):
  ```rust
  #[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
  pub struct TileKey { pub side: Face, pub orientation: u8, pub layer: u16 }
  impl TileKey {
      pub const UVS: [Vec2; 4];                       // (0,1),(1,1),(1,0),(0,0)
      pub fn new(side: Face, corners: &[Vec3; 4], layer: u16) -> TileKey;
      pub fn corners(self) -> [Vec3; 4];              // unit-cell corners
  }
  // BakedFace gains: #[builder(default)] pub tile: Option<TileKey>
  ```
- `orientation` = bits x,y,z of `corners[0]` (bits 0–2) and of `corners[1]` (bits 3–5), each coordinate rounded to 0/1.
- `corners()` decodes: `c0`, `c1` from the bits; with `n = side.normal().as_vec3()` and `r = c1 - c0`: `c2 = c1 + n.cross(r)`, `c3 = c0 + n.cross(r)`.

- [ ] **Step 0: Record the bench baseline (before any change)**

Run: `cargo bench -p voxel-mesh -- --save-baseline pre-greedy`
Expected: `mesh_surface` and `mesh_noise` times printed; baseline saved.

- [ ] **Step 1: Write failing tests**

In `bake.rs` tests:
```rust
#[test]
fn full_cube_faces_carry_tile_keys() {
    let r = build_with(&[("stone", &cube("stone", "Opaque"))]).unwrap();
    let s = r.state(r.default_state(r.block_by_name("stone").unwrap()));
    assert!(s.faces.iter().all(|f| f.tile.is_some_and(|t| {
        Some(t.side) == f.ao_face && t.layer == f.texture.base_layer
            && t.corners() == f.corners && f.uvs == TileKey::UVS
    })));
}

#[test]
fn rotated_log_tiles_decode_to_baked_corners() {
    let r = build_with(&[("log", LOG)]).unwrap();
    let log = r.default_state(r.block_by_name("log").unwrap());
    let y = r.state(log).faces.clone();
    let x = r.state(r.with_property(log, "axis", "x").unwrap()).faces.clone();
    for f in y.iter().chain(&x) {
        assert_eq!(f.tile.map(TileKey::corners), Some(f.corners));
    }
    // Same side, different rotation → different key.
    let up = |fs: &[BakedFace]| fs.iter().find(|f| f.cull == Some(Face::Up)).and_then(|f| f.tile);
    assert_ne!(up(&y).map(|t| t.orientation), up(&x).map(|t| t.orientation));
}

#[test]
fn partial_and_cross_faces_have_no_tile() {
    // Slab sides/top (not full) and cross quads (not on boundary).
}
```
The third test uses the existing slab model and `("cross", …)` fixtures in `MODELS`: every slab face except `Down` and every cross face has `tile == None`; the slab `Down` face has `Some`.

- [ ] **Step 2: Run to verify they fail**

Run: `cargo test -p voxel-block`
Expected: compile error, `TileKey` / `tile` not found.

- [ ] **Step 3: Implement `TileKey` and set `tile` in `BlockBaker`**

In the `Shape::Cuboid` arm set `.tile((quad.on_boundary && quad.full).then(|| TileKey::new(turned, &rotated_corners, texture.base_layer)))`, reusing the same rotated corners passed to `.corners(...)`. Cross faces leave the default `None`. Update other `BakedFace::builder()` call sites only if the compiler requires it (the field is `#[builder(default)]`).

- [ ] **Step 4: Run to verify they pass**

Run: `cargo test -p voxel-block && cargo clippy -p voxel-block --tests -- -D warnings`
Expected: all pass, no warnings.

- [ ] **Step 5: Ask the user, then commit**

`feat(block): tag full boundary faces with tile keys`

---

### Task 2: Tiled quad output and repeat sampler

**Files:**
- Modify: `crates/voxel-mesh/src/buffers.rs` (add `push_tile`, share vertex writing with `push_face`)
- Modify: `crates/voxel-assets/src/texture_array.rs:168-173` (address modes)
- Test: `crates/voxel-mesh/src/buffers.rs` (`mod tests`), `crates/voxel-assets/src/texture_array.rs` (`mod tests`)

**Interfaces:**
- Consumes: `TileKey` (Task 1).
- Produces:
  ```rust
  impl MeshBuffers {
      /// Appends one merged quad: `tile`'s unit corners scaled by `extent`
      /// (1 on the normal axis) and placed at `origin`; UVs tile once per cell.
      pub(crate) fn push_tile(&mut self, origin: Vec3, tile: TileKey, extent: Vec3, ao: u8);
  }
  ```
- Positions: `origin + corner * extent`. UVs: `TileKey::UVS[i] * Vec2::new(extent.dot(r.abs()), extent.dot(u.abs()))` with `r = c1 - c0`, `u = c3 - c0`. Normal: `tile.side.normal()`. `uv1`: `[tile.layer, AO_BRIGHTNESS[ao]]` on all four vertices. Index pattern `[0,1,2,0,2,3]`.
- `push_face` and `push_tile` both delegate to one private method writing four vertices and six indices; no duplicated loops.

- [ ] **Step 1: Write failing tests**

```rust
#[test]
fn push_tile_scales_positions_and_uvs() {
    // Up face, r = +X, u = -Z; extent 3 (x) × 2 (z).
    let up = TileKey::new(Face::Up, &[
        Vec3::new(0.,1.,1.), Vec3::new(1.,1.,1.), Vec3::new(1.,1.,0.), Vec3::new(0.,1.,0.)], 7);
    let mut b = MeshBuffers::default();
    b.push_tile(Vec3::new(4., 0., 4.), up, Vec3::new(3., 1., 2.), 3);
    assert_eq!(b.positions[2], [7.0, 1.0, 4.0]);
    assert_eq!(b.uv0, vec![[0.,2.],[3.,2.],[3.,0.],[0.,0.]]);
    assert!(b.uv1.iter().all(|v| v == &[7.0, 1.0]));
    assert_eq!(b.indices.len(), 6);
}

#[test]
fn push_tile_scales_uv_along_rotated_axes() {
    // Up face rotated: r = +Z, u = +X; extent 3 (x) × 2 (z) → uv 2 × 3.
    let up = TileKey::new(Face::Up, &[
        Vec3::new(0.,1.,0.), Vec3::new(0.,1.,1.), Vec3::new(1.,1.,1.), Vec3::new(1.,1.,0.)], 0);
    let mut b = MeshBuffers::default();
    b.push_tile(Vec3::ZERO, up, Vec3::new(3., 1., 2.), 3);
    assert_eq!(b.uv0[2], [2.0, 0.0]);
    assert_eq!(b.uv0[0], [0.0, 3.0]);
}
```
In `texture_array.rs`:
```rust
#[test]
fn sampler_repeats_for_tiled_quads() {
    let mut b = TextureArrayBuilder::default();
    b.push("a", &image(4, 4, 1), None).unwrap();
    let ImageSampler::Descriptor(d) = b.finish().image.sampler else { panic!() };
    assert_eq!((d.address_mode_u, d.address_mode_v),
        (ImageAddressMode::Repeat, ImageAddressMode::Repeat));
}
```

- [ ] **Step 2: Run to verify they fail**

Run: `cargo test -p voxel-mesh buffers && cargo test -p voxel-assets sampler`
Expected: `push_tile` not found; address modes are `ClampToEdge`.

- [ ] **Step 3: Implement `push_tile` and the repeat address modes**

- [ ] **Step 4: Run to verify they pass**

Run: `cargo test -p voxel-mesh -p voxel-assets && cargo clippy -p voxel-mesh -p voxel-assets --tests -- -D warnings`
Expected: all pass (existing `push_face` tests unchanged).

- [ ] **Step 5: Ask the user, then commit**

`feat(mesh): emit tiled quads and repeat block texture sampling`

---

### Task 3: `FaceMask` greedy merge in the mesher

**Files:**
- Create: `crates/voxel-mesh/src/greedy.rs` (`MaskCell`, `FaceMask`)
- Modify: `crates/voxel-mesh/src/lib.rs` (`mod greedy;`)
- Modify: `crates/voxel-mesh/src/mesher.rs` (`MeshScratch.mask`, `FaceEmitter::emit`, `ChunkMesher::build`)
- Test: `crates/voxel-mesh/src/greedy.rs` and `crates/voxel-mesh/src/mesher.rs` (`mod tests`)

**Interfaces:**
- Consumes: `TileKey` (Task 1), `MeshBuffers::push_tile` (Task 2).
- Produces (crate-private):
  ```rust
  /// Packed mask entry; 0 = empty.
  #[derive(Clone, Copy, Eq, PartialEq)]
  struct MaskCell(u32);   // layer bits 0–15, orientation 16–21, ao 22–23, translucent 24, present 25
  impl MaskCell {
      fn new(tile: TileKey, ao: u8, translucent: bool) -> MaskCell;
      fn tile(self, side: Face) -> TileKey;
      fn ao(self) -> u8;
      fn translucent(self) -> bool;
  }
  /// One 32×32 mask per side and slice (6 × 32³ u32, ~768 KB).
  pub(crate) struct FaceMask { cells: Box<[u32]>, dirty: bool }
  impl Default for FaceMask        // allocates zeroed cells
  impl FaceMask {
      /// Clears cells left behind by a build that panicked.
      pub(crate) fn begin(&mut self);
      pub(crate) fn insert(&mut self, cell: IVec3, tile: TileKey, ao: u8, translucent: bool);
      /// Greedy-merges every recorded face into `data`, leaving the mask empty.
      pub(crate) fn merge_into(&mut self, data: &mut ChunkMeshData);
  }
  ```
- Layout: index = `side.index() * 32768 + d * 1024 + b * 32 + a`, where `d` is the chunk coordinate on the side's normal axis and `(a, b)` the other two axes in x→y→z order.
- `insert` sets `dirty = true`; `merge_into` sets it `false` after the pass; `begin` zero-fills only when `dirty`.
- Greedy per side and slice, rows `b`, columns `a`: at a non-empty cell, grow width `w` while the cell equals; grow height `h` while all `w` cells of the next row equal; zero the rectangle; emit `push_tile(origin, cell.tile(side), extent, cell.ao())` into `data.translucent` or `data.solid` (for translucent also push the rectangle centre `origin + extent * mean(tile.corners())` into `quad_centers`).
- `FaceEmitter::emit` gets one extra parameter `mask: &mut FaceMask`: a visible face with `face.tile == Some(t)` and four equal AO levels goes to `mask.insert(cell, t, levels[0], translucent)`; everything else keeps the current path. `ChunkMesher::build` calls `scratch.mask.begin()` before the block loop and `scratch.mask.merge_into(&mut data)` after it.

- [ ] **Step 1: Write failing tests**

In `greedy.rs`:
```rust
#[test]
fn begin_clears_cells_left_by_a_panicked_build() {
    let mut mask = FaceMask::default();
    mask.insert(IVec3::ZERO, up_tile(), 3, false);   // simulated abandoned build
    mask.begin();
    let mut data = ChunkMeshData::default();
    mask.merge_into(&mut data);
    assert!(data.is_empty());
}

#[test]
fn merge_leaves_the_mask_empty() {
    // insert a 4×4 patch, merge twice: first → 1 quad, second → nothing.
}
```
In `mesher.rs` tests (update counts that merging changes, with a comment):
- `adjacent_blocks_share_hidden_faces` → `6`; `glass_culls_same_block` → `translucent.quad_count() == 6`; `uniform_stone_without_neighbors_draws_its_shell` → `6`.
- New:
```rust
#[test]
fn flat_layer_merges_into_six_quads() {
    // 32×32 stone layer at y = 0.
    let m = mesh(&r, &layer);
    assert_eq!(m.solid.quad_count(), 6);
    let top = (0..6).find(|q| near(m.solid.normals[q * 4], [0., 1., 0.])).unwrap();
    let max = m.solid.uv0[top * 4..top * 4 + 4].iter().fold(0.0f32, |a, uv| a.max(uv[0]).max(uv[1]));
    assert!((max - 32.0).abs() < 1e-6);
}

#[test]
fn non_uniform_ao_faces_stay_single() {
    // 5×5 stone floor at y = 0, one stone on top at (2,1,2).
    // Every quad whose four uv1 AO values differ has area 1; at least 8 such quads exist.
}

#[test]
fn translucent_and_solid_never_merge() {
    // Fixture gains "tinted": Translucent cube using texture "stone", so only
    // the translucent bit differs. stone at (1,1,1), tinted at (1,1,2):
    // solid 6 quads (south face visible through tinted), translucent 5
    // (north face hidden by stone); tops do not merge across layers;
    // translucent quad_centers.len() == translucent.quad_count().
}

#[test]
fn merged_area_matches_visible_faces() {
    // Pseudo-random 50% stone chunk (fixed LCG seed). Sum of |c1-c0|·|c3-c0|
    // over solid quads == count of (stone cell, side) whose neighbour in the
    // chunk is air or outside the chunk; and quad_count() is smaller than it.
}
```
Existing `translucent_records_quad_centers`, `ao_*`, `slab_side_top_corners_lean_up`, `neighbor_chunk_blocks_cull_border_face`, `uv1_*` keep their current expectations.

- [ ] **Step 2: Run to verify they fail**

Run: `cargo test -p voxel-mesh`
Expected: `greedy` items missing; the updated counts fail (still 10 / 10 / 6144).

- [ ] **Step 3: Implement `greedy.rs` and wire it into the mesher**

- [ ] **Step 4: Run to verify they pass**

Run: `cargo test --workspace && cargo clippy --workspace --tests --examples --benches -- -D warnings && cargo fmt --all --check`
Expected: all pass; fix any downstream count assertions in `voxel-world` / `voxel-render` tests only if they assert per-face counts, each with a comment that merging changed it.

- [ ] **Step 5: Bench against the baseline**

Run: `cargo bench -p voxel-mesh -- --baseline pre-greedy`
Expected: `mesh_surface` and `mesh_noise` ≤ 1.5× baseline.

- [ ] **Step 6: Ask the user, then commit**

`perf(mesh): greedy-merge full faces with uniform ambient occlusion`

---

### Task 4: Visual and VRAM verification

**Files:**
- Modify: none unless a check fails (fixes go back to the owning task's code with a regression test).

- [ ] **Step 1: Static scene screenshot**

Run: `VOXEL_SCREENSHOT=/tmp/vh-shots/static_greedy.png cargo run -q -p voxel-render --example static_chunk`
Expected: same as `/tmp/vh-shots/static_minors.png` (textures not stretched, logs/planks oriented as before, glass/water/leaves unchanged, no pixel cracks at block edges).

- [ ] **Step 2: Tour ×3 with VRAM sampling**

Run three times, sampling `nvidia-smi --query-gpu=memory.used --format=csv,noheader,nounits -lms 200` in the background:
`cargo run -p voxel-game --release --example tour -- /tmp/vh-shots/tour-greedy-N`
Expected: each run peak ≤ 1.5 GB, no Out of Memory, initial load ≤ 1.2× 2.1–2.5 s, fps reported; screenshots match the previous tour.

- [ ] **Step 3: Record results in the ledger and report to the user**

Peaks, load times, fps, bench ratios. If the VRAM target is missed, report it as a decision point (no silent target change).
