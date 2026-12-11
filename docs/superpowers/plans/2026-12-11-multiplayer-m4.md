# Multiplayer M4 Implementation Plan: YSM Catalog & Distribution, Remote Avatar Sync & Stress Verification

> **Master Spec**: [`docs/superpowers/specs/2026-12-11-multiplayer-master-design.md`](../specs/2026-12-11-multiplayer-master-design.md)
> **Scope**: M4 — Server pre-installed YSM catalog announcement & read-only `pack_hash` download with client cache and `default` placeholder, remote player equipment/swing/roulette/config-form/spatial-audio sync, and multi-player dispersed-exploration + concentrated-building tick p95/p99 & bandwidth stress verification.

---

## Stage Breakdown & Verification Gates

### M4-1: M4 Protocol (`voxel-protocol`), Server Pre-Installed YSM Catalog & Read-Only Distribution
- **Deliverables**:
  - Bump `PROTOCOL_VERSION = 6` in `crates/voxel-protocol`:
    - `PackHash([u8; 32])`, `YsmPackEntry`, `PlayerAppearanceWire`, `ConfigValueWire`, `RemoteActionState`.
    - `ControlC2S`: `RequestYsmPack`, `SetAppearance`, `TriggerExtraAnim`, `TriggerSwing`.
    - `ControlS2C`: `YsmCatalog`, `PlayerAppearanceUpdated`, `PlayerActionUpdated`.
    - `StreamS2C`: `YsmPackChunk { pack_hash, offset, total_len, data }` (256 KiB chunking well inside `MAX_STREAM_FRAME_BYTES`).
  - Server-side `YsmCatalogStore` (`crates/voxel-server/src/ysm.rs`, zero GPU/render deps):
    - Scans configured `--models <path>` directory for valid `.zip` packs via `voxel-ysm`, computes `PackHash` with `blake3`, enforces size caps (32 MiB), announces `YsmCatalog` on join, validates `SetAppearance` strictly against `default` + catalog (zero client uploads!), streams `YsmPackChunk`s on demand with backpressure, and persists player appearance in `SavedServerPlayer`.
  - Client-side cache & download (`crates/voxel-avatar` + `crates/voxel-game/src/net/`):
    - Checks `SaveRoot/ysm_cache/<hex_hash>.zip`; if missing, wears `default` as placeholder, requests pack once per `PackHash`, verifies `blake3` digest on completion, writes atomically to cache, loads into `AvatarLibrary`, and swaps wearers live.
- **Verification**:
  - Integration tests covering catalog announcement, non-catalog model rejection, chunked read-only download + BLAKE3 verification + cache hit, `default` placeholder → live model swap, and appearance persistence across restart.
  - Zero GPU/render/window/audio deps in `voxel-server`, zero Bevy in `voxel-protocol`/`voxel-net`/`voxel-physics`, zero free helper functions.

### M4-2: Remote Player Equipment, Swing, Roulette Animations, Config Forms & Spatial Audio Sync
- **Deliverables**:
  - Server broadcasts `PlayerActionUpdated` on main-hand/off-hand item change, knapping state change, `TriggerSwing`, and `TriggerExtraAnim` (with authoritative start `Tick`), and replays all online players' appearances & actions to newly joining clients.
  - Client mirrors remote players' main-hand/off-hand items into their `Inventory`/`HotbarSelection` (so `HeldModel::follow` renders 3D held items automatically), triggers `HandSwing`, drives remote `AvatarRoot` extra animations with tick-synced phase and public config form values, and plays avatar-local sounds spatially at each remote `AvatarRoot`.
- **Verification**:
  - Dual-client integration tests verifying held main/off-hand sync, hand swing sync, roulette animation start-tick + lock sync, public config form value sync, and late-joiner state catch-up.

### M4-3: Multi-Player Tick p95/p99 & Bandwidth Stress Suite + Final Master Spec Audit
- **Deliverables**:
  - Automated headless stress test suite (`crates/voxel-server/tests/`) measuring tick p50/p95/p99 and per-client outbound bytes/sec under:
    1. **Dispersed exploration** (8 concurrent players in distinct regions).
    2. **Concentrated building** (8–16 concurrent players in one cluster moving, editing blocks, and sharing chests).
  - Final full-workspace audit (`cargo test --workspace`, `cargo clippy --workspace --all-targets`, dependency tree checks, and `AGENTS.md` Rules 6 & 13 check).
