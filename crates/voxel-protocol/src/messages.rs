//! Versioned control, bulk stream and datagram schemas.

use crate::{
    ChunkDelta, ChunkEpoch, ChunkSnapshot, ContentDigest, InputSeq,
    NetEntityId, PackHash, PlayerAppearanceWire, PlayerId, RemoteActionState,
    SessionId, Tick, YsmPackEntry,
};
use serde::{Deserialize, Serialize};
use typed_builder::TypedBuilder;

/// Compact stack whose item metadata is supplied by the negotiated registry.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct WireItemStack {
    pub item: u16,
    pub count: u8,
    /// Damage accumulated on a durable item.
    pub durability: Option<u16>,
}

impl From<voxel_inventory::ItemStack> for WireItemStack {
    /// Omits the damage component on items without durability.
    fn from(stack: voxel_inventory::ItemStack) -> Self {
        Self {
            item: stack.item.id(),
            count: stack.count,
            durability: stack
                .item
                .max_damage()
                .map(|_| stack.components.damage),
        }
    }
}

impl WireItemStack {
    /// Restores registry-defined stack limits and validates the received components.
    pub fn resolve(
        self,
        item: voxel_inventory::Item,
    ) -> Option<voxel_inventory::ItemStack> {
        let mut stack = voxel_inventory::ItemStack::new(item, self.count);
        stack.components.damage = self.durability.unwrap_or_default();
        (item.id() == self.item && stack.is_valid()).then_some(stack)
    }
}

/// One pickup key across all storage slots. Its count can exceed a single stack.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct PickupLine {
    pub item: u16,
    /// Accumulated damage, present only for durable items.
    pub durability: Option<u16>,
    pub count: u16,
}

pub use voxel_inventory::{ContainerKind, ContainerOp, ContainerSlot};

#[derive(
    Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TypedBuilder,
)]
pub struct FurnaceProgress {
    pub burn_remaining: u32,
    pub burn_total: u32,
    pub cook_progress: u32,
    pub cook_total: u32,
}

#[derive(
    Clone, Copy, Debug, Deserialize, PartialEq, Serialize, TypedBuilder,
)]
pub struct DropPose {
    pub id: NetEntityId,
    pub position: [f32; 3],
    pub velocity: [f32; 3],
}

/// Compact presentation data. Birth slots and temporary leader identities never leave the server.
#[derive(
    Clone, Copy, Debug, Deserialize, PartialEq, Serialize, TypedBuilder,
)]
pub struct AnimalPose {
    pub id: NetEntityId,
    pub position: [f32; 3],
    pub velocity: [i16; 3],
    pub yaw: u16,
    pub action: voxel_core::AnimalAction,
    pub started: Tick,
}

/// This small result space is private to the connection that issued the intent.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum FeedOutcome {
    Fed,
    Gone,
    OutOfReach,
    WrongFood,
    Busy,
    Full,
}

/// Client handshake and graceful session shutdown.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub enum ControlC2S {
    Hello {
        content_digest: ContentDigest,
        player_id: PlayerId,
        display_name: String,
        view_radius: u8,
    },
    Disconnect {
        reason: String,
    },
    /// Missing columns in the order the client expects to see them.
    RequestColumns {
        epoch: ChunkEpoch,
        keys: Vec<[i32; 2]>,
    },
    /// Requests a fresh baseline when independent streams arrive across a revision gap.
    RequestChunkResync {
        epoch: ChunkEpoch,
        pos: [i32; 3],
    },
    StartMining {
        cell: [i32; 3],
        expected_state: u16,
        tool_slot: u8,
    },
    CancelMining,
    FinishMining {
        cell: [i32; 3],
        expected_state: u16,
    },
    PlaceBlock {
        target_cell: [i32; 3],
        face: u8,
        hit_point: [f32; 3],
        look_dir: [f32; 3],
        block_state: u16,
        sneaking: bool,
    },
    SelectHotbar {
        slot: u8,
    },
    DropHeld {
        all: bool,
    },
    OpenContainer {
        cell: [i32; 3],
    },
    CloseContainer,
    ContainerAction {
        op: ContainerOp,
    },
    /// Opens the personal crafting grid without a world target.
    OpenInventory,
    RequestYsmPack {
        pack_hash: PackHash,
    },
    SetAppearance(PlayerAppearanceWire),
    TriggerExtraAnim {
        name: Option<String>,
        locked: bool,
    },
    TriggerSwing,
    /// The authority resolves the ray, player, stack count and species independently.
    FeedAnimal {
        id: NetEntityId,
        request_id: u64,
        slot: u8,
        item: u16,
    },
}

/// Reliable authoritative session events.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub enum ControlS2C {
    YsmCatalog {
        packs: Vec<YsmPackEntry>,
    },
    PlayerAppearanceUpdated {
        player_id: PlayerId,
        appearance: PlayerAppearanceWire,
    },
    PlayerActionUpdated {
        player_id: PlayerId,
        action: RemoteActionState,
    },
    Welcome {
        session_id: SessionId,
        world_name: String,
        seed: i32,
        day_time: u64,
        advance_time: bool,
        spawn: [f32; 3],
        view_radius: u8,
        server_tick: Tick,
        chunk_epoch: ChunkEpoch,
    },
    Reject {
        reason: RejectReason,
    },
    PlayerJoined {
        player_id: PlayerId,
        display_name: String,
        position: [f32; 3],
        yaw: f32,
        pitch: f32,
    },
    PlayerLeft {
        player_id: PlayerId,
    },
    /// Open the next subscription on the same ordered stream that retires it.
    OpenColumn {
        epoch: ChunkEpoch,
        key: [i32; 2],
        subscription: u64,
    },
    /// Retire a batch of complete sky stacks at once.
    UnloadColumns {
        epoch: ChunkEpoch,
        keys: Vec<[i32; 2]>,
    },
    BlockActionAck {
        cell: [i32; 3],
        accepted: bool,
    },
    DayTimeSync {
        ticks: u64,
        advance: bool,
    },
    /// One compact pair of forecasts per cell crossing or five-second weather interval.
    WeatherSync {
        server_tick: Tick,
        grid: Box<voxel_core::WeatherGrid>,
    },
    InventorySync {
        hotbar: u8,
        slots: Vec<(u8, WireItemStack)>,
        carried: Option<WireItemStack>,
    },
    DropSpawned {
        /// Simulation time of this baseline, including when entering an existing subscription.
        server_tick: Tick,
        id: NetEntityId,
        stack: WireItemStack,
        position: [f32; 3],
        velocity: [f32; 3],
    },
    DropUpdated {
        id: NetEntityId,
        stack: WireItemStack,
    },
    DropDespawned {
        id: NetEntityId,
    },
    ContainerOpened {
        kind: ContainerKind,
        cell: [i32; 3],
        generation: u64,
        slots: Vec<(u8, WireItemStack)>,
        furnace: Option<FurnaceProgress>,
    },
    ContainerUpdated {
        generation: u64,
        slots: Vec<(u8, WireItemStack)>,
        furnace: Option<FurnaceProgress>,
    },
    ContainerClosed {
        generation: u64,
    },
    /// Replace one chunk on the ordered control stream. An empty list removes its silhouette.
    Landmark {
        epoch: ChunkEpoch,
        pos: [i32; 3],
        cells: Vec<voxel_chunk::LandmarkCell>,
    },
    /// Private event following the collector's inventory snapshot for this tick.
    PickupReceipt {
        server_tick: Tick,
        entries: Vec<PickupLine>,
    },
    /// Ordered baseline and removal delimit the lifetime of lossy poses.
    AnimalSpawned {
        server_tick: Tick,
        kind: voxel_core::AnimalKind,
        pose: AnimalPose,
        /// Remaining authoritative ticks, independent of whether Eat is still playing.
        feed_cooldown: u16,
    },
    AnimalDespawned {
        id: NetEntityId,
    },
    /// Reliable short action for observers, with no feeding player identity.
    AnimalAte {
        id: NetEntityId,
        started: Tick,
    },
    FeedResult {
        id: NetEntityId,
        request_id: u64,
        result: FeedOutcome,
    },
}

/// Reason a server declined the handshake.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum RejectReason {
    ProtocolMismatch {
        server_version: u32,
        client_version: u32,
    },
    ContentMismatch,
    DuplicatePlayerId,
    ServerFull,
    InvalidName,
    Other(String),
}

/// Independent revisioned terrain transfers.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum StreamS2C {
    /// All layers for an ordinary column, or a bounded part of a very dense one.
    Column(crate::ColumnSnapshot),
    ChunkSnapshot(ChunkSnapshot),
    ChunkDelta(ChunkDelta),
    YsmPackChunk {
        pack_hash: PackHash,
        offset: u32,
        total_len: u32,
        data: Vec<u8>,
    },
}

/// Position and facing of a specific replicated player on a server tick.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, TypedBuilder)]
pub struct PlayerSnapshot {
    pub player_id: PlayerId,
    #[builder(default = InputSeq(0))]
    pub last_acked_seq: InputSeq,
    #[builder(default)]
    pub velocity: [f32; 3],
    #[builder(default)]
    pub on_ground: bool,
    #[builder(default)]
    pub in_water: bool,
    pub position: [f32; 3],
    pub yaw: f32,
    pub pitch: f32,
}

/// Maximum number of recent simulation steps repeated per datagram.
pub const MAX_INPUT_BATCH_FRAMES: usize = 8;
pub const FLAG_JUMP: u8 = 1;
pub const FLAG_SPRINT: u8 = 1 << 1;

/// Quantized local controls for a single simulation step.
#[derive(
    Clone, Copy, Debug, Deserialize, PartialEq, Serialize, TypedBuilder,
)]
pub struct PlayerInputFrame {
    pub seq: InputSeq,
    pub wish: [i8; 2],
    pub flags: u8,
    pub yaw: f32,
    pub pitch: f32,
}

/// Only input frames cross the wire so the server owns every position update.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub enum DatagramC2S {
    InputBatch { frames: Vec<PlayerInputFrame> },
}

/// Loss-tolerant authoritative updates.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub enum DatagramS2C {
    DropsSnapshot {
        server_tick: Tick,
        drops: Vec<DropPose>,
    },
    WorldSnapshot {
        server_tick: Tick,
        players: Vec<PlayerSnapshot>,
    },
    /// Independently droppable, self-contained poses for known lives only.
    AnimalsSnapshot {
        server_tick: Tick,
        animals: Vec<AnimalPose>,
    },
}
