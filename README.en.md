# Voxel Horizon

English | [简体中文](README.md)

Voxel Horizon is an editable voxel sandbox built with Rust (edition 2024) and Bevy 0.20. Its world is generated on demand with no fixed map border: players can gather, craft, build, store and smelt, either solo, opened to a LAN, or on a dedicated server where everyone edits the same world.

This guide covers version `0.1.0` as of 2026-12-18. The project is under active development, so save, terrain and network protocol versions will change. Read [Versions and compatibility](#versions-and-compatibility) before upgrading.

**Save format 8, terrain revision 14 and network protocol 21 require a new world.** Update the client and server together. Keep older saves with their matching build.

## In-game screenshots

All screenshots below were captured by the repository's own examples with the fixed seed `20261128` and the High shader preset (rendered at 1920×1080, scaled to 1280×720), with no HUD. More images live in [`docs/images/`](docs/images).

| The Divide on a clear day | Same camera: distant storm and rain curtain |
|---|---|
| ![Clear view of the Divide with rivers, snow line and forests](docs/images/divide.jpg) | ![A storm cloud behind the ridge and rain falling in the distance from the same camera](docs/images/rain-front.jpg) |
| **Distant rainfall**: storm column and precipitation over a valley | **Distant LOD**: natural terrain, simplified crowns and a hazy horizon |
| ![A storm cloud and rain column seen over a distant valley from high ground](docs/images/distant-rain.jpg) | ![Ridge terrain with contour-like LOD steps fading into distant haze and rain](docs/images/horizon-ridge.jpg) |
| **Distant player landmark**: full chunks are unloaded, only the watchtower silhouette remains | **Landmark lights**: the same distant view at night |
| ![The silhouette of a watchtower far away on a ridge](docs/images/landmark-day.jpg) | ![Lit windows and lantern points of the distant watchtower under a starry sky](docs/images/landmark-night.jpg) |
| **Lake outlet waterfall and landing spray** | **Lakeshore, water reflections and vegetation** |
| ![Lake water dropping over rock steps into a pool](docs/images/lake-outlet.jpg) | ![Lakeshore, tree reflections and distant mountains on a clear day](docs/images/woodland-clear.jpg) |

- The first two images share the same camera and time and differ only in weather: the right image places a single storm cell in the distance with `storm_at`, leaving the foreground clear so the cloud base and rain curtain behind the ridge stay readable.
- `distant-rain.jpg` looks down on a distant storm column. `horizon-ridge.jpg` shows the 256-block distant slices with simplified terrain/crowns, distant weather and the fog handoff.
- When `landmark-day.jpg` and `landmark-night.jpg` were taken, the full chunk column containing the watchtower was unloaded (0 local slices): the tower comes from the sparse landmark summaries replicated by the server. Its night lights are display-only and do not create real light sources.
- Other images: `acacia.jpg` (savanna), `sunflowers.jpg` (forest flowers), `decor.jpg` (decor shelf), `mesa.jpg` (red mesa), `river-bend.jpg` (river step), `moonrise.jpg` (moonlit night), `woodland-storm.jpg` (stormy lakeshore), `landmark-near.jpg` (watchtower close-up).

## What you can play today

- **An infinite, on-demand world**: terrain is cached in 512×512-block regions and rebuilt independently from the seed. Coarse and fine erosion, drainage, depression filling and river carving produce valleys, lakes, waterfalls and coasts. There are 24 biomes (plains, forest, desert, snowy, rainforest, savanna, wetland, ocean, coral reef, alpine, glacier and more); temperature, humidity, slope and lithology shape the surface, vegetation and ores.
- **Ten kinds of ruins** dot the landscape. Look for partly buried cottages in the woods and broken bridgeheads on dry riverbanks. Plains and meadows hold roofless longhouses, broken livestock enclosures, dry wells, freestanding stone arches and rings of standing stones. Watchtower ruins and lone chimneys appear in both woodland and grassland, with stepped retaining walls on slopes. Build on the remains or salvage cobblestone, mossy cobblestone, weathered stone bricks, oak planks and logs. Stone requires a suitable tool. There are no containers or bonus loot. Removed blocks stay gone when you return.
- **Readable ecosystems**: 17 tree species, each with cut logs, six-sided bark wood, plain and frosted leaves, planks, fences and fence gates; ground cover, aquatic plants, caves and ores follow habitats. Tree hangings (vines, beehives) appear in supported forests and drop when their supporting block is removed.
- **Wildlife** roams, forages and flees. Look for sailbucks in meadows and savannas, hazelcurls in forests and mixed forests, and reed herons along rivers and lakes. Hold the right food to lead them or right-click to feed one.
- **Rock layers and ore veins** vary by region. Nine rock types host 22 minerals. The nine kinds of pebbles tell you which rock lies underfoot. Ten kinds of metal nuggets point to nearby deposits of the same mineral.
- **Gathering, building and crafting** span 98 shaped, shapeless and smelting recipes in the default pack. Make crafting tables, furnaces, chests, torches, glass and stone slabs. Orient blocks and connect fences and gates. Tool progression in new worlds currently stops at stone.
- **Inventory and off hand**: 36 main slots (including a 9-slot hotbar) plus one off-hand slot, with drag-and-drop, Shift quick transfer, Ctrl+Q stack drop, and held/first-person item models that follow equipment.
- **Pickup notices and the minimap** appear automatically. Only the collector sees how many items went into their bag. The north-up minimap shows the surface explored during this connection, your heading and a distinct icon for each nearby animal species. It updates as you build bridges, remove roofs or fell trees.
- **Day/night, weather and rendering**: a 30 Hz fixed simulation step and a day of about 30 real minutes; weather cells are 512 blocks wide and cover clear, cloudy, rain, snow and storm (with lightning). Rendering uses Bevy + WESL with switchable terrain lighting models, cascaded shadows, local point-light shadows, colored voxel light, volumetric fog/light shafts, water reflection/refraction/caustics, moving cloud shadows, roof-aware precipitation and a 768–2048-block horizon.
- **Spatial water sounds** change with the depth and slope of a stream. A waterfall's low roar comes from where the water lands. Turn your head or walk along a river to hear its direction change. Going underwater or taking shelter muffles the sound. Still lakes and oceans stay quiet.
- **Material sounds** distinguish wood, stone, earth and snow underfoot. You can hear your own and nearby players’ footsteps and landings. Mining makes light taps as you work. Only your own confirmed breaks and placements play completion sounds, with the server confirming edits in both single-player and multiplayer.
- **Distant LOD and distant weather**: terrain beyond the editable chunk radius uses 256-block slices. Near full chunks it samples the surface every 2 blocks and gradually switches to every 4 blocks farther out. Distant crowns reuse the near trees' species, roots and heights but simplify to a few voxels, blending into full chunks through fog. The server sends clients an 11×11 window of weather cells with current values, next-step forecasts and lightning; distant clouds, cloud shadows, fog and rain curtains sample by world position and time, while nearby precipitation still checks each column's roof height.
- **Player builds visible from afar**: new solid blocks and light emitters above the original surface or water in edited chunks are replicated as sparse landmark summaries (one occupancy/light mask per 2×2×2 cell). They update on edits, demolition, leaving range and reconnect, but are display-only: no collision, interaction or real light, and no underground structures, dug-out terrain or gaps from felled natural trees.
- **Shared multiplayer building**: single-player launches an independent authoritative server in the same process, and the two sides communicate only through `voxel-protocol` messages. The same logic powers “Open to LAN” and the standalone `voxel-server`. Up to 16 players by default; movement, mining/placing, containers and furnaces, drops, wildlife, day/night, weather, landmarks, player models and actions are synchronized.
- **Player models**: a built-in YSM 2.6.5-format default voxel player model (`assets/ysm/default`) supports installing extra packs, switching textures, an extra-animation roulette, first-person arms and multiplayer appearance sync. Models are presentation-only and never affect physics.
- **Saving**: region files are zlib-compressed; players, entities and chunks are published together through generation checkpoints and a writer lock, with autosave and a blocking save on key exits.

This version has **no** health/hunger/damage/death loop, villagers, quests, trading, chat, parties, waypoints or land claims. See [Current limitations and known issues](#current-limitations-and-known-issues) for the full list.

## Quick start

### Requirements

- A stable Rust toolchain (`rust-toolchain.toml` selects `stable` with `rustfmt` and `clippy`).
- A Vulkan/wgpu-capable GPU and driver. Development and verification currently target Linux; Windows/macOS do not yet have automated builds.
- The first build compiles Bevy and graphics dependencies. Prefer `--release` when running the game; dev builds enable Bevy dynamic linking by default through `voxel-game`'s `dev` feature.

### Single-player

```sh
cargo run --release -p voxel-game
```

On the title screen choose **New World**, enter a name and seed (leave the seed blank for a random one; it accepts signed integers, unsigned 32-bit integers or arbitrary text). The in-process authoritative server owns the save once you enter.

Optional launch flags:

```sh
cargo run --release -p voxel-game -- --seed 20261128 --name Alice
```

- `--seed <SEED>`: prefill the seed in the New World form.
- `--name <NAME>`: prefill the multiplayer display name.
- `--connect <ADDR>`: connect to a server after startup (default `127.0.0.1:25565`).
- `--native-terrain` / `--face-culling`: choose terrain draw order and face culling (defaults to near-first with directional face culling).

### LAN multiplayer

1. While hosting a single-player world, press `Esc` to open settings and click **Open to LAN**. Other players on the same LAN join with **Multiplayer** on the title screen using the address and port shown there.
2. Alternatively, connect directly from the command line:

```sh
cargo run --release -p voxel-game -- --connect 192.168.1.20:25565 --name Bob
```

The LAN listener is an ephemeral endpoint owned by the host's in-process server; it closes when the host leaves the world. It assumes a trusted LAN/friends environment and has no account authentication or anti-cheat.

### Dedicated server

```sh
cargo run --release -p voxel-server -- \
  --bind 0.0.0.0:25565 \
  --world target/worlds/demo \
  --seed 20261128 \
  --name "Demo World"
```

Connect a client:

```sh
cargo run --release -p voxel-game -- --connect 127.0.0.1:25565 --name Bob
```

`voxel-server` flags:

| Flag | Default | Meaning |
|---|---|---|
| `--bind <ADDR>` | `127.0.0.1:25565` | QUIC listen address; use `0.0.0.0:25565` or a specific interface for LAN/public access |
| `--seed <SEED>` | `0` | Seed for a new in-memory world or save; an existing save overrides it |
| `--world <DIR>` | none | World save directory; created if absent, opened if present. **Without it the server runs in memory only and loses the world on exit** |
| `--models <DIR>` | none | Operator-installed YSM model pack directory, served read-only to clients |
| `--content <DIR>` | repository `assets/content` | Content pack directory; the server loads gameplay rules only, not textures or audio |
| `--radius <N>` | `8` | Maximum horizontal chunk radius granted to each client; a client's larger request is clamped |
| `--name <NAME>` | `Voxel Horizon` | World display name (new worlds only) |

The dedicated server and clients must agree on the **same protocol version and gameplay content digest**; translations, textures and JSON key order do not affect the handshake.

### Server timings

Dedicated and integrated servers log a `server ticks` summary about every 10 seconds and on graceful shutdown. Set `RUST_LOG=voxel_server::metrics=info` to isolate it. The window includes the final update. Each phase lists sample count, mean, P50, P95 and maximum, with times in milliseconds. When any phase reaches 8,192 samples, the window closes at the end of that update. The log reports further samples excluded from each phase's distribution, for example `Save_omitted=3`.

- **Check `Fixed` first.** Each 30 Hz simulation step has its own sample. `over_budget` counts steps longer than 33.33 ms. `Simulation` covers terrain, drops and movement, with `Players` showing the movement portion. `Wildlife` follows, then menus and snapshot broadcasts in `Post`.
- **Check `Update` separately.** This spans session polling through the end of the server update, independent of client rendering. An update can run zero or more fixed steps. `catch_up` counts steps beyond the first, `overloads` counts clock backlog warnings and `compensations` counts updates that pay down a backlog of at least one tick. `Sessions` includes input and actions, `Streaming` spans planning through the start of replication, `Columns` covers baseline capture, job submission and sends, and `Tail` includes subsequent interest updates.
- **Workers and networking.** `gen` and `encode` show completed chunk generation or restore jobs and column encodes, mean queue and execution times, and peak pending and in-flight counts. Pending columns may still need terrain. Baseline `requests` count recipients. `distinct` estimates versions by fingerprinting coordinates, layer lifetimes and revisions, reporting a lower bound beyond 8,192 versions. The duplicate percentage shows potential reuse. `shared` counts local handoffs and `encoded_B` counts encoded column bytes including frame headers. `queued` counts accepted sends, `full` counts full-queue responses and `backlog_peak` covers unsent controls, deltas and ready column frames. Quinn exposes path losses as `quic_lost` and provides no exact retransmission count.
- **Saving.** `Save` records time spent on checkpoint attempts on the simulation thread, including failed chunk writes, and can overlap `Update`. `checkpoint` retains the time of the latest root manifest replacement confirmed durable in this run (Unix seconds) and its main-thread blocking time in milliseconds. Blocking time includes synchronous cleanup and excludes background disk I/O.

### Data locations

**A failure before the manifest is replaced leaves the previous checkpoint in place.** The staged regions and chunks must match the existing edits and the current batch exactly. The server refuses to publish if an entry is missing, unexpected or undecodable. Reopening can roll back all building, mining, inventories, drops, animals and other world changes since that checkpoint. If no checkpoint has ever been published, the entire session may be lost. Refusing a new checkpoint cannot repair existing damage.

**If the manifest was replaced but the world directory failed to sync, the new generation may already be visible.** Either generation could survive a power loss. The server reports a failed save, keeps both generations and retains pending edits for retry. Leave both generation directories intact.

If the final save fails, the integrated server pauses and shows the last confirmed generation. Fix the underlying problem, such as disk space or permissions, then choose **Retry Save**. **Discard Progress** releases the world and loses unsaved changes. A dedicated server logs the failure and the last confirmed generation. On Ctrl+C, exit status 130 means the shutdown completed and status 1 indicates a failed save. Startup rebuilds `checkpoints/working`, so do not use it as a backup.

**Back up and restore all files from the same checkpoint.** Stop the server and keep the whole world directory, including `checkpoint.json`, the generation's level, entities and all regions, plus every referenced player file even when it lives in an older generation directory. Avoid mixing regions from different generations. Do not modify or replace files in the world folder while the game or server is running, as integrity checks cover files lost or damaged while it is stopped.

**When you open a world, format 8 checks each region’s path, byte length and BLAKE3 checksum against the manifest.** Each region path must be unique. The root manifest, checkpoint directories and referenced files cannot be symbolic links. Regular hard links are supported. If a file or slot is missing, truncated or corrupted, the game names the generation and file, refuses to open the world and leaves the save untouched. This prevents harvested ore, nuggets and loose stones from regenerating. If generation directories remain but the root manifest is missing, the game also refuses to open or create a world there. Restore a complete backup.

**The manifest must point to each player record written in the current generation.** If the manifest omits that player or points to an older record, the game refuses to open the world and leaves the save intact to prevent inventory loss. Players without a new record can still inherit an earlier one.

- World saves: `$XDG_DATA_HOME/voxel-horizon/worlds` on Linux, or `~/.local/share/voxel-horizon/worlds` if unset. Other platforms use Bevy's per-user preferences directory followed by `voxel-horizon/worlds`.
- Player models: `voxel-horizon/models` next to the saves; the built-in pack ships with the repository.
- Settings: `voxel-horizon/settings.toml` in the user config directory (usually `~/.config/voxel-horizon/settings.toml` on Linux).
- Multiplayer identity: `identity.json` in the save root stores this machine's `PlayerId` and last display name.

## Controls

| Action | Input |
|---|---|
| Move / jump / sprint | `W` `A` `S` `D` / `Space` / left `Ctrl` |
| Look | Mouse |
| Mine | Hold left mouse button (aim at a block; some blocks need a suitable tool or tool tier to drop) |
| Place / interact | Right mouse button (place a block, or open a chest, furnace or crafting table) |
| Lead / feed | Hold food in your main hand and walk slowly. Right-click an animal within 3.5 blocks to feed it one item. Use `Shift` + right-click to interact with a block instead. |
| Pick up dropped items | Walk close to collect them automatically |
| Select hotbar slot | `1`–`9` |
| Inventory / close UI | `E` / `Esc` |
| Open settings / go back one page / return to play | `Esc` |
| Drop one / whole stack | `Q` / `Ctrl+Q` |
| Swap main hand and off hand | `F` (in gameplay swaps the selected hotbar slot with the off hand; in a menu swaps the hovered slot) |
| Quick-transfer items | `Shift` + click in a menu |
| Player model screen | `Y` |
| Animation roulette / lock extra animation | `Z` / `Alt+L` |
| Debug overlay | `F3` |
| Toggle spectator/free camera | `F4` |
| Toggle first-person / rear view | `F5` |
| Cycle triangle debug view | `F6` |

**Leading wildlife** works when an animal can see its food in your main hand within nine blocks. Walk slowly and up to three animals will follow. They wait nearby when you stop. Switching between suitable foods keeps the animal following. Holding an unsuitable item, running out of food, opening a container or getting too far ahead ends the lead. The hint below the crosshair shows a preferred food or the cooldown. Feeding takes one item and starts a one-second eating animation and a five-second cooldown. Leading costs no items.

| Animal | Food you can gather |
|---|---|
| Sailbuck | Wild Short Grass, Savanna Grass, Tall Savanna Grass |
| Hazelcurl | Wild Flax, Lingonberry, Blueberry |
| Reed Heron | Wild Reed, Wild Long Grass, Reed |

An animal stays in the save after you feed it or lead it at least eight blocks from its starting point or across a 64-block habitat cell boundary. The world also keeps the latest 256 ordinary dormant records. Distant animals stop moving.

**Pickup notices** in the lower right count only ground items that fit in your inventory or hotbar. If you can take three logs from a stack of eight, you see “+3 Oak Log” and five stay on the ground. Pickups of the same item with the same wear merge within 0.8 seconds. Up to four rows appear at once. Crafting, chest transfers and restoring your inventory at login produce no notices.

**The minimap** in the upper right covers about 192×192 blocks. North stays up and the arrow follows your heading. Switching views with `F5` keeps the map centered on you. Sailbucks, Hazelcurls and Reed Herons each have a distinct upright icon. Only nearby animals synced by the server appear, and their icons disappear when they leave that range.

Unexplored areas stay blank until their full near-terrain data arrives. Previously explored areas outside the loaded range appear dimmed and hatched. History is bounded and clears when you leave or reconnect. Menus and the `F4` free camera hide both overlays while pickup notices continue to expire.

`Esc` opens settings for language, font, field of view, frame cap, VSync, render distance (4–16 chunks), shader presets/custom options, player model, and **Open to LAN** in an integrated single-player world.

The first time you switch 4× MSAA, TAA, or HDR, the game prepares the new rendering pipelines in the background. You can keep moving and looking around with the previous settings until the new ones are ready. If you change your selection again, the latest choice takes effect.

Under **Settings → Audio → Adjust…**, change master volume, ambience, sound effects and music in 1% steps. Changes take effect immediately. Lower ambience to soften wind, rain, thunder and running water while keeping footsteps and mining audible. **Mute all** keeps the four levels and lets loops continue silently. The `[game.audio]` section of the local `settings.toml` applies to every world. The music slider controls an existing track. Entering a world does not start one automatically.

## Progression

Grass blocks, leaves and tintable plants use local biome colors. The inventory and hands follow the player, drops follow their own position, and placed blocks use the destination column. Biome colors do not split stacks. Species and snow forms remain distinct. Classic mode and packs without a biome palette use fixed colors. Natural turf tops and same-species leaves blend within a quarter block on each side of a biome boundary. Optional turf patterns vary by position and fall back to plain turf. When the textures exceed the GPU’s per-array limit, the client uploads them in pages and keeps all 17 leaf textures. On devices limited to 256 layers per array, the default pack’s 400 layers split into arrays of 256 and 144 layers.

Plant icons, held items and drops share one representative 3D specimen. Planting chooses the shape and rotation from the destination coordinates. The crosshair highlights the first selection shape it hits. Left-click an underwater plant to harvest it while leaving the water and the block beneath it intact. Aim outside its outline to target a block behind it.

Only species explicitly marked as waterloggable can share a water cell. The default pack marks 13 aquatic sprites and the standalone reed. Right-click a sturdy underwater floor to replant them without changing the water level or flow. Unmarked blocks, slabs and plants leave both water and inventory intact. Click above the midpoint of a side face to place an upper slab. Furnaces face the player and wall decorations attach to the clicked wall.

**Tool progression in new worlds currently stops at stone.** Veins replace the old coal and iron clusters. Lignite, bituminous coal and the three iron minerals each drop their own raw ore. Natural materials no longer supply the coal or raw iron used by the old recipes. The recipes for iron ingots and tools remain in the pack, but gathering alone cannot supply their ingredients.

1. Harvest a natural trunk by hand to get bark wood of that species. Placed logs and bark wood each drop themselves.
2. Press `E` to open the inventory. One log or one block of bark wood makes four planks of that species. Four planks in a 2×2 square make a crafting table. Two vertical planks make four sticks. Four matching logs in a 2×2 square make three blocks of bark wood. There is no reverse recipe.
3. Craft a wooden pickaxe, axe and shovel from planks and sticks. Mine raw rock with the wooden pickaxe to get matching cobble. Gather gravel by hand or use a shovel for speed.
4. Mix ordinary cobblestone and any of the nine regional cobbles to make stone tools. Arrange eight cobbles in a ring to make a furnace. Put four matching regional cobbles in a 2×2 square to get four bricks of that rock type.
5. Light the furnace with wood. Turn logs or bark wood into charcoal, then combine charcoal with a stick to make torches. Smelt sand into glass and any cobble into stone. The [fuel table](assets/content/data/horizon/data_maps/item/furnace_fuels.json) is unchanged. Raw lignite and bituminous coal cannot fuel the furnace.
6. Left-click a nugget or loose rock, then walk over the drop. Each model yields one item instantly, even by hand, without wearing out tools. Dig near a nugget to look for ore. A stone pickaxe can harvest 20 minerals. Diamond and emerald still require an iron pickaxe. Breaking ore with the wrong tool yields nothing.

**Use pebbles to identify rock.** Each pebble matches the first natural rock layer beneath the surface cover in its column. Where a valley cuts through the upper layer, you may find slate pebbles from the middle layer or granite from the bottom layer. For sulfur, look for basalt or andesite. Sulfur forms only in these two rocks, in the `normal` window 20–60 blocks below ground measured at the vein center.

**Follow the nuggets.** When the world generates, each nugget has matching ore within three blocks horizontally and at most 32 blocks below ground. Ore can also occur without nuggets. Collecting a nugget leaves the vein intact, and mining out a vein leaves any remaining clues in place. Harvested ore, nuggets and loose rocks never regenerate, even after you reconnect or reopen the world.

The new raw ores, nuggets and pebbles have no crafting, smelting or fuel uses yet. The default pack still excludes knapping, flint, fallen branches and off-hand knapping interactions.

The world starts at 09:00; a day is 54,000 ticks (about 30 real minutes at 30 Hz). Pausing the sun does not pause physics or block simulation. `F3` shows coordinates, frame time, streaming queues, biome, time of day, weather, cloud/rain, wind, shelter state and horizon coverage.

## Project layout

The workspace contains 21 `voxel-*` crates grouped by responsibility:

| Group | Crates | Responsibility |
|---|---|---|
| Data and algorithms | `voxel-core`, `voxel-block`, `voxel-chunk`, `voxel-physics`, `voxel-mesh`, `voxel-inventory`, `voxel-worldgen`, `voxel-ysm` | IDs/clock/weather, block and content formats, chunk storage, collision and ray casts, meshing/AO, items/containers/recipes, procedural terrain and vegetation, YSM model/animation runtime |
| Content and network | `voxel-assets`, `voxel-protocol`, `voxel-net` | Content pack loading and rule assembly, versioned messages and chunk codecs, local transport and Quinn QUIC |
| Authoritative simulation | `voxel-world`, `voxel-server` | Chunk streaming/editing, fluids, furnaces, drops, entities and checkpoints; sessions, interaction validation, containers and dedicated server |
| Client presentation | `voxel-render`, `voxel-scene`, `voxel-player`, `voxel-avatar`, `voxel-audio`, `voxel-particles`, `voxel-ui` | Materials/lighting/water/post-processing, chunk meshes/sky/fog/weather/horizon/landmarks, input/physics/cameras/HUD/menus, player models, audio, particles and UI |
| Assembly and entry | `voxel-game` | Assembles plugins, owns connection lifecycle, prediction/interpolation and the in-process server; also the client executable |

Other directories:

- `assets/content/`: namespaced content pack (`assets/` holds models, textures and languages; `data/` holds blocks, items, recipes, tags and worldgen rules).
- `assets/shaders/`: all `.wesl` shaders and contract tests, compiled through Bevy's WESL pipeline.
- `assets/ysm/default/`: the built-in YSM player model.
- `tools/texgen/`: deterministic texture/model generator; rebuild textures and plant atlases with `python3 tools/texgen/texgen.py` instead of editing PNGs by hand.
- `docs/images/`: screenshots used by the README.
- `docs/superpowers/`: dated design specs and implementation plans; see [`docs/superpowers/README.md`](docs/superpowers/README.md) for each document's current, historical or superseded status.
- `scripts/`: development helper scripts (`setup-wesl.py`).

`voxel-server` does not depend on rendering, windowing, UI or audio crates; `voxel-world` can generate, edit, simulate fluids/containers and save without a GPU. The core rule is that client and server exchange the same messages at the same fixed step; the client predicts and presents, but never decides authoritative world state.

## Documentation

Current project facts live in this file, [README.md](README.md) (Chinese), the code, tests and default content pack:

- [`docs/images/`](docs/images): in-game screenshots.
- [`docs/superpowers/README.md`](docs/superpowers/README.md): status index marking every spec/plan as current, partially current, superseded, deprecated or historical.
- [`docs/superpowers/specs/`](docs/superpowers/specs) and [`docs/superpowers/plans/`](docs/superpowers/plans): design specs and plans; use the index to decide whether a document still governs current behavior.

## Development and verification

[Headless CI](.github/workflows/headless.yml) checks isolated crate features, workspace tests, WESL, the documentation index and Python tools on Linux. It regenerates textures and models twice and compares each run with the checked-in assets. GPU readback and stress tests remain opt-in.

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -Dwarnings
cargo test --workspace
ruff check tools/
python3 tools/check_docs_index.py
```

Run `cargo test --locked -p voxel-world --test simulation` to check chests, connection propagation, furnaces and saves.

### Terrain statistics and client/server regression

The [revision 14 baseline](crates/voxel-world/tests/worldgen_stats/baseline.txt) covers eight fixed seeds. Run these commands from the repository root. The second command replays just one recorded seed.

```sh
cargo test --locked -p voxel-world --test worldgen_stats -- --nocapture
VOXEL_WORLDGEN_SEED=20261128 cargo test --locked -p voxel-world --test worldgen_stats -- --nocapture
cargo test --locked -p voxel-scene --test worldgen_content regional_generation_reproduces_the_reference_chunks -- --nocapture
```

The regular survey samples a 17×17 biome grid at 32-block intervals around spawn. It counts resources in the surrounding 3×3×3 chunks and in chunk layer zero beneath the same footprint, counting overlapping chunks once. It reports logs, raw rock, gravel, ore, nuggets, loose rocks and five blocks that no longer generate naturally, including zero counts. Nearest distances use three-dimensional Manhattan distance within the sample. The digest encodes full block state names and underwater overlays in order of first appearance. Renumbering unrelated blocks leaves it unchanged.

The [scene regression](crates/voxel-scene/tests/worldgen_content.rs) generates four surface chunks for seed `20261128` independently on the client and headless server. It compares full state names and overlays cell by cell, rebuilds the chunks concurrently in reverse order and checks the four revision 14 fingerprints. If a result changes, replay the seed, inspect the changed cells and confirm that both sides agree before updating the baseline.

These two [extended surveys](docs/superpowers/specs/2026-12-16-geology-and-ore-veins-design.md) run all eight seeds and are skipped by default. The first reports yields, host rocks and percentiles for entire veins centered in `[-1024, 1024)²`, keeping supplemental samples separate. The second searches within ±256 blocks of spawn on each horizontal axis. It reports both the straight-line distance to the nearest nugget and the fewest steps to a reachable nugget over dry ground.

```sh
cargo test --locked -p voxel-worldgen --release --lib vein_distribution -- --ignored --nocapture
cargo test --locked -p voxel-world --release --test worldgen_stats geology_walk_cost -- --ignored --nocapture
```

The [ruin tests](crates/voxel-worldgen/tests/regional/ruins.rs) cover placement, support and seams across all ten layouts. The [specification](docs/superpowers/specs/2026-12-15-dismantlable-ruins-design.md) lists replay coordinates and counts by layout. Run `cargo test --locked --release -p voxel-worldgen --test regional ruins:: -- --ignored --nocapture` to repeat the eight 4096×4096-block surveys and verify regeneration after cache eviction.

### Other focused checks and benchmarks

```sh
# World generation (regions, seams, biomes, erosion conservation)
cargo test -p voxel-worldgen

# Multiplayer: two clients, authoritative actions, prediction replay, stress
cargo test -p voxel-game --test multiplayer
cargo test -p voxel-server --test multiplayer

# Multiplayer wildlife, natural habitats and the extended load test
cargo test -p voxel-game --test multiplayer wildlife
cargo test -p voxel-world --lib natural_habitats -- --nocapture
cargo test --release -p voxel-server --test multiplayer measured_wildlife -- --ignored --test-threads=1 --nocapture

# Pickup arbitration, minimap frame cost and offscreen HUD readback (the last requires a GPU)
cargo test --release -p voxel-server --lib pickup_arbitration_pressure -- --ignored --nocapture
cargo test --release -p voxel-player --test minimap minimap_frame_cost -- --ignored --nocapture
cargo test -p voxel-player --test hud_gpu -- --ignored --nocapture

# Headless stress test with 16 anchors teleporting simultaneously
cargo test --release -p voxel-world --test streaming_pressure -- --ignored --nocapture

# Generation and meshing benchmarks
cargo bench --locked -p voxel-worldgen --bench worldgen
cargo bench -p voxel-mesh --bench mesh
```

### Re-capturing screenshots

```sh
# Default landscape route
cargo run --release -p voxel-game --example landscapes -- target/landscapes

# Distant weather route (same-camera clear/storm, distant rainfall, natural horizon)
cargo run --release -p voxel-game --example landscapes -- \
  target/landscapes/distant-weather \
  crates/voxel-game/examples/landscapes/distant-weather.json

# Distant player landmark: build a tower, shoot day/night far views, extinguish and demolish
cargo run --release -p voxel-game --example landmarks -- target/horizon/tower
```

Windowed examples/tests that need no user interaction must run in an isolated virtual Wayland session as described in `AGENTS.md`, never on the active desktop. Before changing the content pack or terrain rules, check `assets/content/data/horizon/worldgen/settings.json`, `crates/voxel-worldgen/src/regional/` and the version table above; bumping `TERRAIN_REVISION` requires a new world.

## Versions and compatibility

These version numbers are taken from the code constants and document this snapshot; when changing the related formats or constants, update both READMEs and the “当前基线” block in [`docs/superpowers/README.md`](docs/superpowers/README.md):

| Item | Current value | Defined in | On mismatch |
|---|---:|---|---|
| Save format `Level::VERSION` | 8 | `crates/voxel-world/src/save/level.rs` | Refuses to open without migrating or deleting files |
| Terrain rules `TERRAIN_REVISION` | 14 | `crates/voxel-worldgen/src/lib.rs` | Refuses to open. Requires a new world or matching pack and generator |
| Network protocol `PROTOCOL_VERSION` | 21 | `crates/voxel-protocol/src/lib.rs` | Handshake/frame decode rejects; update client and server together |

**Revision 14 shrinks the world to Y 0–1023.** Natural terrain, trees and ruins stay within Y 0–511, and everything above is reserved for building. Sea level is 128 and the highest peaks reach about 390. Caves, strata and ore windows are shallower; see the [compact world height spec](docs/superpowers/specs/2026-12-18-compact-world-height-design.md). Format 8 and protocol 21 assume the new chunk layer range. Since format 7, each checkpoint includes a complete region inventory alongside animal positions, feeding cooldowns and player inventories. The game leaves older saves untouched. It refuses to open any world with a save format below 8 or a terrain revision below 14. Start a new world. Never edit the format or revision number to bypass these checks.

Loading a chunk uses edits in memory first, then edits on disk. Only unedited slices regenerate from the seed. The server retries failed reads of indexed edits to preserve mined areas and buildings.

Protocol 21 assumes chunk layers 0–32 on both peers. The feeding, animal visibility and pose updates added in protocol 20 are unchanged. Both peers must use the same food tags. Omitting `tags/item/animal_food/<species>.json` disables that species in a custom pack and prevents opening saves that contain it. The handshake digest still includes the terrain revision and active ruin layouts. Custom packs may omit `ruins` to disable sites. Enabled packs must supply `cottage` and `bridgehead`; the other eight layouts are optional.

Protocol 19 sends `PickupReceipt` only to the collector. Aquatic plants still use `SetOverlay` from protocol 18. The minimap uses replicated near terrain and animal positions. Natural trunks retain `*_log[axis=natural]`, while logs in ruins use ordinary placed axes.

Even with matching protocol versions, the handshake checks the terrain revision, block and item mappings, tags, recipes, fuels and active generation settings. Differences in ore salts, permitted host rocks or density prevent a connection. Array order can change the digest. Translations, texture pixels, the seed, biome colors and JSON object key order have no effect.

## Current limitations and known issues

**Gameplay**
- No health, hunger, damage, death, respawn or downed/rescue loop; `voxel-ysm` Molang queries such as `q.health`/`q.food_level` currently return full-value placeholders.
- All three species are non-hostile. They cannot be killed, bred, tamed or ridden and never drop items. There are no monsters, villagers, quests, trading or combat.
- No chat, parties, friends, player trading, full-world map, waypoints or shared markers. The minimap does not mark other players, drops or ore deposits.
- No claims, permission roles or block protection; every connected player has full build/break access.
- No recipe discovery, skill trees, farming, cooking or dedicated tool actions; tools mainly gate harvesting and affect speed and durability.

**Multiplayer and operations**
- `PlayerId` is generated locally by the client and declared directly in `Hello`; the server does not verify ownership. Treat `PlayerId` as the credential for saves and items, suitable only for trusted friends.
- QUIC uses an ephemeral self-signed certificate and clients accept any server certificate: traffic is encrypted but the server is not authenticated.
- The dedicated server has no config file, allowlist, bans, kick, admin commands or console. `max_players` is currently the code default of 16 and is not exposed as a CLI flag.
- The server accepts only identical protocol and gameplay digests: no compatibility window or save migration.
- No HTTP health endpoint or Prometheus metrics; troubleshooting relies on logs and F3.

**Delivery and platforms**
- No license file or release packaging scripts yet.
- Default asset paths for the client and dedicated server point at the source tree's `assets/` at compile time; copying the binaries elsewhere will not find content. Distribution needs configurable/executable-relative paths.
- UI and built-in content ship only Simplified Chinese and English, without translation coverage checks or plural/placeholder support.
- Development and verification currently target Linux; other platforms may compile and run but have no support matrix or prebuilt packages.

**Known behavior and trade-offs**
- Distant terrain only generates natural surface and crowns from the seed and does not read player digging; player builds appear only as above-ground landmark silhouettes and lights, with no underground structures, dug-out areas or missing natural-tree gaps. Landmark lights do not feed local lighting or shadows. Natural ruins appear only in near terrain and add no distant landmark or map marker.
- World generation uses a bounded local solve: a region rebuilds independently, but upstream drainage covers only a limited distance, so rivers are not guaranteed to reach the sea.
- Shadows, reflections, clouds and the horizon use real-time approximations; for example, terrain beyond 9 chunks leaves cascaded shadows and falls back to heightmap occlusion, and lower quality presets disable some effects.
