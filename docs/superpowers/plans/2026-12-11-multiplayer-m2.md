# Multiplayer M2 Implementation Plan: Prediction, Reconciliation, Authoritative Edits, Fluid & Clock Sync

> **Master Spec**: [`docs/superpowers/specs/2026-12-11-multiplayer-master-design.md`](../specs/2026-12-11-multiplayer-master-design.md)
> **Scope**: M2 — Shared 64 Hz movement physics with client prediction & 20 Hz server reconciliation, smooth remote player interpolation, authoritative block mining/placement (with all-player & drop occupancy checks), fluid & `DayTime` sync, and 100 ms RTT / 2% packet-loss acceptance verification.

---

## Stage Breakdown & Verification Gates

### M2-1: Shared 64 Hz Player Kinematics (`voxel-physics`) & M2 Protocol (`voxel-protocol`)
- **Deliverables**:
  - Extract pure deterministic player movement integrator (`PLAYER_FIXED_HZ = 64`, `PlayerMotion`, `MovementInput`, quantized wish/flags) into `crates/voxel-physics` (zero Bevy), and wire `crates/voxel-player/src/physics.rs` to use it directly.
  - Extend `crates/voxel-protocol` (bump `PROTOCOL_VERSION = 2`):
    - `DatagramC2S::InputBatch { frames: Vec<PlayerInputFrame> }` (redundant window of recent 64 Hz input frames fitting within `MAX_DATAGRAM_BYTES`).
    - `PlayerSnapshot` in `DatagramS2C::WorldSnapshot` extended with `last_acked_seq: InputSeq`, `velocity: [f32; 3]`, `on_ground: bool`, `in_water: bool`.
    - `ControlC2S`: `StartMining`, `CancelMining`, `FinishMining`, `PlaceBlock`, `RequestChunkResync`.
    - `ControlS2C`: `BlockActionAck` (alongside existing `DayTimeSync`).
- **Verification**:
  - `cargo tree -p voxel-protocol` and `cargo tree -p voxel-physics` remain zero-Bevy.
  - `cargo test -p voxel-physics -p voxel-protocol -p voxel-player` and `cargo clippy --workspace --all-targets` pass with zero warnings.
  - Zero module-level free helper functions in new/modified code.

### M2-2: Authoritative Server 64 Hz Movement, Mining/Placement, Fluid & DayTime (`voxel-server`)
- **Deliverables**:
  - Explicit fixed clocks in `voxel-server`: 64 Hz `PlayerMotion` stepping, 20 Hz `WorldSnapshot` & world tick, 250 ms fluid flow, periodic `DayTimeSync`.
  - Per-player redundant `InputBatch` deduplication & 64 Hz movement execution (frozen if feet chunk unloaded).
  - Authoritative mining timer & validation (`StartMining` / `CancelMining` / `FinishMining`), authoritative block placement with reach/raycast/all-online-players + dropped-items AABB occupancy validation, `RequestChunkResync` single-chunk resend, and `ChunkEdited` → `ChunkDelta` broadcast (including fluid edits).
- **Verification**:
  - `cargo tree -p voxel-server` has ZERO GPU/render/window/audio crates.
  - `cargo test -p voxel-server` verifies redundant input stepping, mining timing rejection/acceptance, multi-player placement occupancy rejection, fluid `ChunkDelta` broadcast, and `DayTimeSync`.

### M2-3: Client 64 Hz Prediction/Reconciliation, Remote Interpolation & Remote Edits (`voxel-player` + `voxel-game`)
- **Deliverables**:
  - Client `Time<Fixed>` at 64 Hz, `PredictionBuffer` ring buffer, redundant `InputBatch` transmission, reconciliation & replay on `WorldSnapshot`, exponential `VisualOffset` smoothing.
  - `RemoteInterpolator` component for smooth remote player movement/yaw/pitch and animation state (`Velocity`, `OnGround`, `InWater`).
  - `RemoteWorld` mining & block placement send reliable `ControlC2S` commands instead of mutating local chunks directly; `ChunkDelta` revision gaps automatically trigger `ControlC2S::RequestChunkResync`; `DayTimeSync` updates client `DayTime`.
- **Verification**:
  - Existing single-player tests stay 100% green (`cargo test --workspace`).
  - `cargo clippy --workspace --all-targets` zero warnings.

### M2-4: 100 ms RTT / 2% Loss Simulation & End-to-End M2 Acceptance Suite
- **Deliverables**:
  - Network impairment harness (100 ms RTT, 2% datagram drop, jitter) for integration testing.
  - End-to-end dual-client + server tests verifying:
    1. Smooth movement, prediction, reconciliation, and remote interpolation under 100 ms RTT / 2% loss.
    2. Authoritative mining & placement across 2 clients (including player-overlap rejection and `ChunkDelta` sync).
    3. Fluid propagation and `DayTimeSync` alignment across clients.
- **Verification**:
  - `cargo test --workspace` and `cargo clippy --workspace --all-targets` pass with zero warnings.
  - Full `AGENTS.md` Rules 6 & 13 audit across all M2 code.
