//! Check the shipped geology at the authority, checkpoint and handshake boundaries.
use super::{
    authority::{RecoveryFolder, Simulation},
    *,
};
use bevy::time::TimeUpdateStrategy;
use serde_json::{Value, json};
use std::{collections::BTreeMap, fs, sync::Arc};
use voxel_assets::{Blocks, Items};
use voxel_block::{BlockId, Face};
use voxel_chunk::{CellEdit, Chunk};
use voxel_core::DayTime;
use voxel_inventory::{Item, ItemStack};
use voxel_physics::{Ray, VoxelCollider};
use voxel_server::ServerPlayer;
use voxel_world::{
    ChunkData, ChunkMap, ChunkRevision, DroppedItem, Generator, Level,
    ReadVoxels, Retries, SaveWorld, TERRAIN_REVISION, WorldSave,
};

// TERRAIN_REVISION 14: the normal limonite draw at (1194, 283) has just three
// surviving shale cells. Only VEIN[1], the lowest cell in sorted order, passes the
// 1/14 roll. Its depth is 14 and its offset is zero.
const SEED: i32 = 20261128;
const NUGGET: IVec3 = IVec3::new(19114, 141, 4533);
const PEBBLE: IVec3 = IVec3::new(19120, 141, 4533);
const SHAFT: IVec3 = IVec3::new(19114, 141, 4532);
const SPAWN: IVec3 = IVec3::new(19114, 141, 4531);
const VEIN: [IVec3; 3] = [
    IVec3::new(19116, 126, 4534),
    IVec3::new(19114, 126, 4533),
    IVec3::new(19116, 126, 4535),
];
const ORE: &str = "horizon:ore_limonite[host=shale]";

impl RecoveryFolder {
    /// Change only a private copy of the pack, including real textures for cosmetic controls.
    fn geology_pack() -> std::io::Result<Self> {
        let folder = Self::private("geology-pack");
        let mut dirs = vec![PathBuf::new()];
        while let Some(dir) = dirs.pop() {
            for file in fs::read_dir(content().join(&dir))? {
                let file = file?;
                let name = dir.join(file.file_name());
                let kind = file.file_type()?;
                if kind.is_dir() {
                    fs::create_dir(folder.0.join(&name))?;
                    dirs.push(name);
                } else if kind.is_file() {
                    fs::copy(file.path(), folder.0.join(name))?;
                }
            }
        }
        Ok(folder)
    }

    /// Reassemble one valid variant and restore the source before the next independent change.
    fn variant(
        &self,
        file: &str,
        change: impl FnOnce(&[u8]) -> Vec<u8>,
    ) -> ContentRules {
        let path = self.0.join(file);
        let before = fs::read(&path).expect("source file");
        let after = change(&before);
        assert_ne!(before, after, "unchanged fixture {file}");
        fs::write(&path, after).expect("install one variant");
        let pack = ContentRules::load_dir(&self.0).expect("legal rule variant");
        fs::write(&path, before).expect("restore original bytes");
        // Rule loading alone does not validate the union of the ore windows' host states.
        Generator::from_settings(&pack.worldgen, &pack.blocks.0, None)
            .expect("valid generator");
        pack
    }

    /// Emit one isolated rule or presentation change at a time, keeping only one pack live.
    fn visit_variants(
        &self,
        mut record: impl FnMut(&'static str, ContentRules, bool),
    ) {
        const SETTINGS: &str = "data/horizon/worldgen/settings.json";
        for (id, key, replacement, compatible) in [
            ("salt", "/ores/0/salt", json!(2301), false),
            // Only the normal copper window loses andesite. The mountain window still binds it.
            ("hosts", "/ores/0/windows/0/hosts", json!(["basalt"]), false),
            ("density", "/ores/0/windows/0/density", json!(0.26), false),
            ("cap", "/geology/indicators/cap", json!(11), false),
            ("seed", "/seed", json!(7), true),
            (
                "colors",
                "/biome_colors/plains/grass",
                json!([20, 30, 40]),
                true,
            ),
            (
                "language",
                "/item.horizon.limonite_nugget",
                json!("Brown nugget"),
                true,
            ),
            ("fuel", "/values/horizon:coal/burn_time", json!(1601), false),
        ] {
            let path = match id {
                "language" => "assets/horizon/lang/en_us.json",
                "fuel" => "data/horizon/data_maps/item/furnace_fuels.json",
                _ => SETTINGS,
            };
            let pack = self.variant(path, |bytes| {
                let mut data: Value =
                    serde_json::from_slice(bytes).expect("pack JSON");
                let field = data.pointer_mut(key).expect("existing setting");
                assert_ne!(*field, replacement);
                *field = replacement;
                serde_json::to_vec(&data).expect("variant JSON")
            });
            record(id, pack, compatible);
        }
        let tag = self.variant(
            "data/horizon/tags/block/needs_stone_tool.json",
            |bytes| {
                let mut data: Value =
                    serde_json::from_slice(bytes).expect("pack JSON");
                let values = data
                    .get_mut("values")
                    .and_then(Value::as_array_mut)
                    .expect("tool tag");
                let before = values.len();
                values.retain(|v| v != "horizon:ore_limonite");
                assert_eq!(values.len() + 1, before);
                serde_json::to_vec(&data).expect("variant JSON")
            },
        );
        record("tool", tag, false);
        let reversed = self.variant(SETTINGS, |bytes| {
            let mut data: Value =
                serde_json::from_slice(bytes).expect("pack JSON");
            data.get_mut("ores")
                .and_then(Value::as_array_mut)
                .expect("ore table")
                .reverse();
            serde_json::to_vec(&data).expect("variant JSON")
        });
        record("order", reversed, false);
        let texture =
            self.variant(
                "assets/horizon/textures/item/limonite_nugget.png",
                |_| {
                    fs::read(content().join(
                        "assets/horizon/textures/item/magnetite_nugget.png",
                    ))
                    .expect("alternate nugget pixels")
                },
            );
        record("pixels", texture, true);
    }
}

/// Pin the independent terrain, storage and protocol contracts and their wire fingerprint.
#[test]
fn geology_revision_and_digest() {
    // The compact world height advances the terrain, storage and wire contracts together.
    assert_eq!(
        (TERRAIN_REVISION, Level::VERSION, PROTOCOL_VERSION),
        (14, 8, 21)
    );
    let original = ContentRules::load_dir(&content()).expect("shipped rules");
    let folder = RecoveryFolder::geology_pack().expect("copy private pack");
    let registry = |pack: &ContentRules| {
        ContentDigest::from_registry(
            &pack.blocks.0,
            pack.items.0.iter().map(|item| item.name.to_string()),
        )
    };
    let mapping = registry(&original);
    let fingerprint = |pack: &ContentRules, revision: u32| {
        let mut terrain =
            blake3::Hasher::new_derive_key("Voxel Horizon terrain rules v1");
        terrain.update(&revision.to_le_bytes());
        terrain.update(&pack.gameplay.for_world(&pack.worldgen));
        assert_eq!(registry(pack), mapping, "variant changed the wire IDs");
        mapping.with_rules(*terrain.finalize().as_bytes())
    };
    let expected = digest(&original);
    assert_eq!(
        digest(&ContentRules::load_dir(&folder.0).unwrap()),
        expected
    );
    assert_eq!(fingerprint(&original, 14), expected);
    let mut cases = vec![("revision", fingerprint(&original, 13), false)];
    folder.visit_variants(|id, pack, compatible| {
        let actual = digest(&pack);
        assert_eq!(actual, fingerprint(&pack, 14), "{id}");
        cases.push((id, actual, compatible));
    });

    // Admission must consume the composed hash, including when the wire version still matches.
    let listener = QuicServer::bind(loopback()).unwrap();
    let address = listener.local_addr();
    let mut app = config()
        .into_app(original, ServerTransport::Dedicated(listener))
        .unwrap();
    for (id, hash, compatible) in cases {
        assert_eq!(hash == expected, compatible, "{id}");
        let mut peer =
            Client::hello(QuicClient::connect(address).unwrap(), id, hash);
        let answer = peer.take(
            || app.update(),
            |event| {
                matches!(
                    event,
                    ClientEvent::Control(
                        ControlS2C::Welcome { .. } | ControlS2C::Reject { .. }
                    )
                )
            },
        );
        match answer {
            ClientEvent::Control(ControlS2C::Welcome { .. }) => {
                assert!(compatible, "{id}")
            },
            ClientEvent::Control(ControlS2C::Reject {
                reason: RejectReason::ContentMismatch,
            }) => assert!(!compatible, "{id}"),
            other => panic!("unexpected response for {id}: {other:?}"),
        }
    }
}

impl Simulation {
    /// Start at the real indicator or reopen the same publication with two fresh transports.
    fn geology(folder: &RecoveryFolder) -> Self {
        let rules = ContentRules::load_dir(&content()).expect("shipped pack");
        let blocks = Arc::clone(&rules.blocks.0);
        let fresh = !folder.0.join("checkpoint.json").exists();
        let save = if fresh {
            let level = Level::builder()
                .name("Shale".into())
                .seed(SEED)
                .spawn(Some(SPAWN.to_array()))
                .build();
            WorldSave::create(folder.0.clone(), &level, blocks)
        } else {
            WorldSave::open(folder.0.clone(), blocks)
        }
        .expect("open the limonite site");
        let mut settings = config();
        settings.save = Some(save);
        let sim = Self::connect(rules, settings, SPAWN);
        if fresh {
            // Fail at fixture setup if a later placement change moves any part of the site.
            let registry = &sim.app.world().resource::<Blocks>().0;
            for (cell, expected) in [
                (NUGGET, "horizon:ground_limonite_nugget"),
                (PEBBLE, "horizon:loose_shale"),
                (NUGGET - IVec3::Y, "horizon:veloren_grass"),
                (PEBBLE - IVec3::Y, "horizon:veloren_grass"),
                (SHAFT, "horizon:air"),
                (SHAFT - IVec3::Y, "horizon:veloren_grass"),
            ]
            .into_iter()
            .chain(VEIN.map(|p| (p, ORE)))
            {
                assert_eq!(
                    registry.state_name(sim.block_at(cell)),
                    expected,
                    "natural {cell}"
                );
            }
        }
        sim
    }

    /// Inspect the live authoritative layer without asking the generator for a replacement.
    fn block_at(&self, cell: IVec3) -> BlockId {
        let (pos, local) = ChunkPos::from_world(cell);
        let world = self.app.world();
        let entity = *world
            .resource::<ChunkMap>()
            .0
            .get(&pos)
            .expect("site loaded");
        world
            .get::<ChunkData>(entity)
            .expect("site terrain")
            .0
            .get(local)
    }

    /// Use the negotiated independent item identity, never the model's block number.
    fn item(&self, name: &str) -> Item {
        self.app
            .world()
            .resource::<Items>()
            .0
            .by_name(&name.parse().expect("item name"))
            .expect("registered item")
    }

    /// Supply only the tools or building materials required by a scenario.
    fn supply(&mut self, id: &str, stack: ItemStack) {
        let world = self.app.world_mut();
        let mut player = world
            .query::<&mut ServerPlayer>()
            .iter_mut(world)
            .find(|p| p.id.as_str() == id)
            .expect("online miner");
        assert_eq!(player.inventory.insert(stack), 0);
    }

    /// Account for both complete bags, including wear, separately from the physical drops.
    fn check_loot(&mut self, bags: [&[ItemStack]; 2], ground: &[ItemStack]) {
        let world = self.app.world_mut();
        let mut players = world.query::<&ServerPlayer>();
        assert_eq!(players.iter(world).count(), 2);
        for (id, bag) in ["actor", "observer"].into_iter().zip(bags) {
            let player = players
                .iter(world)
                .find(|p| p.id.as_str() == id)
                .expect("online miner");
            assert_eq!(
                player.inventory,
                bag.iter().copied().enumerate().collect(),
                "{id}"
            );
            assert!(player.carried.is_none(), "{id}");
        }
        let mut actual = world
            .query::<&DroppedItem>()
            .iter(world)
            .map(DroppedItem::stack)
            .collect::<Vec<_>>();
        let mut expected = ground.to_vec();
        actual.sort_by_key(|stack| stack.item.id());
        expected.sort_by_key(|stack| stack.item.id());
        assert_eq!(actual, expected);
    }

    /// Prepare a narrow shaft and headroom above the ore without touching any target cell.
    fn open_shaft(&mut self) {
        self.app
            .world_mut()
            .run_system_once(|mut world: VoxelWorld<'_, '_>| {
                for y in (127..SHAFT.y).rev() {
                    world
                        .set_block(
                            IVec3::new(SHAFT.x, y, SHAFT.z),
                            BlockId::AIR,
                        )
                        .expect("clear shaft");
                }
                for y in 127..=128 {
                    for z in 4532..=4535 {
                        for x in 19114..=19117 {
                            world
                                .set_block(IVec3::new(x, y, z), BlockId::AIR)
                                .expect("clear mine headroom");
                        }
                    }
                }
            })
            .expect("prepare mine access");
        for cell in VEIN {
            assert_eq!(
                self.app
                    .world()
                    .resource::<Blocks>()
                    .0
                    .state_name(self.block_at(cell)),
                ORE
            );
        }
    }

    /// A burst of shaft or water edits can replace a wire delta with a full column repair.
    fn expect_removal(&mut self, cell: IVec3) {
        let (pos, local) = ChunkPos::from_world(cell);
        let world = self.app.world();
        let entity = *world
            .resource::<ChunkMap>()
            .0
            .get(&pos)
            .expect("site loaded");
        let revision =
            world.get::<ChunkRevision>(entity).expect("mined layer").0;
        assert_eq!(self.block_at(cell), BlockId::AIR);
        let edit = (local.index() as u16, CellEdit::Set(BlockId::AIR));
        let removed = |event: &ClientEvent| {
            matches!(event, ClientEvent::Stream(StreamS2C::ChunkDelta(d))
                if d.pos == pos.0.to_array() && d.new_rev == d.base_rev + 1
                && d.edits.contains(&edit))
                || baseline_at(event, pos).is_some_and(|(_, rev, chunk)| {
                    rev >= revision && chunk.get(local) == BlockId::AIR
                })
        };
        self.host.take(|| self.app.update(), removed);
        self.guest.take(|| self.app.update(), removed);
    }

    /// Capture the pre-edit state once, including for stale retries after the cell is empty.
    fn mining_requests(&self, cell: IVec3) -> [ControlC2S; 2] {
        let expected_state = self.block_at(cell).0;
        let cell = cell.to_array();
        [
            ControlC2S::StartMining {
                cell,
                expected_state,
                tool_slot: 0,
            },
            ControlC2S::FinishMining {
                cell,
                expected_state,
            },
        ]
    }
}

impl<C: NetClient> Client<C> {
    /// Check the complete reliable history after the single expected spawn has been consumed.
    fn check_pickup(&self, expected: Option<Item>) {
        let mut receipts = Vec::new();
        for event in &self.inbox {
            assert!(
                !matches!(
                    event,
                    ClientEvent::Control(ControlS2C::DropSpawned { .. })
                ),
                "unexpected extra drop on the wire"
            );
            if let ClientEvent::Control(ControlS2C::PickupReceipt {
                entries,
                ..
            }) = event
            {
                receipts.push(entries.clone());
            }
        }
        let line = expected.map(|item| {
            vec![PickupLine {
                item: item.id(),
                count: 1,
                durability: None,
            }]
        });
        assert_eq!(receipts, line.as_slice());
    }
}

/// Both peers begin on the real cell. Only the first finish may commit, whoever collects it.
#[test]
fn geology_race_awards_once() {
    for guest_first in [false, true] {
        for (cell, name, equipped) in [
            (NUGGET, "horizon:limonite_nugget", guest_first),
            (PEBBLE, "horizon:shale_pebble", !guest_first),
            (VEIN[1], "horizon:raw_limonite", true),
        ] {
            let folder = RecoveryFolder::private("mine-race");
            let mut sim = Simulation::geology(&folder);
            let drop = ItemStack::new(sim.item(name), 1);
            let ore = cell == VEIN[1];
            if ore {
                sim.open_shaft();
            }
            let feet = if ore { cell + IVec3::Y } else { cell };
            let mut stations =
                [feet + IVec3::X * 3, feet + IVec3::new(3, 0, -1)];
            sim.stand_at(stations);
            let mut bags = [Vec::new(), Vec::new()];
            if equipped {
                // Nonzero initial wear also catches an accidental repair on contact.
                let pick = ItemStack::new(sim.item("stone_pickaxe"), 1)
                    .worn(4)
                    .unwrap();
                for (index, id) in ["actor", "observer"].into_iter().enumerate()
                {
                    sim.supply(id, pick);
                    let damage =
                        u16::from(ore && index == usize::from(guest_first));
                    bags[index].push(pick.worn(damage).unwrap());
                }
            }
            // Network round trips cannot accidentally provide mining time for a loose model.
            if !ore {
                sim.app.insert_resource(TimeUpdateStrategy::ManualDuration(
                    Duration::ZERO,
                ));
            }
            let [start, finish] = sim.mining_requests(cell);
            let act = |sim: &mut Simulation, guest, request, ok| {
                if guest {
                    sim.guest.expect_action(&mut sim.app, request, cell, ok);
                } else {
                    sim.host.expect_action(&mut sim.app, request, cell, ok);
                }
            };
            for guest in [guest_first, !guest_first] {
                act(&mut sim, guest, start.clone(), true);
            }
            if ore {
                sim.advance(40);
            }
            act(&mut sim, guest_first, finish.clone(), true);
            act(&mut sim, !guest_first, finish.clone(), false);
            sim.app.insert_resource(TimeUpdateStrategy::ManualDuration(
                DayTime::TICK,
            ));
            sim.expect_removal(cell);
            let visible = |e: &ClientEvent| {
                matches!(e,
                    ClientEvent::Control(ControlS2C::DropSpawned {stack, ..})
                        if *stack == WireItemStack::from(drop)
                )
            };
            sim.host.take(|| sim.app.update(), visible);
            sim.guest.take(|| sim.app.update(), visible);
            sim.check_loot(bags.each_ref().map(Vec::as_slice), &[drop]);

            // The other miner collects it. Both reliable acks must follow the pickup so
            // an extra receipt cannot escape detection even when delivery is delayed.
            let collector = usize::from(!guest_first);
            stations[collector] = feet;
            sim.stand_at(stations);
            sim.advance(45);
            for guest in [false, true] {
                act(&mut sim, guest, finish.clone(), false);
            }
            bags[collector].push(drop);
            sim.check_loot(bags.each_ref().map(Vec::as_slice), &[]);
            sim.host.check_pickup(guest_first.then_some(drop.item));
            sim.guest.check_pickup((!guest_first).then_some(drop.item));
        }
    }
}

/// Pick each visible lump, but pass through the former rotated bounds and the gaps to the soil.
#[test]
fn geology_downward_rays_follow_the_visible_clues() {
    let folder = RecoveryFolder::private("mine-rays");
    let mut sim = Simulation::geology(&folder);
    sim.app
        .world_mut()
        .run_system_once(|world: VoxelWorld<'_, '_>| {
            let view = world.view();
            let collider = VoxelCollider::new(&view);
            // Use model texels for X/Z and the reviewer's local height and reach in cells.
            let pick = |cell: IVec3, x: f32, z: f32| {
                let ray = Ray {
                    origin: cell.as_vec3() + Vec3::new(x / 16., 0.8, z / 16.),
                    dir: Vec3::NEG_Y,
                };
                collider.raycast(ray, 1.).map(|hit| hit.cell)
            };
            assert_eq!(pick(PEBBLE, 5.625, 4.875), Some(PEBBLE - IVec3::Y));
            // The new first lump starts at (4, 4.5), so the original probe now hits
            // its top. Move just outside each edge to verify both empty corners too.
            assert_eq!(pick(NUGGET, 4.375, 5.125), Some(NUGGET));
            // The mirrored old corner is still empty in the final layout.
            assert_eq!(pick(NUGGET, 7.625, 5.125), Some(NUGGET - IVec3::Y));
            assert_eq!(pick(NUGGET, 3.875, 5.125), Some(NUGGET - IVec3::Y));
            assert_eq!(pick(NUGGET, 4.375, 4.375), Some(NUGGET - IVec3::Y));
            for cell in [PEBBLE, NUGGET] {
                for bounds in view.selection(cell).unwrap().bounds {
                    let center = (bounds.min + bounds.max) * 8.;
                    assert_eq!(pick(cell, center.x, center.z), Some(cell));
                }
            }
            // These points lie inside the cluster footprint but between separate pieces.
            for (x, z) in [(6., 8.5), (8., 9.)] {
                assert_eq!(pick(NUGGET, x, z), Some(NUGGET - IVec3::Y));
            }
        })
        .unwrap();
}

/// Rays must miss the empty part of a cell, and stale requests cannot duplicate a detached clue.
#[test]
fn geology_selection_interruptions_and_support_loss() {
    for (cell, name) in [(NUGGET, "limonite_nugget"), (PEBBLE, "shale_pebble")]
    {
        let folder = RecoveryFolder::private("mine-support");
        let mut sim = Simulation::geology(&folder);
        let support = cell - IVec3::Y;
        sim.app
            .world_mut()
            .run_system_once(move |world: VoxelWorld<'_, '_>| {
                let view = world.view();
                let collider = VoxelCollider::new(&view);
                // Z=6 crosses both the new first lump and the offset pebble.
                let ray = |x| Ray {
                    origin: cell.as_vec3() + Vec3::new(x, 0.8, 0.375),
                    dir: Vec3::NEG_Y,
                };
                assert_eq!(
                    collider.raycast(ray(0.4), 0.75).unwrap().cell,
                    cell
                );
                assert!(collider.raycast(ray(0.0625), 0.75).is_none());
                assert_eq!(
                    collider.raycast(ray(0.0625), 1.).unwrap().cell,
                    support
                );
            })
            .unwrap();

        let near = cell + IVec3::X * 3;
        let far = cell + IVec3::X * 9;
        let guest = near - IVec3::Z;
        let [start, finish] = sim.mining_requests(cell);
        sim.stand_at([near, guest]);
        sim.host
            .expect_action(&mut sim.app, start.clone(), cell, true);
        // Both slots are empty. Switching back cannot revive even an instant attempt.
        for slot in [1, 0] {
            sim.host
                .io
                .send_control(ControlC2S::SelectHotbar { slot })
                .unwrap();
        }
        sim.host
            .expect_action(&mut sim.app, finish.clone(), cell, false);
        sim.host
            .expect_action(&mut sim.app, start.clone(), cell, true);
        sim.stand_at([far, guest]);
        sim.host
            .expect_action(&mut sim.app, finish.clone(), cell, false);
        sim.stand_at([near, guest]);
        sim.host
            .expect_action(&mut sim.app, finish.clone(), cell, false);
        sim.stand_at([far, guest]);
        sim.host
            .expect_action(&mut sim.app, start.clone(), cell, false);
        sim.stand_at([near, guest]);
        sim.check_loot([&[], &[]], &[]);

        // Leave the guest's timer armed while the host removes the supporting turf.
        sim.guest.expect_action(&mut sim.app, start, cell, true);
        let [dig, remove] = sim.mining_requests(support);
        sim.host.expect_action(&mut sim.app, dig, support, true);
        sim.advance(25);
        sim.host
            .expect_action(&mut sim.app, remove.clone(), support, true);
        sim.expect_removal(cell);
        sim.guest.expect_action(&mut sim.app, finish, cell, false);
        sim.host.expect_action(&mut sim.app, remove, support, false);
        assert_eq!(sim.block_at(support), BlockId::AIR);
        let turf = ItemStack::new(sim.item("grass"), 1);
        let clue = ItemStack::new(sim.item(name), 1);
        sim.check_loot([&[], &[]], &[turf, clue]);
    }
}

/// A wooden pick can finish destroying a real vein cell, but cannot produce raw ore.
#[test]
fn geology_wooden_pick_breaks_without_harvesting() {
    let folder = RecoveryFolder::private("mine-wood");
    let mut sim = Simulation::geology(&folder);
    sim.open_shaft();
    let cell = VEIN[1];
    let pick = ItemStack::new(sim.item("wooden_pickaxe"), 1);
    sim.supply("actor", pick);
    sim.stand_at([cell + IVec3::new(3, 1, 0), SPAWN]);
    let [start, finish] = sim.mining_requests(cell);
    sim.host.expect_action(&mut sim.app, start, cell, true);
    sim.host
        .expect_action(&mut sim.app, finish.clone(), cell, false);
    // Hardness 3 at wooden speed 2 takes 7.5 seconds without harvesting eligibility.
    sim.advance(225);
    sim.host
        .expect_action(&mut sim.app, finish.clone(), cell, true);
    sim.expect_removal(cell);
    sim.host
        .expect_action(&mut sim.app, finish.clone(), cell, false);
    sim.guest.expect_action(&mut sim.app, finish, cell, false);
    sim.check_loot([&[pick.worn(1).unwrap()], &[]], &[]);
    sim.host.check_pickup(None);
    sim.guest.check_pickup(None);
}

impl Simulation {
    /// Sweep the draw's complete bounding box, including the neighboring columns and lower slice.
    fn verify_small_vein(&self) {
        let world = self.app.world();
        let g = world.resource::<Generator>();
        let blocks = &world.resource::<Blocks>().0;
        let limonite = blocks.block_by_name("ore_limonite").expect("limonite");
        let mut cells = Vec::new();
        // Origin (1194, 283), salt 1310, normal cluster centered 18 below ground, radius 14.
        let center = IVec3::new(19109, 122, 4534);
        assert_eq!(g.surface_at(center.x, center.z).ground, center.y + 18);
        let radius = IVec3::new(14, 10, 14);
        let lo = ChunkPos::from_world(center - radius).0.0;
        let hi = ChunkPos::from_world(center + radius).0.0;
        for x in lo.x..=hi.x {
            for y in lo.y..=hi.y {
                for z in lo.z..=hi.z {
                    let pos = ChunkPos(IVec3::new(x, y, z));
                    g.generate(pos).for_each_matching(
                        |id| blocks.state(id).block == limonite,
                        |p, id| {
                            let at = pos.origin() + p.as_ivec3();
                            if (at - center).abs().cmple(radius).all() {
                                assert_eq!(blocks.state_name(id), ORE);
                                cells.push(at.to_array());
                            }
                        },
                    );
                }
            }
        }
        cells.sort_unstable();
        // VEIN lists the sampled source second, so compare the sorted cell sets.
        let mut expected = VEIN.map(|p| p.to_array());
        expected.sort_unstable();
        assert_eq!(cells, expected);
        // Independently check the origin's only sampled column, well within the whole-vein cap.
        let channel = |k| g.0.animal_sample([1194, 283], (1310_u64 << 32) | k);
        let source = VEIN
            .into_iter()
            .filter(|p| {
                g.0.animal_sample(p.xz().to_array(), channel(14))
                    .is_multiple_of(14)
            })
            .collect::<Vec<_>>();
        assert_eq!(source, [VEIN[1]]);
        assert_eq!(VEIN[1].xz(), NUGGET.xz());
        assert_eq!(NUGGET.y - 1 - VEIN[1].y, 14);
        assert_eq!(
            g.0.animal_sample(NUGGET.xz().to_array(), channel(16)) & 1,
            0
        );
    }

    /// Collect the guest's actual drop before moving to the next cell of this deposit.
    fn harvest_for_save(&mut self, cell: IVec3, item: Item) {
        let ore = VEIN.contains(&cell);
        let feet = if ore { cell + IVec3::Y } else { cell };
        self.stand_at([SPAWN + IVec3::X * 3, feet]);
        let [start, finish] = self.mining_requests(cell);
        self.guest.expect_action(&mut self.app, start, cell, true);
        if ore {
            self.advance(40);
        }
        self.guest.expect_action(&mut self.app, finish, cell, true);
        self.expect_removal(cell);
        let receipt = self.guest.take(
            || self.app.update(),
            |event| {
                matches!(
                    event,
                    ClientEvent::Control(ControlS2C::PickupReceipt { .. })
                )
            },
        );
        assert!(
            matches!(receipt, ClientEvent::Control(ControlS2C::PickupReceipt {entries, ..})
            if entries == [PickupLine {item: item.id(), count: 1, durability: None}])
        );
    }

    /// Spend exactly 23 bricks on a three-by-three shelter with a two-cell door and a roof.
    fn build_over_pebble(&mut self) {
        assert_eq!(self.block_at(PEBBLE), BlockId::AIR);
        let material = self.item("shale_bricks");
        self.supply("actor", ItemStack::new(material, 23));
        let brick = self
            .app
            .world()
            .resource::<Blocks>()
            .0
            .state_by_name("shale_bricks")
            .expect("shale bricks");
        let mut put = |cell: IVec3, feet: IVec3, face: Face| {
            self.stand_at([feet, SPAWN]);
            let target = cell - face.normal();
            let hit = Vec3::splat(0.5) + face.normal().as_vec3() * 0.5;
            let look =
                (target - feet).as_vec3() + hit - Vec3::new(0.5, 1.62, 0.5);
            self.host.expect_action(
                &mut self.app,
                ControlC2S::PlaceBlock {
                    target_cell: target.to_array(),
                    face: face.index() as u8,
                    look_dir: look.to_array(),
                    hit_point: hit.to_array(),
                    block_state: brick.0,
                    sneaking: false,
                },
                cell,
                true,
            );
            assert_eq!(self.block_at(cell), brick);
        };
        // Click the exposed tops from outside the walls, then bridge the gap from the west.
        for dx in -2..=0 {
            for dz in -1..=1 {
                if dz == 0 && dx != 0 {
                    continue;
                }
                let outside = if dz != 0 { IVec3::Z * dz } else { IVec3::X };
                for dy in 0..=2 {
                    let cell = PEBBLE + IVec3::new(dx, dy, dz);
                    put(cell, cell + outside, Face::Up);
                }
            }
        }
        for dx in [-1, -2] {
            put(
                PEBBLE + IVec3::new(dx, 2, 0),
                PEBBLE + IVec3::new(-3, 1, 0),
                Face::West,
            );
        }
        assert_eq!(self.block_at(PEBBLE - 2 * IVec3::X), BlockId::AIR);
        // The original flower remains in the walkable doorway below the new lintel.
        let door = PEBBLE - IVec3::X;
        let blocks = &self.app.world().resource::<Blocks>().0;
        assert_eq!(
            blocks.state_name(self.block_at(door)),
            "horizon:veloren_flora[source_sprite=BlueFlower]"
        );
        assert_eq!(self.block_at(door + IVec3::Y), BlockId::AIR);
    }

    /// Wait for the entire mine, including any pending retry reservations, to leave the index.
    fn wait_for_mine_eviction(&mut self) {
        let (pos, _) = ChunkPos::from_world(NUGGET);
        let key = pos.0.xz();
        let deadline = Instant::now() + Duration::from_secs(15);
        while self.app.world().resource::<ChunkMap>().0.column_len(key) != 0 {
            assert!(Instant::now() < deadline, "mine did not unload");
            self.app.update();
        }
    }

    /// Force both anchors out of range, then read the new subscriptions after server eviction.
    fn revisit_mine(&mut self) -> [ClientEvent; 2] {
        let pos = ChunkPos::from_world(NUGGET).0;
        self.stand_at([SPAWN + IVec3::X * 256; 2]);
        let retired = |e: &ClientEvent| {
            matches!(e, ClientEvent::Control(
            ControlS2C::UnloadColumns { keys, .. }) if keys.contains(&pos.0.xz().to_array()))
        };
        self.host.take(|| self.app.update(), retired);
        self.guest.take(|| self.app.update(), retired);
        // The wire can retire a subscription before the server finishes the eviction.
        self.wait_for_mine_eviction();
        // A delayed QUIC repair from the retired subscription cannot prove a fresh visit.
        let opened = |e: &ClientEvent| {
            matches!(e, ClientEvent::Control(
            ControlS2C::OpenColumn { key, .. }) if *key == pos.0.xz().to_array())
        };
        let returned = |e: &ClientEvent| baseline_at(e, pos).is_some();
        self.host.inbox.retain(|e| !returned(e));
        self.guest.inbox.retain(|e| !opened(e));
        self.stand_at([SPAWN + IVec3::X, SPAWN]);
        let ClientEvent::Control(ControlS2C::OpenColumn {
            subscription, ..
        }) = self.guest.take(|| self.app.update(), opened)
        else {
            unreachable!("new column subscription")
        };
        let current = |e: &ClientEvent| {
            matches!(e, ClientEvent::Stream(StreamS2C::Column(packet))
            if packet.subscription == subscription && returned(e))
        };
        [
            self.host.take(|| self.app.update(), returned),
            self.guest.take(|| self.app.update(), current),
        ]
    }

    /// Rejoin the same live server and require a new QUIC baseline and private bag.
    fn rejoin_mine(&mut self, bag: &[ItemStack]) -> ClientEvent {
        self.guest
            .io
            .send_control(ControlC2S::Disconnect {
                reason: "rejoin".into(),
            })
            .expect("leave before reconnecting");
        self.host.take(|| self.app.update(), |e| matches!(e,
            ClientEvent::Control(ControlS2C::PlayerLeft {player_id}) if player_id.as_str()=="observer"
        ));
        let world = self.app.world();
        let ServerTransport::Integrated(mux) =
            world.resource::<ServerTransport>()
        else {
            unreachable!("integrated test world")
        };
        let hash = voxel_server::session_digest(
            world.resource(),
            world.resource(),
            *world.resource(),
            world.resource(),
        );
        self.guest = Client::hello(
            QuicClient::connect(mux.local_addr().expect("LAN address"))
                .expect("reconnect guest"),
            "observer",
            hash,
        );
        self.guest.check_initial_inventory(&mut self.app, bag);
        self.guest.take(
            || self.app.update(),
            |e| baseline_at(e, ChunkPos::from_world(NUGGET).0).is_some(),
        )
    }
}

impl<C: NetClient> Client<C> {
    /// Compare the first private inventory sync with the saved slots, including tool wear.
    fn check_initial_inventory(&mut self, app: &mut App, bag: &[ItemStack]) {
        let inventory = self.take(
            || app.update(),
            |e| {
                matches!(
                    e,
                    ClientEvent::Control(ControlS2C::InventorySync { .. })
                )
            },
        );
        let expected: Vec<_> = bag
            .iter()
            .enumerate()
            .map(|(slot, &stack)| (slot as u8, WireItemStack::from(stack)))
            .collect();
        assert!(
            matches!(inventory, ClientEvent::Control(ControlS2C::InventorySync {slots, ..}) if slots == expected)
        );
        // A receipt may arrive in a later batch than InventorySync. A rejected finish
        // has no side effects and its ordered reply drains all earlier join messages.
        self.expect_action(
            app,
            ControlC2S::FinishMining {
                cell: NUGGET.to_array(),
                expected_state: BlockId::AIR.0,
            },
            NUGGET,
            false,
        );
        self.check_pickup(None);
    }
}

/// Exact post-harvest state, shared across unload, reconnect and checkpoint verification.
struct MineSnapshot {
    layers: [(ChunkPos, Arc<Chunk>); 3],
    bag: Vec<ItemStack>,
}

impl MineSnapshot {
    /// Retain both edited layers and the unedited neighbor below the deposit.
    fn capture(sim: &Simulation, bag: Vec<ItemStack>) -> Self {
        let world = sim.app.world();
        let layers = [2, 3, 4].map(|y| {
            let pos = ChunkPos(IVec3::new(597, y, 141));
            let entity = *world
                .resource::<ChunkMap>()
                .0
                .get(&pos)
                .expect("site loaded");
            let data = &world.get::<ChunkData>(entity).expect("site data").0;
            if y == 2 {
                assert_eq!(**data, world.resource::<Generator>().generate(pos));
            }
            (pos, Arc::clone(data))
        });
        Self { layers, bag }
    }

    /// Compare every cell and overlay on the authority and on each newly delivered baseline.
    fn verify(&self, sim: &mut Simulation, baselines: &[ClientEvent]) {
        let world = sim.app.world();
        for (pos, expected) in &self.layers {
            let entity = *world
                .resource::<ChunkMap>()
                .0
                .get(pos)
                .expect("restored layer");
            let loaded =
                &world.get::<ChunkData>(entity).expect("restored terrain").0;
            assert_eq!(loaded, expected, "authority {pos:?}");
            if pos.0.y == 2 {
                assert!(world.get::<voxel_world::Edited>(entity).is_none());
            }
            for event in baselines {
                let (_, _, chunk) =
                    baseline_at(event, *pos).expect("replicated layer");
                assert_eq!(&chunk, expected, "peer {pos:?}");
            }
        }
        sim.check_loot([&[], &self.bag], &[]);
    }
}

/// The clue, source vein and new building persist independently through all three boundaries.
#[test]
fn geology_edits_survive_reopen() {
    for (case, cells, name) in [
        ("clue", &[NUGGET][..], "horizon:limonite_nugget"),
        // A partially depleted layer must round-trip the other two non-default hosts.
        ("partial", &VEIN[1..2], "horizon:raw_limonite"),
        ("vein", &VEIN[..], "horizon:raw_limonite"),
        ("house", &[PEBBLE][..], "horizon:shale_pebble"),
    ] {
        let folder = RecoveryFolder::private(&format!("mine-{case}"));
        let mut sim = Simulation::geology(&folder);
        let item = sim.item(name);
        let mut bag = Vec::new();
        let sites = [NUGGET, PEBBLE, SHAFT - IVec3::Y];
        let [clue, pebble, earth] = sites.map(|p| sim.block_at(p));
        let ore = sim.block_at(VEIN[1]);
        if matches!(case, "vein" | "partial") {
            sim.verify_small_vein();
            sim.open_shaft();
            let pick = ItemStack::new(sim.item("stone_pickaxe"), 1);
            sim.supply("observer", pick);
            bag.push(pick.worn(cells.len() as u16).unwrap());
        }
        for &cell in cells {
            sim.harvest_for_save(cell, item);
        }
        bag.push(ItemStack::new(item, cells.len() as u8));
        let expected = match case {
            "clue" => [BlockId::AIR, pebble, earth],
            "vein" | "partial" => [clue, pebble, BlockId::AIR],
            "house" => {
                sim.build_over_pebble();
                let blocks = &sim.app.world().resource::<Blocks>().0;
                [clue, blocks.state_by_name("shale_bricks").unwrap(), earth]
            },
            _ => unreachable!("known claim"),
        };
        assert_eq!(sites.map(|p| sim.block_at(p)), expected, "{case}");
        for p in VEIN {
            let expected = if cells.contains(&p) {
                BlockId::AIR
            } else {
                ore
            };
            assert_eq!(sim.block_at(p), expected, "{case} {p}");
        }

        let snapshot = MineSnapshot::capture(&sim, bag);
        snapshot.verify(&mut sim, &[]);
        let returned = sim.revisit_mine();
        snapshot.verify(&mut sim, &returned);
        let joined = sim.rejoin_mine(&snapshot.bag);
        snapshot.verify(&mut sim, &[joined]);
        // Use the same coordinated publication boundary as the recovery scenarios.
        sim.save_mine(true);
        let saved = sim
            .app
            .world()
            .resource::<WorldSave>()
            .read_player_checkpoint::<Value>(
                &PlayerId::new("observer").unwrap(),
            )
            .unwrap()
            .unwrap();
        let slot = saved["inventory"].as_array().unwrap().last().unwrap();
        assert_eq!(slot["item"], name);
        assert_eq!(slot["count"], cells.len());
        // Reopen only after readers from this session have let go of the writer.
        folder.stop_mine(sim);
        let mut reopened = Simulation::geology(&folder);
        reopened
            .host
            .check_initial_inventory(&mut reopened.app, &[]);
        reopened
            .guest
            .check_initial_inventory(&mut reopened.app, &snapshot.bag);
        snapshot.verify(&mut reopened, &[]);
    }
}

/// Compressed fixture slots, kept opaque so repairs preserve unrelated edits byte for byte.
struct MineRegion(BTreeMap<u16, Vec<u8>>);

impl From<&[u8]> for MineRegion {
    /// Read the version-one table without assuming that the two test edits are the only slots.
    fn from(bytes: &[u8]) -> Self {
        let (header, rest) =
            bytes.split_first_chunk::<8>().expect("region header");
        let (version, count) =
            header.split_last_chunk::<2>().expect("slot count");
        assert_eq!(version, b"VHRG\x01\x00");
        let entries = rest.as_chunks::<10>().0;
        let count = usize::from(u16::from_le_bytes(*count));
        let slots =
            entries
                .get(..count)
                .expect("region table")
                .iter()
                .map(|entry| {
                    let (slot, range) =
                        entry.split_first_chunk::<2>().expect("slot");
                    let (start, len) =
                        range.split_first_chunk::<4>().expect("offset");
                    let start = u32::from_le_bytes(*start) as usize;
                    let len =
                        u32::from_le_bytes(len.try_into().expect("length"))
                            as usize;
                    let data =
                        bytes.get(start..start + len).expect("slot payload");
                    (u16::from_le_bytes(*slot), data.to_vec())
                });
        Self(slots.collect())
    }
}

impl MineRegion {
    const FILE: &str = "74.0.17.region";
    // Chunk (597, 3, 141) is local slot (5, 3, 5) in this region.
    const ORE_SLOT: u16 = 237;

    /// Repack offsets for either a detached replacement or damage to a shared inode.
    fn bytes(&self) -> Vec<u8> {
        let mut bytes = b"VHRG\x01\x00".to_vec();
        bytes.extend((self.0.len() as u16).to_le_bytes());
        let mut offset = 8 + 10 * self.0.len() as u32;
        for (slot, blob) in &self.0 {
            bytes.extend(slot.to_le_bytes());
            bytes.extend(offset.to_le_bytes());
            bytes.extend((blob.len() as u32).to_le_bytes());
            offset += blob.len() as u32;
        }
        for blob in self.0.values() {
            bytes.extend(blob);
        }
        bytes
    }

    /// Replace only the requested link, preserving all other hard links.
    fn install(&self, path: &Path) {
        let replacement = path.with_extension("repair");
        fs::write(&replacement, self.bytes()).expect("write detached fixture");
        fs::rename(replacement, path).expect("replace the region link");
    }
}

impl RecoveryFolder {
    /// Wait for any cancelled read jobs to release the old writer before a cold reopen.
    fn stop_mine(&self, sim: Simulation) {
        drop(sim);
        // A reader owns the region store until its task exits, even after the app drops.
        // Check the actual lock instead of guessing how long a busy task pool will take.
        let lock = fs::File::options()
            .write(true)
            .open(self.0.join("checkpoints/writer.lock"))
            .expect("mine writer lock");
        let deadline = Instant::now() + Duration::from_secs(15);
        while let Err(error) = lock.try_lock() {
            assert!(
                matches!(error, fs::TryLockError::WouldBlock)
                    && Instant::now() < deadline,
                "previous mine writer did not release its lock: {error}"
            );
            std::thread::yield_now();
        }
    }

    /// Publish two separate edited layers in the same real region.
    fn mined(name: &str, settle_ticks: usize) -> Self {
        let folder = Self::private(name);
        let mut sim = Simulation::geology(&folder);
        sim.app
            .world_mut()
            .run_system_once(|mut terrain: VoxelWorld<'_, '_>| {
                for cell in [VEIN[1], NUGGET] {
                    terrain.set_block(cell, BlockId::AIR).expect("mine cell");
                }
            })
            .expect("edit mine");
        // Inherited-file cases need the local water edits in g1 so no later write
        // accidentally replaces the hard link and forces a full region decode.
        sim.advance(settle_ticks);
        sim.save_mine(true);
        // The caller may alter the published file as soon as this function returns.
        folder.stop_mine(sim);
        folder
    }

    /// Restore the lost part of the region without rolling back newer writes.
    fn repair_mine(&self, original: &[u8]) {
        // Repair only lost or damaged slots. Water can edit other layers in this same
        // region while the mine is unavailable, so copying g1 wholesale would lose data.
        let working = self.0.join("checkpoints/working").join(MineRegion::FILE);
        let mut repaired = MineRegion::from(original);
        if working.try_exists().expect("working path") {
            let mut latest = MineRegion::from(
                fs::read(&working).expect("latest edits").as_slice(),
            );
            latest.0.remove(&MineRegion::ORE_SLOT);
            repaired.0.extend(latest.0);
        }
        repaired.install(&working);
    }

    /// Reproduce a valid table with a damaged zlib checksum shared by g1 and the writer.
    fn check_inherited_region(&self, wait: bool) {
        let manifest = self.0.join("checkpoint.json");
        let published = fs::read(&manifest).expect("g1 manifest");
        let region =
            self.0.join("checkpoints/g1/regions").join(MineRegion::FILE);
        let working = self.0.join("checkpoints/working").join(MineRegion::FILE);
        let original = fs::read(&region).expect("healthy g1 region");
        // Only faults after a successful cold check can now reach streaming retries.
        let mut sim = Simulation::damaged_mine(
            self,
            MineDamage::SharedOreChecksum,
            VEIN[1],
            &[],
        );
        let broken = fs::read(&region).expect("damaged g1 region");
        assert_ne!(broken, original);
        for evicted in [false, true] {
            if evicted {
                sim.evict_damaged_mine();
            }
            sim.expect_rejected_save(wait, &manifest, &published);
            // A same-region write would make the existing full-file check hide this bug.
            assert_eq!(fs::read(&region).expect("unchanged g1"), broken);
            assert_eq!(fs::read(&working).expect("unchanged region"), broken);
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                let g1 = fs::metadata(&region).expect("g1");
                let live = fs::metadata(&working).expect("working");
                assert_eq!((live.dev(), live.ino()), (g1.dev(), g1.ino()));
            }
        }

        // Save the spawn positions without a streaming tick between repair and submission.
        println!("repairing inherited slot");
        fs::write(&working, &original).expect("restore checksum");
        sim.stand_at([SPAWN; 2]);
        sim.join_mine_save(wait);
        let timing = sim
            .app
            .world()
            .resource::<WorldSave>()
            .last_checkpoint()
            .expect("repaired checkpoint never published");
        assert_eq!(timing.background, !wait);
        let current: Value =
            serde_json::from_slice(&fs::read(manifest).expect("g2 manifest"))
                .expect("checkpoint JSON");
        assert_eq!(current.get("generation").and_then(Value::as_u64), Some(2));
        assert_eq!(
            fs::read(
                self.0.join("checkpoints/g2/regions").join(MineRegion::FILE)
            )
            .expect("g2 region"),
            original
        );
        self.stop_mine(sim);
        let reopened = Simulation::geology(self);
        for cell in [VEIN[1], NUGGET] {
            assert_eq!(reopened.block_at(cell), BlockId::AIR, "{cell}");
        }
    }
}

/// Region faults in a stopped generation, detached working copy or shared live file.
#[derive(Clone, Copy, Debug)]
enum MineDamage {
    MissingRegion,
    MissingOreSlot,
    BadOreChecksum,
    SharedOreChecksum,
}

impl MineDamage {
    /// Damage one file while preserving all healthy slots in the partial cases.
    fn inject(self, path: &Path) {
        if matches!(self, Self::MissingRegion) {
            fs::remove_file(path).expect("unlink the working region");
            return;
        }
        let mut region =
            MineRegion::from(fs::read(path).expect("source region").as_slice());
        let ore = region.0.get_mut(&MineRegion::ORE_SLOT).expect("ore edit");
        if matches!(self, Self::BadOreChecksum | Self::SharedOreChecksum) {
            *ore.last_mut().expect("zlib checksum") ^= 1;
        } else {
            region.0.remove(&MineRegion::ORE_SLOT);
        }
        if matches!(self, Self::SharedOreChecksum) {
            // Keep g1 and working on the same inode, even if verification already finished.
            fs::write(path, region.bytes()).expect("damage shared region");
        } else {
            region.install(path);
        }
    }

    /// Exercise the real writer during backoff, after eviction and once the region is repaired.
    fn check_checkpoint(self, wait: bool) {
        // Keep the original detached-file cases on their immediate checkpoint.
        let folder = RecoveryFolder::mined(&format!("mine-{self:?}-{wait}"), 0);
        let manifest = folder.0.join("checkpoint.json");
        let published = fs::read(&manifest).expect("published manifest");
        let region = folder
            .0
            .join("checkpoints/g1/regions")
            .join(MineRegion::FILE);
        let original = fs::read(&region).expect("original region");
        let mut sim = Simulation::damaged_mine(&folder, self, VEIN[1], &[]);
        let pos = ChunkPos::from_world(VEIN[1]).0;
        let marker = NUGGET + IVec3::Y * Chunk::SIZE;
        let brick = sim
            .app
            .world()
            .resource::<Blocks>()
            .0
            .state_by_name("shale_bricks")
            .expect("brick");
        for evicted in [false, true] {
            if evicted {
                // Only the detached-file cases write a newer layer before eviction.
                sim.app
                    .world_mut()
                    .run_system_once(move |mut terrain: VoxelWorld<'_, '_>| {
                        assert_eq!(
                            terrain.set_block(marker, brick),
                            Ok(BlockId::AIR)
                        );
                    })
                    .expect("place marker");
                sim.evict_damaged_mine();
            }
            // Check the same publication boundary for detached and inherited faults.
            sim.expect_rejected_save(wait, &manifest, &published);
            assert_eq!(fs::read(&region).expect("original region"), original);
        }

        folder.repair_mine(&original);
        sim.stand_at([SPAWN; 2]);
        sim.host
            .take(|| sim.app.update(), |e| baseline_at(e, pos).is_some());
        assert_eq!(sim.block_at(VEIN[1]), BlockId::AIR);
        assert_eq!(sim.block_at(NUGGET), BlockId::AIR);
        assert_eq!(sim.block_at(marker), brick);
        // Keep exercising ordinary background collection when the mine is back in view.
        sim.save_mine(wait);
        let deadline = Instant::now() + Duration::from_secs(15);
        let timing = loop {
            if let Some(timing) =
                sim.app.world().resource::<WorldSave>().last_checkpoint()
            {
                break timing;
            }
            assert!(
                !wait && Instant::now() < deadline,
                "repaired checkpoint never published"
            );
            sim.app.update();
        };
        assert_eq!(timing.background, !wait);
        assert_ne!(fs::read(manifest).expect("new manifest"), published);
        // A new writer must not overlap any in-flight survey from the repaired mine.
        folder.stop_mine(sim);
        let reopened = Simulation::geology(&folder);
        assert_eq!(reopened.block_at(marker), brick);
        for cell in [VEIN[1], NUGGET] {
            assert_eq!(reopened.block_at(cell), BlockId::AIR, "{cell}");
        }
    }
}

impl Simulation {
    /// Evict pending retries without forcing a copy-on-write replacement of the region.
    fn evict_damaged_mine(&mut self) {
        self.stand_at([SPAWN + IVec3::X * 256; 2]);
        self.wait_for_mine_eviction();
        // Both the unload writer and out-of-view surveys can still hold the region
        // store after eviction. Drain them before repairing bytes or reopening the world.
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            let world = self.app.world();
            if world.resource::<voxel_world::EditedChunks>().0.is_empty()
                && world.resource::<voxel_world::LandmarkJobs>().is_idle()
            {
                break;
            }
            assert!(Instant::now() < deadline, "mine work did not finish");
            self.app.update();
        }
    }

    /// Run both the chunk observer and the server's deferred player and entity capture.
    fn save_mine(&mut self, wait: bool) {
        self.app.world_mut().trigger(SaveWorld { wait });
        self.app.world_mut().flush();
    }

    /// Finish the requested publication without allowing streaming to retry the slot.
    fn join_mine_save(&mut self, wait: bool) {
        self.save_mine(wait);
        if !wait {
            // Inspect the worker before flushing this barrier's own deferred checkpoint.
            // Advancing the simulation here could start new reads and mask the recovery.
            self.app.world_mut().trigger(SaveWorld { wait: true });
        }
    }

    /// Verify rejection both before and after the join barrier's deferred publication.
    #[track_caller]
    fn expect_rejected_save(
        &mut self,
        wait: bool,
        manifest: &Path,
        published: &[u8],
    ) {
        self.join_mine_save(wait);
        let current = fs::read(manifest).expect("active manifest");
        assert!(
            current == published,
            "wait={wait} published {}",
            String::from_utf8_lossy(&current)
        );
        self.app.world_mut().flush();
        assert_eq!(fs::read(manifest).expect("active manifest"), published);
        assert!(
            self.app
                .world()
                .resource::<WorldSave>()
                .last_checkpoint()
                .is_none()
        );
    }

    /// Reopen a writable server and hold the edited layer in retry before any save attempt.
    fn damaged_mine(
        folder: &RecoveryFolder,
        damage: MineDamage,
        cell: IVec3,
        bag: &[ItemStack],
    ) -> Self {
        let rules = ContentRules::load_dir(&content()).expect("shipped pack");
        let mut settings = config();
        settings.save = Some(
            WorldSave::open(folder.0.clone(), Arc::clone(&rules.blocks.0))
                .expect("open published mine"),
        );
        let mut sim = Self::start(rules, settings);
        // Inject only after the writer has linked the verified checkpoint.
        damage.inject(
            &folder.0.join("checkpoints/working").join(MineRegion::FILE),
        );
        sim.host.check_initial_inventory(&mut sim.app, &[]);
        sim.guest.check_initial_inventory(&mut sim.app, bag);
        let pos = ChunkPos::from_world(cell).0;
        let marker = ChunkPos::from_world(NUGGET + IVec3::Y * Chunk::SIZE).0;
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            sim.app.update();
            let world = sim.app.world();
            let map = &world.resource::<ChunkMap>().0;
            if let Some(&entity) = map.get(&pos) {
                assert!(world.get::<ChunkData>(entity).is_none());
                assert!(!map.ready(pos.0.xz()));
                // The healthy layer above the site must remain independently editable.
                if world.get::<Retries>(entity).is_some_and(|r| r.0 >= 2)
                    && map
                        .get(&marker)
                        .is_some_and(|&e| world.get::<ChunkData>(e).is_some())
                {
                    break;
                }
            }
            assert!(Instant::now() < deadline, "no retry for {pos:?}");
        }
        sim
    }
}

/// Raw callers may publish without streaming a single chunk. The saved index still applies.
#[test]
fn geology_checkpoint_verifies_edits_before_any_streaming_request() {
    // No streaming takes place between opening this immediate checkpoint and publication.
    let folder = RecoveryFolder::mined("mine-before-stream", 0);
    let manifest = folder.0.join("checkpoint.json");
    let original = fs::read(&manifest).unwrap();
    let generation = folder.0.join("checkpoints/g1");
    let region = generation.join("regions").join(MineRegion::FILE);
    let bytes = fs::read(&region).unwrap();
    let entities = fs::read(generation.join("entities.json")).unwrap();
    let rules = ContentRules::load_dir(&content()).unwrap();
    let mut save =
        WorldSave::open(folder.0.clone(), Arc::clone(&rules.blocks.0)).unwrap();
    let level = save.level().clone();
    save.enable_checkpoints().unwrap();
    let working = folder.0.join("checkpoints/working").join(MineRegion::FILE);
    for damage in [
        MineDamage::BadOreChecksum,
        MineDamage::MissingOreSlot,
        MineDamage::MissingRegion,
    ] {
        damage.inject(&working);
        let result = save.commit_checkpoint(&level, &entities, &default());
        assert!(
            matches!(result, Err(voxel_world::SaveError::Corrupt(_))),
            "{damage:?}: {result:?}"
        );
        assert_eq!(fs::read(&manifest).unwrap(), original);
        assert_eq!(fs::read(&region).unwrap(), bytes);
        if working.exists() {
            fs::remove_file(&working).unwrap();
        }
        fs::hard_link(&region, &working).unwrap();
    }
    // A symlink into the old generation would become unreadable when g1 is pruned.
    #[cfg(unix)]
    {
        fs::remove_file(&working).unwrap();
        std::os::unix::fs::symlink(&region, &working).unwrap();
        assert!(matches!(
            save.commit_checkpoint(&level, &entities, &default()),
            Err(voxel_world::SaveError::Corrupt(_))
        ));
        assert_eq!(fs::read(&manifest).unwrap(), original);
        fs::remove_file(&working).unwrap();
        fs::hard_link(&region, &working).unwrap();
    }
    // Once restored, the same writer can publish the original bytes unchanged.
    assert_eq!(
        save.commit_checkpoint(&level, &entities, &default())
            .unwrap(),
        2
    );
    assert_eq!(
        fs::read(
            folder
                .0
                .join("checkpoints/g2/regions")
                .join(MineRegion::FILE)
        )
        .unwrap(),
        bytes
    );
}

/// A missing region cannot turn a synchronous save into a rollback of both edits.
#[test]
fn geology_checkpoint_missing_region_sync() {
    MineDamage::MissingRegion.check_checkpoint(true);
}

/// A background save must retain the sole published region link.
#[test]
fn geology_checkpoint_missing_region_background() {
    MineDamage::MissingRegion.check_checkpoint(false);
}

/// A structurally valid table cannot silently forget the ore edit on a blocking save.
#[test]
fn geology_checkpoint_missing_slot_sync() {
    MineDamage::MissingOreSlot.check_checkpoint(true);
}

/// The worker must check for a lost slot even when another edit in the file is healthy.
#[test]
fn geology_checkpoint_missing_slot_background() {
    MineDamage::MissingOreSlot.check_checkpoint(false);
}

/// An indexed but undecodable payload cannot replace a good generation on shutdown.
#[test]
fn geology_checkpoint_bad_checksum_sync() {
    MineDamage::BadOreChecksum.check_checkpoint(true);
}

/// A background checkpoint cannot inherit a broken payload until recovery either.
#[test]
fn geology_checkpoint_bad_checksum_background() {
    MineDamage::BadOreChecksum.check_checkpoint(false);
}

/// Isolate the process-wide subscriber so other parallel saves cannot supply an error
/// or a success message on the shared I/O pool.
fn check_inherited_checkpoint(wait: bool) {
    const CHILD: &str = "VOXEL_INHERITED_CHECKPOINT_TEST";
    if std::env::var_os(CHILD).is_some() {
        bevy::log::tracing_subscriber::fmt()
            .without_time()
            .with_ansi(false)
            .with_target(false)
            .with_env_filter(
                "voxel_server::save=info,voxel_world::save::checkpoint=info",
            )
            .init();
        RecoveryFolder::mined("mine-inherited", 100)
            .check_inherited_region(wait);
        return;
    }
    let thread = std::thread::current();
    let name = thread.name().expect("libtest case");
    let output = std::process::Command::new(
        std::env::current_exe().expect("test binary"),
    )
    .args(["--exact", name, "--nocapture"])
    .env(CHILD, "1")
    .output()
    .expect("run isolated checkpoint test");
    let log = String::from_utf8_lossy(&output.stdout);
    print!("{log}");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let (failed, repaired) = log
        .split_once("repairing inherited slot")
        .expect("repair boundary");
    let (error, success) = if wait {
        (
            "ERROR cannot commit world checkpoint",
            "committed world checkpoint 2",
        )
    } else {
        (
            "ERROR cannot publish background checkpoint",
            "published background checkpoint 2",
        )
    };
    // Both attempts must fail at publication, even after eviction drops Retries.
    assert_eq!(failed.matches(error).count(), 2, "{failed}");
    assert!(!failed.contains("committed world checkpoint 2"));
    assert!(!failed.contains("published background checkpoint 2"));
    assert!(repaired.contains(success), "{repaired}");
}

/// A synchronous checkpoint cannot trust an inherited slot that failed restoration.
#[test]
fn geology_checkpoint_inherited_checksum_sync() {
    check_inherited_checkpoint(true);
}

/// The background publisher must recheck the same inherited slot after eviction.
#[test]
fn geology_checkpoint_inherited_checksum_background() {
    check_inherited_checkpoint(false);
}

/// A lost working link must never let a returning miner collect the same natural nugget twice.
#[test]
fn geology_checkpoint_cannot_award_the_same_nugget_twice() {
    let folder = RecoveryFolder::private("mine-duplicate");
    let mut sim = Simulation::geology(&folder);
    let item = sim.item("limonite_nugget");
    let bag = [ItemStack::new(item, 1)];
    let requests = sim.mining_requests(NUGGET);
    sim.harvest_for_save(NUGGET, item);
    sim.check_loot([&[], &bag], &[]);
    sim.save_mine(true);
    // Wait for shutdown on both sides of the failed save, without issuing an exit save.
    folder.stop_mine(sim);

    let mut sim = Simulation::damaged_mine(
        &folder,
        // Unlink the working copy only after the new writer has opened it.
        MineDamage::MissingRegion,
        NUGGET,
        &bag,
    );
    sim.save_mine(true);
    folder.stop_mine(sim);

    folder.replay_nugget(requests, bag);
}

/// Losing only the published link after shutdown must not expose a second natural nugget.
#[test]
fn geology_checkpoint_cold_open_cannot_refill_a_harvested_nugget() {
    let folder = RecoveryFolder::private("mine-cold-missing");
    let mut sim = Simulation::geology(&folder);
    let blocks = sim.app.world().resource::<Blocks>().clone();
    let item = sim.item("limonite_nugget");
    let bag = [ItemStack::new(item, 1)];
    let requests = sim.mining_requests(NUGGET);
    sim.harvest_for_save(NUGGET, item);
    sim.check_loot([&[], &bag], &[]);
    sim.save_mine(true);
    folder.stop_mine(sim);

    // Leave the working copy, manifest and both inventories in place.
    let region = folder
        .0
        .join("checkpoints/g1/regions")
        .join(MineRegion::FILE);
    let original = fs::read(&region).unwrap();
    fs::remove_file(&region).unwrap();
    folder.expect_cold_refusal(&blocks, 1, MineRegion::FILE, "missing");

    // Only an explicit restoration of the exact published bytes may allow replay.
    fs::write(region, original).unwrap();
    folder.replay_nugget(requests, bag);
}

/// A one-bit change from g3 to g2 must not restore the empty bag from before the harvest.
#[test]
fn geology_checkpoint_player_path_cannot_roll_back_a_harvest() {
    let folder = RecoveryFolder::private("mine-player-rollback");
    let mut sim = Simulation::geology(&folder);
    let blocks = sim.app.world().resource::<Blocks>().clone();
    sim.save_mine(true);
    sim.save_mine(true);
    let item = sim.item("limonite_nugget");
    sim.harvest_for_save(NUGGET, item);
    // A background publication leaves g2 available to readers of the preceding manifest.
    sim.join_mine_save(false);
    let save = sim.app.world().resource::<WorldSave>();
    assert_eq!(save.checkpoint_generation(), Some(3));
    assert!(save.last_checkpoint().unwrap().background);
    folder.stop_mine(sim);

    let old = "checkpoints/g2/players/observer.json";
    let current = "checkpoints/g3/players/observer.json";
    let paths = [old, current].map(|path| folder.0.join(path));
    let original = paths.each_ref().map(|path| fs::read(path).unwrap());
    let before: Value = serde_json::from_slice(&original[0]).unwrap();
    assert_eq!(before["inventory"], json!([]));
    // Confirm the intact checkpoint actually restores the nugget and the mined cell together.
    let mut control = Simulation::geology(&folder);
    control
        .guest
        .check_initial_inventory(&mut control.app, &[ItemStack::new(item, 1)]);
    assert_eq!(control.block_at(NUGGET), BlockId::AIR);
    folder.stop_mine(control);

    let manifest = folder.0.join("checkpoint.json");
    let published = fs::read_to_string(&manifest).unwrap();
    assert_eq!(published.matches(current).count(), 1);
    fs::write(&manifest, published.replace(current, old)).unwrap();
    folder.expect_cold_refusal(&blocks, 3, current, old);
    assert_eq!(paths.map(|path| fs::read(path).unwrap()), original);
}

/// Removing the guest's mapping must not turn a saved miner into a new player.
#[test]
fn geology_checkpoint_player_mapping_cannot_omit_a_harvest() {
    let folder = RecoveryFolder::private("mine-player-omission");
    let mut sim = Simulation::geology(&folder);
    let blocks = sim.app.world().resource::<Blocks>().clone();
    let item = sim.item("limonite_nugget");
    sim.harvest_for_save(NUGGET, item);
    sim.check_loot([&[], &[ItemStack::new(item, 1)]], &[]);
    sim.save_mine(true);
    folder.stop_mine(sim);

    let manifest = folder.0.join("checkpoint.json");
    let mut published: Value =
        serde_json::from_slice(&fs::read(&manifest).unwrap()).unwrap();
    let current = "checkpoints/g1/players/observer.json";
    let players = published["players"].as_object_mut().unwrap();
    assert_eq!(players.remove("observer"), Some(json!(current)));
    let paths = ["checkpoints/g1/players/actor.json", current]
        .map(|path| folder.0.join(path));
    let original = paths.each_ref().map(|path| fs::read(path).unwrap());
    fs::write(&manifest, serde_json::to_vec_pretty(&published).unwrap())
        .unwrap();
    folder.expect_cold_refusal(&blocks, 1, current, "unmapped");
    assert_eq!(paths.map(|path| fs::read(path).unwrap()), original);
}

/// A short file must identify the published generation even when the table itself is truncated.
#[test]
fn geology_checkpoint_cold_open_rejects_truncation() {
    let folder = RecoveryFolder::mined("mine-cold-short", 0);
    let blocks = ContentRules::load_dir(&content()).unwrap().blocks;
    let region = folder
        .0
        .join("checkpoints/g1/regions")
        .join(MineRegion::FILE);
    let bytes = fs::read(&region).unwrap();
    for length in [bytes.len() - 1, 7, 0] {
        fs::write(&region, &bytes[..length]).unwrap();
        folder.expect_cold_refusal(&blocks, 1, MineRegion::FILE, "length");
    }
}

/// A valid shorter table cannot silently erase a mined slot while the surface edit survives.
#[test]
fn geology_checkpoint_cold_open_rejects_repacked_region() {
    let folder = RecoveryFolder::mined("mine-cold-repacked", 0);
    let blocks = ContentRules::load_dir(&content()).unwrap().blocks;
    let region = folder
        .0
        .join("checkpoints/g1/regions")
        .join(MineRegion::FILE);
    MineDamage::MissingOreSlot.inject(&region);
    folder.expect_cold_refusal(&blocks, 1, MineRegion::FILE, "length");
}

/// Both the compressed payload and a same-length change to an otherwise valid table matter.
#[test]
fn geology_checkpoint_cold_open_rejects_changed_bytes() {
    let folder = RecoveryFolder::mined("mine-cold-content", 0);
    let blocks = ContentRules::load_dir(&content()).unwrap().blocks;
    let region = folder
        .0
        .join("checkpoints/g1/regions")
        .join(MineRegion::FILE);
    let bytes = fs::read(&region).unwrap();
    MineDamage::BadOreChecksum.inject(&region);
    folder.expect_cold_refusal(&blocks, 1, MineRegion::FILE, "checksum");

    // Reassign an intact payload to an unused, in-bounds slot. Zlib alone cannot detect it.
    let mut reassigned = MineRegion::from(bytes.as_slice());
    let free = (0..512).find(|n| !reassigned.0.contains_key(n)).unwrap();
    let ore = reassigned.0.remove(&MineRegion::ORE_SLOT).unwrap();
    reassigned.0.insert(free, ore);
    reassigned.install(&region);
    assert_eq!(fs::read(&region).unwrap().len(), bytes.len());
    folder.expect_cold_refusal(&blocks, 1, MineRegion::FILE, "checksum");
}

/// A generation must describe all its own files, including links inherited across restarts.
#[test]
fn geology_checkpoint_cold_open_verifies_every_generation() {
    let folder = RecoveryFolder::mined("mine-cold-inherit", 100);
    let blocks = ContentRules::load_dir(&content()).unwrap().blocks;
    let manifest = folder.0.join("checkpoint.json");
    for generation in 1..=3 {
        let mut save =
            WorldSave::open(folder.0.clone(), Arc::clone(&blocks.0)).unwrap();
        assert_eq!(save.checkpoint_generation(), Some(generation));
        let prefix = format!("checkpoints/g{generation}/regions");
        let mut expected = serde_json::Map::new();
        for entry in fs::read_dir(folder.0.join(&prefix)).unwrap() {
            let file = entry.unwrap();
            let bytes = fs::read(file.path()).unwrap();
            let path =
                format!("{prefix}/{}", file.file_name().to_str().unwrap());
            expected.insert(path, json!({
                "length": bytes.len(), "blake3": blake3::hash(&bytes).to_hex().to_string()
            }));
        }
        assert!(
            expected.contains_key(&format!("{prefix}/{}", MineRegion::FILE))
        );
        let published: Value =
            serde_json::from_slice(&fs::read(&manifest).unwrap()).unwrap();
        assert_eq!(published.get("regions"), Some(&Value::Object(expected)));
        if generation == 1 {
            // A raw synchronous publication inherits all regions and both player paths.
            let level = save.level().clone();
            let entities = fs::read(
                folder.0.join(published["entities"].as_str().unwrap()),
            )
            .unwrap();
            save.commit_checkpoint(&level, &entities, &default())
                .unwrap();
        } else if generation == 2 {
            // The next writer must hash the edited slot and every copied range together.
            drop(save);
            let mut sim = Simulation::geology(&folder);
            sim.app
                .world_mut()
                .run_system_once(|mut terrain: VoxelWorld<'_, '_>| {
                    terrain
                        .set_block(VEIN[2], BlockId::AIR)
                        .expect("mine a second ore");
                })
                .unwrap();
            sim.join_mine_save(false);
            assert!(
                sim.app
                    .world()
                    .resource::<WorldSave>()
                    .last_checkpoint()
                    .unwrap()
                    .background
            );
            folder.stop_mine(sim);
        }
    }
    let reopened = Simulation::geology(&folder);
    assert_eq!(reopened.block_at(VEIN[1]), BlockId::AIR);
    assert_eq!(reopened.block_at(VEIN[2]), BlockId::AIR);
    assert_eq!(reopened.block_at(NUGGET), BlockId::AIR);
    folder.stop_mine(reopened);
    fs::remove_file(
        folder
            .0
            .join("checkpoints/g3/regions")
            .join(MineRegion::FILE),
    )
    .unwrap();
    folder.expect_cold_refusal(&blocks, 3, MineRegion::FILE, "missing");
}

/// Omitting the inventory or a referenced entry must not re-enable directory-only discovery.
#[test]
fn geology_checkpoint_cold_open_requires_exact_region_inventory() {
    let folder = RecoveryFolder::mined("mine-cold-inventory", 0);
    let blocks = ContentRules::load_dir(&content()).unwrap().blocks;
    let manifest = folder.0.join("checkpoint.json");
    let mut published: Value =
        serde_json::from_slice(&fs::read(&manifest).unwrap()).unwrap();
    let regions = published.as_object_mut().unwrap().remove("regions");
    fs::write(&manifest, serde_json::to_vec(&published).unwrap()).unwrap();
    folder.expect_cold_refusal(&blocks, 1, "checkpoint.json", "regions");

    let mut regions = regions.expect("published region inventory");
    let path = format!("checkpoints/g1/regions/{}", MineRegion::FILE);
    let record = regions.as_object_mut().unwrap().remove(&path).unwrap();
    published["regions"] = regions;
    fs::write(&manifest, serde_json::to_vec(&published).unwrap()).unwrap();
    folder.expect_cold_refusal(&blocks, 1, MineRegion::FILE, "unlisted");

    // The stale working copy is byte-identical but never a valid manifest target.
    published["regions"][&path] = record.clone();
    published["regions"][format!("checkpoints/working/{}", MineRegion::FILE)] =
        record;
    fs::write(&manifest, serde_json::to_vec(&published).unwrap()).unwrap();
    folder.expect_cold_refusal(&blocks, 1, MineRegion::FILE, "working");
}

/// A lost manifest must not turn the listing mirror into a new writable world over g1.
#[test]
fn geology_checkpoint_cold_open_never_guesses_a_generation() {
    let folder = RecoveryFolder::mined("mine-cold-manifest", 0);
    let blocks = ContentRules::load_dir(&content()).unwrap().blocks;
    let manifest = folder.0.join("checkpoint.json");
    let before = fs::read(&manifest).unwrap();
    fs::remove_file(&manifest).unwrap();
    folder.expect_cold_refusal(&blocks, 1, "checkpoint.json", "missing");

    // Even an empty or absent region directory must name the generation for recovery.
    fs::write(&manifest, before).unwrap();
    let regions = folder.0.join("checkpoints/g1/regions");
    fs::rename(&regions, folder.0.join("detached")).unwrap();
    folder.expect_cold_refusal(&blocks, 1, "regions", "missing");
    fs::create_dir(&regions).unwrap();
    folder.expect_cold_refusal(&blocks, 1, ".region", "missing");

    // A dedicated server may try creation when both root files have disappeared.
    for name in ["checkpoint.json", "level.json", "entities.json"] {
        fs::remove_file(folder.0.join(name)).unwrap();
    }
    let tree = folder.file_tree().unwrap();
    let new = Level::builder()
        .name("Replacement".into())
        .seed(SEED)
        .build();
    assert!(WorldSave::create(folder.0.clone(), &new, blocks.0).is_err());
    assert_eq!(folder.file_tree().unwrap(), tree);
}

/// Links into working/ can pass a byte check and then disappear during writer setup.
#[cfg(unix)]
#[test]
fn geology_checkpoint_cold_open_rejects_linked_region_directories() {
    use std::os::unix::fs::symlink;

    let folder = RecoveryFolder::mined("mine-cold-linked", 0);
    let blocks = ContentRules::load_dir(&content()).unwrap().blocks;
    let mut checked =
        WorldSave::open(folder.0.clone(), Arc::clone(&blocks.0)).unwrap();
    let g1 = folder.0.join("checkpoints/g1");
    let regions = g1.join("regions");
    let detached = folder.0.join("detached");
    fs::rename(&regions, &detached).unwrap();
    symlink("../working", &regions).unwrap();
    folder.expect_cold_refusal(&blocks, 1, "regions", "symbolic link");
    // The alias could also appear between the read-only check and acquiring the writer.
    let before = folder.file_tree().unwrap();
    assert!(checked.enable_checkpoints().is_err());
    assert_eq!(folder.file_tree().unwrap(), before);

    fs::remove_file(&regions).unwrap();
    fs::rename(&detached, &regions).unwrap();
    fs::rename(&g1, &detached).unwrap();
    symlink(&detached, &g1).unwrap();
    folder.expect_cold_refusal(&blocks, 1, "g1", "symbolic link");

    fs::remove_file(&g1).unwrap();
    fs::rename(&detached, &g1).unwrap();
    let file = regions.join(MineRegion::FILE);
    fs::remove_file(&file).unwrap();
    symlink(
        folder.0.join("checkpoints/working").join(MineRegion::FILE),
        file,
    )
    .unwrap();
    folder.expect_cold_refusal(&blocks, 1, MineRegion::FILE, "regular");
}

impl RecoveryFolder {
    /// Cold-open failures must identify the damaged generation and leave even working/ untouched.
    #[track_caller]
    fn expect_cold_refusal(
        &self,
        blocks: &Blocks,
        generation: u64,
        file: &str,
        reason: &str,
    ) {
        let before = self.file_tree().expect("snapshot damaged world");
        let error = WorldSave::open(self.0.clone(), Arc::clone(&blocks.0))
            .err()
            .expect("opened a damaged checkpoint")
            .to_string();
        assert_eq!(self.file_tree().expect("snapshot refused world"), before);
        // Include the manifest even when the failing file is a player or region record.
        assert!(
            error.contains("checkpoint.json")
                && error.contains(&format!("g{generation}"))
                && error.contains(file)
                && error.contains(reason),
            "{error}"
        );
    }

    /// Replay the exact original QUIC intents after reopening, checking both receipts and ownership.
    fn replay_nugget(&self, requests: [ControlC2S; 2], bag: [ItemStack; 1]) {
        let mut sim = Simulation::geology(self);
        sim.guest.check_initial_inventory(&mut sim.app, &bag);
        let restored = sim.block_at(NUGGET);
        // Replay both real requests before checking the block, so a refill exposes the full award.
        let mut accepted = 0;
        for request in requests.clone() {
            sim.guest
                .io
                .send_control(request)
                .expect("replay the mining request");
            let ack = sim.guest.take(|| sim.app.update(), |e| matches!(e,
                ClientEvent::Control(ControlS2C::BlockActionAck { cell, .. }) if *cell == NUGGET.to_array()
            ));
            if matches!(
                ack,
                ClientEvent::Control(ControlS2C::BlockActionAck {
                    accepted: true,
                    ..
                })
            ) {
                accepted += 1;
            }
        }
        // Advance the pickup delay and drain earlier reliable messages with one stale finish.
        sim.advance(45);
        sim.guest.expect_action(
            &mut sim.app,
            requests[1].clone(),
            NUGGET,
            false,
        );
        let receipts = sim
            .guest
            .inbox
            .iter()
            .filter(|e| {
                matches!(
                    e,
                    ClientEvent::Control(ControlS2C::PickupReceipt { .. })
                )
            })
            .count();
        let world = sim.app.world_mut();
        let miner = world
            .query::<&ServerPlayer>()
            .iter(world)
            .find(|p| p.id.as_str() == "observer")
            .expect("returning miner");
        let count = miner.inventory.stack(0).expect("original nugget").count;
        assert_eq!((accepted, receipts, count), (0, 0, 1));
        assert_eq!(restored, BlockId::AIR);
        sim.guest.check_pickup(None);
        sim.check_loot([&[], &bag], &[]);
    }

    /// A cold writer must rediscover checksum damage before its first streaming or simulation tick.
    fn reject_unrepaired_restart(&self, wait: bool) {
        let manifest = self.0.join("checkpoint.json");
        let before = fs::read(&manifest).expect("g1 manifest");
        let g1 = self.0.join("checkpoints/g1");
        let region = g1.join("regions").join(MineRegion::FILE);
        let original = fs::read(&region).expect("healthy g1 region");
        let entities = fs::read(g1.join("entities.json")).expect("g1 entities");
        // Keep the live rejection and prove the cold reader now rejects the same damage.
        let mut first = Simulation::damaged_mine(
            self,
            MineDamage::SharedOreChecksum,
            VEIN[1],
            &[],
        );
        first.expect_rejected_save(true, &manifest, &before);
        self.stop_mine(first);

        let rules = ContentRules::load_dir(&content()).expect("shipped pack");
        self.expect_cold_refusal(
            &rules.blocks,
            1,
            MineRegion::FILE,
            "checksum",
        );
        fs::write(&region, &original).expect("restore the published file");
        let mut settings = config();
        settings.save = Some(
            WorldSave::open(self.0.clone(), Arc::clone(&rules.blocks.0))
                .expect("open repaired mine"),
        );
        // Reintroduce the fault between cold verification and writer setup. The first
        // publication must still verify inherited slots before any streaming request.
        MineDamage::BadOreChecksum.inject(&region);
        let mut sim = Simulation::start(rules, settings);
        let mut save = sim.app.world_mut().resource_mut::<WorldSave>();
        let level = save.level().clone();
        if wait {
            let result = save.commit_checkpoint(&level, &entities, &default());
            assert!(
                matches!(result, Err(voxel_world::SaveError::Corrupt(_))),
                "{result:?}"
            );
        } else {
            save.queue_checkpoint(entities, default())
                .expect("queue before streaming");
            // Drain only the queued worker. No update or streaming job can report a failed read.
            sim.app.world_mut().trigger(SaveWorld { wait: true });
        }
        assert!(
            sim.app
                .world()
                .resource::<WorldSave>()
                .last_checkpoint()
                .is_none()
        );
        assert_eq!(fs::read(&manifest).expect("unchanged manifest"), before);
        assert!(region.exists());
        self.stop_mine(sim);
        fs::write(&region, original).expect("repair g1 checksum");
        let mut repaired = Simulation::geology(self);
        repaired.join_mine_save(wait);
        let timing = repaired
            .app
            .world()
            .resource::<WorldSave>()
            .last_checkpoint()
            .expect("publish repaired mine");
        assert_eq!(timing.background, !wait);
        assert_eq!(repaired.block_at(NUGGET), BlockId::AIR);
        assert_eq!(repaired.block_at(VEIN[1]), BlockId::AIR);
    }
}

/// A prior refusal must survive reopening without repair even for a direct synchronous caller.
#[test]
fn geology_checkpoint_unrepaired_restart_sync() {
    RecoveryFolder::mined("mine-restart-sync", 100)
        .reject_unrepaired_restart(true);
}

/// A prior refusal must survive reopening when the first operation queues a background save.
#[test]
fn geology_checkpoint_unrepaired_restart_background() {
    RecoveryFolder::mined("mine-restart-background", 100)
        .reject_unrepaired_restart(false);
}

/// The first background checkpoint must never pair a harvested player's bag with a regenerated clue.
#[test]
fn geology_checkpoint_first_background_owns_the_harvest() {
    use voxel_world::{EditedChunks, Unsaved};

    let folder = RecoveryFolder::private("mine-first-background");
    let mut sim = Simulation::geology(&folder);
    let item = sim.item("limonite_nugget");
    let bag = [ItemStack::new(item, 1)];
    let requests = sim.mining_requests(NUGGET);
    sim.harvest_for_save(NUGGET, item);
    sim.check_loot([&[], &bag], &[]);
    let working = folder.0.join("checkpoints/working").join(MineRegion::FILE);
    assert!(!working.exists());
    // A cached, out-of-view edit loses its extra reference only when normal ECS polling
    // collects the batch. Freeze virtual time so neither autosave nor a retry can hide it.
    sim.app
        .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::ZERO));
    let cached = Arc::new(Chunk::Uniform(BlockId::AIR));
    let collected = Arc::downgrade(&cached);
    sim.app
        .world_mut()
        .resource_mut::<EditedChunks>()
        .0
        .insert(ChunkPos::default(), cached);
    let ready = std::sync::Barrier::new(2);
    let deadline = Instant::now() + Duration::from_secs(15);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            ready.wait();
            while let Err(error) = fs::remove_file(&working) {
                assert!(
                    error.kind() == std::io::ErrorKind::NotFound
                        && Instant::now() < deadline,
                    "waiting for the first working link: {error}"
                );
                std::hint::spin_loop();
            }
        });
        ready.wait();
        sim.save_mine(false);
        assert_eq!(collected.strong_count(), 2);
    });
    while collected.strong_count() > 1 {
        assert!(Instant::now() < deadline, "background write not collected");
        sim.app.update();
    }

    let manifest = folder.0.join("checkpoint.json");
    let timing = sim.app.world().resource::<WorldSave>().last_checkpoint();
    if timing.is_none() {
        assert!(!manifest.exists());
        let world = sim.app.world();
        let pos = ChunkPos::from_world(NUGGET).0;
        let entity = *world.resource::<ChunkMap>().0.get(&pos).unwrap();
        assert!(world.get::<Unsaved>(entity).is_some());
        // Nothing is missing from the initial world. Retrying must rebuild the lost file
        // from the still-dirty snapshot without a second edit or another harvest.
        sim.save_mine(false);
        while sim
            .app
            .world()
            .resource::<WorldSave>()
            .last_checkpoint()
            .is_none()
        {
            assert!(
                Instant::now() < deadline,
                "background retry never published"
            );
            sim.app.update();
        }
    }
    assert!(
        sim.app
            .world()
            .resource::<WorldSave>()
            .last_checkpoint()
            .unwrap()
            .background
    );
    let generation: Value =
        serde_json::from_slice(&fs::read(manifest).unwrap()).unwrap();
    assert_eq!(generation.get("generation"), Some(&json!(1)));
    folder.stop_mine(sim);
    // If the unlink raced after staging, g1 was already safe. Either order must prevent duplication.
    folder.replay_nugget(requests, bag);
}

/// Once cached, an inherited file still needs verification after a same-size in-place change.
#[test]
fn geology_checkpoint_rechecks_changed_inherited_bytes() {
    let folder = RecoveryFolder::mined("mine-in-place", 100);
    let rules = ContentRules::load_dir(&content()).unwrap();
    let mut save =
        WorldSave::open(folder.0.clone(), Arc::clone(&rules.blocks.0)).unwrap();
    let level = save.level().clone();
    let entities =
        fs::read(folder.0.join("checkpoints/g1/entities.json")).unwrap();
    let commit = |save: &mut WorldSave| {
        save.commit_checkpoint(&level, &entities, &default())
    };
    assert_eq!(commit(&mut save).unwrap(), 2);
    let published = save.last_checkpoint();
    let manifest = folder.0.join("checkpoint.json");
    let before = fs::read(&manifest).unwrap();
    let working = folder.0.join("checkpoints/working").join(MineRegion::FILE);
    let bytes = fs::read(&working).unwrap();
    let mut corrupt = bytes.clone();
    *corrupt.last_mut().unwrap() ^= 1;
    // Preserve the inode and byte count, advancing mtime even on coarse filesystems.
    let previous = fs::metadata(&working).unwrap().modified().unwrap();
    fs::write(&working, corrupt).unwrap();
    fs::File::options()
        .write(true)
        .open(&working)
        .unwrap()
        .set_modified(previous + Duration::from_secs(2))
        .unwrap();
    let result = commit(&mut save);
    assert!(
        matches!(result, Err(voxel_world::SaveError::Corrupt(_))),
        "{result:?}"
    );
    assert_eq!(save.last_checkpoint(), published);
    assert_eq!(fs::read(manifest).unwrap(), before);
    fs::write(working, bytes).unwrap();
    assert_eq!(commit(&mut save).unwrap(), 3);
}

/// The exit status must reflect a refused final publication even with a writable live layer.
#[test]
fn geology_checkpoint_failed_exit_reports_unsaved_brick() {
    let folder = RecoveryFolder::mined("mine-failed-exit", 100);
    let manifest = folder.0.join("checkpoint.json");
    let before = fs::read(&manifest).unwrap();
    let mut sim = Simulation::damaged_mine(
        &folder,
        MineDamage::MissingRegion,
        VEIN[1],
        &[],
    );
    let marker = IVec3::new(19114, 173, 4533);
    let brick = sim
        .app
        .world()
        .resource::<Blocks>()
        .0
        .state_by_name("shale_bricks")
        .unwrap();
    sim.app
        .world_mut()
        .run_system_once(move |mut terrain: VoxelWorld<'_, '_>| {
            assert_eq!(terrain.set_block(marker, brick), Ok(BlockId::AIR));
        })
        .unwrap();
    sim.app.world_mut().write_message(AppExit::Success);
    sim.app.update();
    assert_eq!(fs::read(manifest).unwrap(), before);
    assert!(
        sim.app
            .world()
            .resource::<WorldSave>()
            .last_checkpoint()
            .is_none()
    );
    assert_eq!(sim.app.should_exit(), Some(AppExit::error()));
    folder.stop_mine(sim);
    let reopened = Simulation::geology(&folder);
    assert_eq!(reopened.block_at(marker), BlockId::AIR);
    assert_eq!(reopened.block_at(NUGGET), BlockId::AIR);
}

/// A threaded host must retain its exclusive world until the caller can repair and retry.
#[test]
fn geology_checkpoint_threaded_shutdown_can_retry() {
    let folder = RecoveryFolder::mined("mine-stop-retry", 100);
    let manifest = folder.0.join("checkpoint.json");
    let before = fs::read(&manifest).unwrap();
    let original = fs::read(
        folder
            .0
            .join("checkpoints/g1/regions")
            .join(MineRegion::FILE),
    )
    .unwrap();
    let rules = ContentRules::load_dir(&content()).unwrap();
    let registry = Arc::clone(&rules.blocks.0);
    let mut settings = config();
    settings.save =
        Some(WorldSave::open(folder.0.clone(), Arc::clone(&registry)).unwrap());
    let (server, _peer) = local_pair(256);
    let mut handle = ServerHandle::spawn(
        settings,
        rules,
        ServerTransport::Integrated(ServerMux::new(server)),
    )
    .unwrap();
    MineDamage::MissingRegion
        .inject(&folder.0.join("checkpoints/working").join(MineRegion::FILE));
    for _ in 0..2 {
        let failure = handle.shutdown().expect_err("missing inherited edits");
        assert_eq!(failure.last_generation, Some(1));
        assert!(failure.to_string().contains("progress was not saved"));
        assert!(failure.to_string().contains("g1"));
        assert_eq!(fs::read(&manifest).unwrap(), before);
        let mut other =
            WorldSave::open(folder.0.clone(), Arc::clone(&registry)).unwrap();
        assert!(
            matches!(other.enable_checkpoints(), Err(voxel_world::SaveError::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock)
        );
    }
    folder.repair_mine(&original);
    handle.shutdown().expect("repaired exit");
    let save = WorldSave::open(folder.0.clone(), registry).unwrap();
    assert_eq!(save.checkpoint_generation(), Some(2));
    let reopened = Simulation::geology(&folder);
    assert_eq!(reopened.block_at(NUGGET), BlockId::AIR);
    assert_eq!(reopened.block_at(VEIN[1]), BlockId::AIR);
}

/// A synchronous exit retry must also retain edits lost between the barrier and its publisher.
#[test]
fn geology_checkpoint_synchronous_retry_rewrites_lost_snapshots() {
    let folder = RecoveryFolder::private("mine-sync-retry");
    let mut sim = Simulation::geology(&folder);
    let item = sim.item("limonite_nugget");
    let bag = [ItemStack::new(item, 1)];
    let requests = sim.mining_requests(NUGGET);
    sim.harvest_for_save(NUGGET, item);
    let world = sim.app.world_mut();
    let pos = ChunkPos::from_world(NUGGET).0;
    let entity = *world.resource::<ChunkMap>().0.get(&pos).unwrap();
    // The region write is synchronous, but player capture and publication are deferred.
    world.trigger(SaveWorld { wait: true });
    fs::remove_file(
        folder.0.join("checkpoints/working").join(MineRegion::FILE),
    )
    .unwrap();
    world.flush();
    assert!(!folder.0.join("checkpoint.json").exists());
    assert!(world.resource::<WorldSave>().last_checkpoint().is_none());
    assert!(world.get::<voxel_world::Unsaved>(entity).is_some());
    sim.save_mine(true);
    assert!(
        sim.app
            .world()
            .get::<voxel_world::Unsaved>(entity)
            .is_none()
    );
    assert_eq!(
        sim.app
            .world()
            .resource::<WorldSave>()
            .checkpoint_generation(),
        Some(1)
    );
    folder.stop_mine(sim);
    folder.replay_nugget(requests, bag);
}
