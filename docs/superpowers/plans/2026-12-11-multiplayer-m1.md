# Multiplayer M1 Implementation Plan: Protocol, Transport, Headless Server & Dual-World Client

> **Master Spec**: [`docs/superpowers/specs/2026-12-11-multiplayer-master-design.md`](../specs/2026-12-11-multiplayer-master-design.md)
> **Scope**: M1 — Two clients connect to the same authoritative server (`voxel-server` standalone or same-process integrated server), stream independent terrain regions without evicting each other's chunks, and see each other's avatars and live movement when meeting.

---

## Architecture Overview

M1 introduces three new crates and connects the existing client (`voxel-game`, `voxel-scene`, `voxel-world`, `voxel-ui`, `voxel-player`, `voxel-avatar`) to them:

1. **`crates/voxel-protocol`** (pure Rust, zero Bevy):
   - Protocol version, stable network IDs (`SessionId`, `NetEntityId`, `ChunkEpoch`, `Tick`, `InputSeq`), and `ContentDigest`.
   - Versioned `postcard` message envelopes across 3 logical channels:
     - Reliable control (`ControlC2S` / `ControlS2C`)
     - Independent unidirectional bulk streams (`StreamS2C`: `ChunkSnapshot`, `ChunkDelta`)
     - Unreliable datagrams (`DatagramC2S` / `DatagramS2C`)
   - Network chunk snapshot codec (palette of `BlockId`s + 1/2-byte cell indices + zlib compression + strict uncompressed size limit).
2. **`crates/voxel-net`** (zero Bevy):
   - Thin `Transport` / session endpoints decoupled from async runtimes (`NetServer`, `NetClient`, `ConnectionId`).
   - `LocalChannel` (bounded in-memory channel pair for same-process integrated server ↔ client, passing exact `voxel-protocol` messages with zero shared ECS state).
   - `QuicTransport` (built on `quinn` + `tokio` + `rcgen`/`rustls`, supporting concurrent connections, bounded unidirectional chunk streams, and unreliable datagrams).
3. **`crates/voxel-server`** (headless library + executable, zero GPU/window/audio/render deps):
   - `ServerRuntime` / `VoxelServerPlugin` running on headless `voxel-world` (`MinimalPlugins` + `StatesPlugin` + `VoxelWorldPlugin`).
   - Handshake verification (`PROTOCOL_VERSION` + `ContentDigest`), per-player `StreamingAnchor`, per-connection chunk interest & revision tracking with feet-first priority and in-flight budget, `ChunkEdited` → `ChunkDelta` forwarding, and 20 Hz `WorldSnapshot` pose broadcasts.
   - Supports both standalone CLI execution (`voxel-server`) and same-process integrated server thread (with dynamic "Open to LAN" QUIC listener attachment).
4. **Client Dual-World & Multiplayer UI** (`voxel-world`, `voxel-scene`, `voxel-ui`, `voxel-game`):
   - Remote world mirror mode on client `App`: disables local `ChunkPlanner` / `GenTask` / `WorldSave`, applies `ChunkSnapshot` / `ChunkDelta` / `UnloadChunks` directly into `ChunkMap` + `ChunkData` + `NeedsMesh`.
   - Remote player entity replication (non-`LocalPlayer` `Player` entities rendered automatically by `voxel-avatar`).
   - Stable persisted client `PlayerId` + display name.
   - Title screen "Multiplayer" join page + in-game "Open to LAN" + CLI `--connect` / `--name` flags for fast testing.

---

## Stage Breakdown & Verification Gates

### M1-1: `crates/voxel-protocol`
- **Deliverables**:
  - New workspace crate `crates/voxel-protocol` (zero Bevy).
  - Workspace dependencies added in root `Cargo.toml` (`postcard`, `blake3`, etc. in semantic alphabetical groups).
  - Types: `PROTOCOL_VERSION`, `ContentDigest`, `SessionId`, `NetEntityId`, `ChunkEpoch`, `Tick`, `InputSeq`.
  - Messages: `ControlC2S`, `ControlS2C`, `StreamS2C`, `DatagramC2S`, `DatagramS2C`, `PlayerSnapshot`, `RejectReason`.
  - Framing & encoding: versioned `Envelope`, length-prefixed frame helpers with strict max-size guards, `encode_chunk_snapshot` / `decode_chunk_snapshot` with decompression bomb protection.
- **Verification**:
  - `cargo tree -p voxel-protocol` contains zero `bevy*` crates.
  - `cargo test -p voxel-protocol` covers envelope roundtrips, uniform & dense chunk codec roundtrips, compression ratio, corrupt/oversized frame rejection, and `ContentDigest` determinism.
  - `cargo clippy --workspace --all-targets` zero warnings.

### M1-2: `crates/voxel-net`
- **Deliverables**:
  - New workspace crate `crates/voxel-net` (zero Bevy).
  - Non-blocking poll/send `NetServer` & `NetClient` traits/handles supporting control, unidirectional bulk streams (with bounded concurrency), and datagrams.
  - `LocalChannel` bounded in-memory transport pair.
  - `QuicTransport` (`quinn` + `tokio` + ephemeral self-signed TLS via `rcgen` / `rustls`) supporting loopback/LAN/IP direct connections and multi-client accept.
- **Verification**:
  - `cargo tree -p voxel-net` contains zero `bevy*` crates.
  - `cargo test -p voxel-net` verifies `LocalChannel` and `QuicTransport` multi-client control + chunk stream + datagram roundtrips and clean disconnect/shutdown.
  - `cargo clippy --workspace --all-targets` zero warnings.

### M1-3: `crates/voxel-server`
- **Deliverables**:
  - New workspace crate `crates/voxel-server` (lib + binary).
  - `ServerConfig` (`typed-builder`), `ServerHandle` (for integrated thread lifecycle + dynamic LAN QUIC bind), `VoxelServerPlugin`.
  - Handshake, per-player `StreamingAnchor`, per-connection chunk streaming queue (feet-first priority, in-flight limit, `ChunkSnapshot` + `ChunkDelta` + `UnloadChunks`), 20 Hz `WorldSnapshot` broadcast.
- **Verification**:
  - `cargo tree -p voxel-server` contains ZERO `wgpu`, `bevy_render`, `bevy_winit`, `bevy_ui`, `bevy_audio`, `bevy_hanabi`, `voxel-scene`, `voxel-render`.
  - Headless integration tests (`crates/voxel-server/tests/`): 2 clients connect to one server over QUIC (and via `LocalChannel`), explore distant regions independently without evicting each other's chunks, then move together and observe each other's `PlayerJoined` and live `WorldSnapshot` poses.
  - `cargo clippy --workspace --all-targets` zero warnings.

### M1-4: Client Dual-World Integration, Remote World View & UI
- **Deliverables**:
  - Remote-world mirror mode in `voxel-world` / `voxel-scene` (client receives `ChunkSnapshot`/`ChunkDelta`/`UnloadChunks` without running local `ChunkPlanner`/`GenTask`/`WorldSave`).
  - Client networking plugin in `voxel-game`: persistent `PlayerId`, integrated server launcher on single-player world entry, QUIC client connector, remote `Player` entity spawning/pose syncing, and local `PlayerPose` publishing.
  - Title screen "Multiplayer" page (address + player name) + in-game "Open to LAN" action + CLI `--connect` / `--name`.
- **Verification**:
  - Existing single-player and workspace tests stay green (`cargo test --workspace`).
  - Dual-client integration test verifying client-side mirror chunk loading, remote player spawning, and clean disconnect/return to title.
  - `cargo clippy --workspace --all-targets` zero warnings.
