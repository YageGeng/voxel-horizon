//! Cross-check the shipped terrain plant atlas with the pack, including every LOD.
use bevy::{
    asset::RenderAssetUsages,
    image::{CompressedImageFormats, Image, ImageSampler, ImageType},
};
use std::{collections::BTreeSet, path::Path};
use voxel_assets::{BlockTextures, ContentRules};
use voxel_block::{BlockId, Face, plant::layout};

/// A diagonal contact disappears at some viewing angles. Follow shared faces
/// upwards from every rooted stem so floating petals fail before GPU upload.
fn rooted(cells: &[[u8; 4]], side: usize, hanging: bool) -> bool {
    let plane = side * side;
    let mut occupied: Vec<_> = cells.iter().map(|p| p[3] != 0).collect();
    let first = if hanging { cells.len() - plane } else { 0 };
    let mut stack = (first..first + plane).collect::<Vec<_>>();
    while let Some(i) = stack.pop() {
        if !std::mem::take(occupied.get_mut(i).expect("grid neighbor")) {
            continue;
        }
        for (stride, axis) in [(1, i % side), (side, i / side % side)] {
            if axis > 0 {
                stack.push(i - stride);
            }
            if axis + 1 < side {
                stack.push(i + stride);
            }
        }
        if i >= plane {
            stack.push(i - plane);
        }
        if i + plane < cells.len() {
            stack.push(i + plane);
        }
    }
    !occupied.contains(&true)
}

/// A single packed XZY volume shared by the material and its prepass.
struct Grid<'a> {
    cells: &'a [[u8; 4]],
    side: usize,
}

impl Grid<'_> {
    /// A skip must contain its origin, stay in the grid, and never pass
    /// through an opaque cell. Several skip boxes can overlap.
    fn check_skips(&self) {
        let plane = self.side * self.side;
        let size = [self.side, self.cells.len() / plane, self.side];
        let mut seen = BTreeSet::new();
        for (i, &[x, y, z, alpha]) in self.cells.iter().enumerate() {
            if alpha != 0 {
                continue;
            }
            let pos = [i % self.side, i / plane, i / self.side % self.side];
            let packed = [x, y, z];
            let lo = packed.map(|n| usize::from(n & 15));
            let hi = packed.map(|n| usize::from(n >> 4));
            for ((a, b), (p, max)) in
                lo.into_iter().zip(hi).zip(pos.into_iter().zip(size))
            {
                assert!(
                    (a..b).contains(&p) && b <= max,
                    "{pos:?} in {lo:?}..{hi:?}"
                );
            }
            if !seen.insert(packed) {
                continue;
            }
            for y in lo[1]..hi[1] {
                for z in lo[2]..hi[2] {
                    let base = plane * y + self.side * z;
                    let run = self
                        .cells
                        .get(base + lo[0]..base + hi[0])
                        .expect("in bounds");
                    assert!(
                        run.iter().all(|p| p[3] == 0),
                        "skip crosses a plant"
                    );
                }
            }
        }
    }

    /// Recover XYZ extents independently of the generator and the shader.
    fn bounds(&self) -> [usize; 6] {
        let mut lo = [usize::MAX; 3];
        let mut hi = [0; 3];
        for (i, cell) in self.cells.iter().enumerate() {
            if cell[3] == 0 {
                continue;
            }
            let point = [
                i % self.side,
                i / (self.side * self.side),
                i / self.side % self.side,
            ];
            for ((low, high), coord) in lo.iter_mut().zip(&mut hi).zip(point) {
                *low = (*low).min(coord);
                *high = (*high).max(coord + 1);
            }
        }
        [lo[0], lo[1], lo[2], hi[0], hi[1], hi[2]]
    }

    /// Project the occupied columns at the physical scale drawn by the GPU.
    fn coverage(&self, scale: u8) -> f32 {
        let plane = self.side * self.side;
        let filled = (0..plane)
            .filter(|&i| {
                self.cells.iter().skip(i).step_by(plane).any(|p| p[3] != 0)
            })
            .count();
        let ratio = f32::from(scale) / f32::from(layout::SCALE_ONE);
        filled as f32 / plane as f32 * ratio * ratio
    }

    /// Check distinct leaves and petal pixels before the coarsest levels merge them.
    fn check_silhouette(&self, name: &str, snowy: bool) {
        assert!(
            self.coverage(layout::SCALE_ONE) * (self.side * self.side) as f32
                >= 8.,
            "flat {name}"
        );
        if matches!(
            name,
            "WhiteFlower"
                | "PinkFlower"
                | "RedFlower"
                | "BlueFlower"
                | "YellowFlower"
        ) {
            assert!(
                self.cells.iter().any(|[r, g, b, a]| *a > 0
                    && (snowy || *a < 255)
                    && g > r
                    && g > b),
                "{name} foliage"
            );
            assert!(
                self.cells
                    .iter()
                    .any(|[r, g, b, a]| *a == 255 && (r >= g || b > g)),
                "{name} petals"
            );
        }
    }
}

/// Physical attachment rules resolved from the shipped block, independent of sprite names.
#[derive(Clone, Copy)]
enum Mount {
    Floor,
    Ceiling,
    Chain,
}

/// Verify all levels of a model and return its physical height in model cells.
fn check_model(
    name: &str,
    row: usize,
    pixels: &[[u8; 4]],
    shape: [u8; 6],
    snowy: bool,
    mount: Mount,
) -> usize {
    let mut end = 2 * layout::SIDES.len();
    let mut near = 0.;
    let original = usize::from(pixels.first().expect("header")[3]);
    assert!((1..=layout::HEIGHT).contains(&original));
    if name == "Reed" {
        assert!(
            original as f32 > layout::UNITS,
            "reed {row} below the water surface"
        );
    }
    for (lod, expected) in layout::SIDES.into_iter().enumerate() {
        let [side, height, offset, extent] =
            pixels.get(lod).expect("level header").map(usize::from);
        assert_eq!(side, expected);
        assert_eq!(extent, original);
        assert!((1..=original).contains(&height));
        let start = offset * layout::ALIGN;
        assert!(end <= start);
        end = start + side * side * height;
        let cells = pixels.get(start..end).expect("grid fits a row");
        let grid = Grid { cells, side };
        assert!(cells.iter().any(|p| p[3] > 0));
        assert!(
            rooted(cells, side, !matches!(mount, Mount::Floor)),
            "{name} row {row} LOD {lod}"
        );
        // Every species declared in chain_sprites must join its next copy at each LOD.
        if matches!(mount, Mount::Chain) {
            assert!((original as f32 - layout::UNITS).abs() < f32::EPSILON);
            let top = cells
                .chunks_exact(side * side)
                .next_back()
                .expect("top plane");
            assert!(
                top.iter().zip(cells).any(|(a, b)| a[3] != 0 && b[3] != 0),
                "disconnected {name} row {row} LOD {lod}"
            );
        }
        let [low, high, scale, base] =
            *pixels.get(lod + layout::SIDES.len()).expect("bounds");
        let bounds = grid.bounds();
        assert_eq!(
            bounds,
            [low & 15, base, low >> 4, high & 15, height as u8, high >> 4]
                .map(usize::from)
        );
        grid.check_skips();
        let area = grid.coverage(scale);
        if lod == 0 {
            assert_eq!(
                bounds,
                shape.map(usize::from),
                "{name} selection row {row}"
            );
            assert_eq!(scale, layout::SCALE_ONE);
            grid.check_silhouette(name, snowy);
            if snowy {
                assert!(
                    grid.cells.iter().all(|pixel| matches!(pixel[3], 0 | 255)),
                    "{name} tinted frost"
                );
            }
            near = area;
        } else {
            assert!(
                (area / near - 1.).abs() < 0.015,
                "{name} row {row} LOD {lod}: {near} -> {area}"
            );
        }
    }
    original
}

/// Catch missing rows, a layout mismatch, collapsed grass heights or missing petal colors.
#[test]
fn every_plant_has_a_bounded_colored_volume_at_every_distance() {
    let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
    let rules = ContentRules::load_dir(&assets.join("content")).unwrap();
    let reg = &rules.blocks.0;
    let block = reg.block(reg.block_by_name("veloren_flora").unwrap());
    let bytes = std::fs::read(assets.join(BlockTextures::PLANT_ATLAS))
        .expect("generated plant atlas");
    let image = Image::from_buffer(
        &bytes,
        ImageType::Extension("png"),
        CompressedImageFormats::empty(),
        false,
        ImageSampler::nearest(),
        RenderAssetUsages::MAIN_WORLD,
    )
    .unwrap();
    let width = image.width() as usize;
    assert_eq!(width, layout::WIDTH);
    let shapes: Vec<_> = reg.plant_shapes().collect();
    assert_eq!(shapes.len(), image.height() as usize);
    let data = image.data.as_ref().unwrap().as_chunks::<4>().0;
    let mut rows = BTreeSet::new();
    let mut heights = [Vec::new(), Vec::new(), Vec::new()];
    // Only natural species own atlas ranges. Placed summer/winter forms must
    // reuse exactly one of those ranges and never introduce another row.
    let sprites = block.sprite_variants().unwrap().iter().enumerate().map(
        |(offset, name)| {
            let id = BlockId(block.first_state.0 + offset as u16);
            assert_eq!(reg.property(id, "source_sprite"), Some(name.as_str()));
            if let Some(plant) = reg.state(id).plant
                && let Some(snow) = plant.snow
            {
                for (season, range) in
                    [("normal", plant.normal), ("snow", snow)]
                {
                    let placed =
                        reg.with_property(id, "season", season).unwrap();
                    let model = reg.state(placed).plant.unwrap();
                    assert_eq!(model.normal, range);
                    assert!(model.snow.is_none());
                }
            }
            (name.as_str(), id)
        },
    );
    let meadow =
        ["meadow_clover", "meadow_yarrow", "meadow_tussock"].map(|name| {
            (name, reg.default_state(reg.block_by_name(name).unwrap()))
        });
    for (name, id) in sprites.chain(meadow) {
        let state = reg.state(id);
        if name.contains("Grass")
            || name.ends_with("Flower")
            || name.starts_with("Seaweed")
            || name.ends_with("Kelp")
            || matches!(
                name,
                "Reed"
                    | "SporeReed"
                    | "SavannaBush"
                    | "Seagrass"
                    | "SeaGrapes"
                    | "WavyAlgae"
                    | "Bamboo"
            )
        {
            assert!(state.plant.is_some(), "{name}");
        }
        let Some(plant) = state.plant else { continue };
        // Ceiling species hang from the underside of their holder and root at the top.
        let mount = match reg.support(id) {
            Some((Face::Up, _)) if reg.is_supported(id, |_| Some(id)) => {
                Mount::Chain
            },
            Some((Face::Up, _)) => Mount::Ceiling,
            _ => Mount::Floor,
        };
        for (snowy, set) in [(false, Some(plant.normal)), (true, plant.snow)] {
            let Some(set) = set else { continue };
            for row in set.rows() {
                assert!(rows.insert(row), "{name} reused atlas row {row}");
                let pixels = &data[row * width..(row + 1) * width];
                let original =
                    check_model(name, row, pixels, shapes[row], snowy, mount);
                if !snowy
                    && let Some(j) = ["ShortGrass", "MediumGrass", "LongGrass"]
                        .iter()
                        .position(|&s| s == name)
                {
                    heights[j].push(original);
                }
            }
        }
    }
    assert_eq!(rows.len(), image.height() as usize);
    let means =
        heights.map(|h| h.iter().sum::<usize>() as f32 / h.len() as f32);
    assert!(means[0] < means[1] && means[1] < means[2], "{means:?}");
}
