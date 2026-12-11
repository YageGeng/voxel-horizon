# Multiplayer M3 Implementation Plan: Concurrent Containers, Drops, Knapping & Atomic Checkpoint Persistence

> **Master Spec**: [`docs/superpowers/specs/2026-12-11-multiplayer-master-design.md`](../specs/2026-12-11-multiplayer-master-design.md)
> **Scope**: M3 — Server-authoritative inventories & `NetEntityId` dropped items with contested pickup adjudication, concurrent multi-viewer container sessions (chest/furnace/crafting) with `BlockEntityId` generation invalidation, authoritative knapping sessions with disconnect settlement, and cross-file atomic `checkpoint.json` persistence verified by crash-recovery tests.

---

## Stage Breakdown & Verification Gates

### M3-1: M3 Protocol (`voxel-protocol`), Authoritative Inventory & Dropped Item Replication
- **Deliverables**:
  - Bump `PROTOCOL_VERSION = 3` in `crates/voxel-protocol`:
    - `WireItemStack`, `ContainerKind`, `ContainerOp`, `DropPose`.
    - `ControlC2S`: `SelectHotbar`, `DropHeld`, `OpenContainer`, `CloseContainer`, `ContainerAction`, `StartKnapping`, `KnapStrike`, `CancelKnapping`.
    - `ControlS2C`: `InventorySync`, `DropSpawned`, `DropUpdated`, `DropDespawned`, `ContainerOpened`, `ContainerUpdated`, `ContainerClosed`, `KnappingSync`.
    - `DatagramS2C`: `DropsSnapshot { server_tick: Tick, drops: Vec<DropPose> }` (alongside `WorldSnapshot`, using exact protocol-owned size budgeting & pre-encoded fan-out).
  - Authoritative `Inventory` & `HotbarSelection` on `ServerPlayer`:
    - `FinishMining` uses authoritative held tool speed/harvest/durability and spawns authoritative `DroppedItem`s.
    - `PlaceBlock` validates and consumes from authoritative hotbar stack and sends `InventorySync`.
  - Stable `NetEntityId` on server `DroppedItem`s:
    - Per-connection drop visibility, `DropSpawned` / `DropUpdated` / `DropDespawned` + 20 Hz `DropsSnapshot`.
    - Deterministic contested pickup adjudication so two players overlapping the same drop can never duplicate items.
  - Client `RemoteWorld` drop mirror & `InventorySync` application (local `DropSimPlugin` motion & `Inventory::pick_up` disabled when `RemoteWorld` exists).
- **Verification**:
  - Dual-client integration tests: mining spawns drop → contested 2-player pickup yields exactly 1 winner with conserved total count; `PlaceBlock` consumes authoritative stack; `DropHeld` throws an authoritative drop visible to both clients.
  - Zero free helper functions, zero Bevy in `voxel-protocol`/`voxel-net`/`voxel-physics`, zero GPU in `voxel-server`, `cargo test --workspace` & `cargo clippy --workspace --all-targets` green.

### M3-2: Concurrent Authoritative Containers (Chest / Furnace / Crafting) & Generation Invalidation
- **Deliverables**:
  - Server-side `ContainerSessions` tracking open `Chest(BlockEntityId)`, `Furnace(BlockEntityId)`, and `CraftingTable(IVec3)` menus per `ServerPlayer` (plus 2x2 / 3x3 crafting grid & carried cursor stack).
  - Concurrent multi-viewer synchronization: every valid `ContainerAction` atomically mutates server storage and broadcasts `ContainerUpdated` to all active viewers of that `BlockEntityId` (plus furnace burn/cook progress sync).
  - `BlockEntityId` generation invalidation & reach eviction: breaking/replacing a chest or furnace or walking out of reach immediately settles carried/crafting items and sends `ContainerClosed { generation }`.
  - Client `RemoteWorld` menu integration forwarding open/action/close commands and mirroring server container state.
- **Verification**:
  - Dual-client tests: 2 players open the same chest concurrently and attempt to take the last unique item → exactly 1 succeeds, both see updated slots; furnace smelting updates live for viewers; breaking the chest kicks open viewers and spills remaining items.

### M3-3: Authoritative Knapping Sessions & Disconnect Settlement
- **Deliverables**:
  - Extract pure knapping grid/session state so `voxel-server` runs authoritative knapping with zero UI/render dependencies.
  - Handle `StartKnapping`, `KnapStrike`, `CancelKnapping`, and disconnect settlement (returning unconsumed material cleanly on abort/disconnect without loss or duplication).
  - Client `RemoteWorld` knapping input forwarding and `KnappingSync` mirror.
- **Verification**:
  - Integration tests: full knapping completion grants crafted tool via `InventorySync`, invalid strikes rejected, disconnect mid-knap settles items cleanly.

### M3-4: Cross-File Atomic `checkpoint.json` Persistence & Crash-Recovery Verification
- **Deliverables**:
  - Generational `checkpoint.json` in `crates/voxel-world/src/save/`:
    - Coordinated commit writes generation-scoped `level.json`, `entities` (chests/furnaces/drops), and all `players/<id>.json` + flushes chunks, calls `sync_all()`, then atomically renames `checkpoint.json.tmp` → `checkpoint.json` to publish generation `N`, pruning superseded generations afterwards.
    - Recovery loads strictly from the last committed generation in `checkpoint.json`, ignoring any uncommitted `N + 1` staging files.
  - Server persists all online players, chests, furnaces, drops, and level together on autosave, player disconnect, and shutdown.
- **Verification**:
  - Crash-recovery tests for Master Spec §4 M3 gate: "player takes chest's unique item and immediately crashes" tested both **before** `checkpoint.json` publish (reverts cleanly to gen `N`, item in chest, total = 1) and **after** `checkpoint.json` publish (recovers gen `N+1`, item in player bag, total = 1).
  - Full workspace tests, clippy, zero GPU in `voxel-server`, and clean-code audit.
