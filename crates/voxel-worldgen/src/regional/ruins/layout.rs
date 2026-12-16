//! Validate the closed material alphabet once and bake both possible beam axes.
use super::{BRIDGE_RADIUS, HEIGHT, MAX_WRITES, RUIN_RADIUS, Ruins};
use crate::{RuinKind, RuinLayouts, WorldgenError};
use glam::I64Vec2;
use typed_builder::TypedBuilder;
use voxel_block::{
    Aabb, BlockId, BlockRegistry, Face, SupportType, ViewMedium,
};

/// All cells, including holes, participate in the terrain survey.
#[derive(TypedBuilder)]
pub(super) struct Layout {
    pub kind: RuinKind,
    pub radius: i64,
    pub height: i32,
    pub stacks: Box<[Stack]>,
}

impl RuinKind {
    /// Share the canonical pack name with the decoder and pin each plan's probe bounds.
    /// Pack editors use the same name, horizontal radius and layer count as generation.
    pub fn shape(self) -> (&'static str, i64, usize) {
        match self {
            Self::Cottage => ("cottage", 3, 3),
            Self::Bridgehead => ("bridgehead", BRIDGE_RADIUS, 3),
            Self::Watchtower => ("watchtower", 4, 7),
            Self::Longhouse => ("longhouse", 5, 6),
            Self::Enclosure => ("enclosure", 4, 3),
            Self::Well => ("well", 3, 5),
            Self::Gateway => ("gateway", 4, 6),
            Self::StandingStones => ("standing_stones", 4, 5),
            Self::Terrace => ("terrace", 4, 4),
            Self::Chimney => ("chimney", 3, 7),
        }
    }
}

/// Keep construction roles until the site knows its slope, shade and rotation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Cell {
    Empty,
    // An opening can carry a checked lintel above it, without clearing any air or soil.
    Opening,
    Wall,
    Cobble,
    Rubble,
    Plant,
    Vine,
    Plank,
    Deck,
    Stump,
    Beam,
}

impl TryFrom<u8> for Cell {
    type Error = char;

    /// Decode only construction roles so pack data cannot request arbitrary blocks.
    fn try_from(symbol: u8) -> Result<Self, Self::Error> {
        Ok(match symbol {
            b'.' => Self::Empty,
            b'A' => Self::Opening,
            b'W' => Self::Wall,
            b'C' => Self::Cobble,
            b'R' => Self::Rubble,
            b'G' => Self::Plant,
            b'V' => Self::Vine,
            b'P' => Self::Plank,
            b'D' => Self::Deck,
            b'L' => Self::Stump,
            b'Z' => Self::Beam,
            _ => return Err(char::from(symbol)),
        })
    }
}

/// Each stack has one vertical reference, even where earth covers the first course.
pub(super) struct Stack {
    pub offset: I64Vec2,
    pub layers: [Cell; HEIGHT],
    // The continuous wall from ground level governs both pier support and weathering.
    pier_height: u8,
}

/// A compact per-state lookup keeps water and non-replaceable scatter out of the site.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Clearance {
    Support,
    Replaceable,
    Blocked,
}

impl From<(&BlockRegistry, BlockId)> for Clearance {
    /// Ordinary placement also accepts water for waterlogging. Ruins never do.
    fn from((blocks, id): (&BlockRegistry, BlockId)) -> Self {
        let state = blocks.state(id);
        if state.fluid.is_some()
            || blocks.block_of(id).view_medium != ViewMedium::Air
        {
            Self::Blocked
        } else if !state.solid && blocks.placement_target(id) {
            Self::Replaceable
        } else if state.solid && state.collision == [Aabb::FULL] {
            Self::Support
        } else {
            Self::Blocked
        }
    }
}

impl TryFrom<(&RuinLayouts, &BlockRegistry)> for Ruins {
    type Error = WorldgenError;

    /// Bind only ordinary building blocks and optionally supported ground cover.
    fn try_from(
        (plans, blocks): (&RuinLayouts, &BlockRegistry),
    ) -> Result<Self, Self::Error> {
        // Keep interactive or luminous replacements out of both the walls and their plants.
        let plain = |id| {
            blocks.state(id).fluid.is_none()
                && blocks.block_of(id).view_medium == ViewMedium::Air
                && !blocks.is_chest(id)
                && !blocks.is_furnace(id)
                && !blocks.is_crafting_table(id)
                && !blocks.has_connections(id)
                && blocks.toggled(id).is_none()
                && blocks.emissions().level(id) == 0
        };
        let bind = |symbol: char, name: &str| {
            blocks
                .state_by_name(name)
                .filter(|&id| {
                    let state = blocks.state(id);
                    plain(id)
                        && state.solid
                        // Full collision also guarantees a sturdy underside for hanging vines.
                        && state.collision == [Aabb::FULL]
                        && state.selection == [Aabb::FULL]
                        && !blocks.needs_support(id)
                })
                .ok_or_else(|| WorldgenError::InvalidSettings {
                    details: format!(
                        "ruins material {symbol}: missing or invalid {name}"
                    ),
                })
        };
        let cobble = bind('C', "horizon:cobblestone")?;
        let plants = ["horizon:tall_grass", "horizon:fern"].map(|name| {
            blocks
                .state_by_name(name)
                .filter(|&id| {
                    plain(id)
                        && !blocks.state(id).solid
                        && blocks.support(id)
                            == Some((Face::Down, SupportType::Full))
                })
                .unwrap_or(BlockId::AIR)
        });
        let clearance = (0..blocks.state_count())
            .map(|index| Clearance::from((blocks, BlockId(index as u16))))
            .collect();
        // Two-plan packs retain their original selection. Additional layouts are opt-in.
        for kind in [RuinKind::Cottage, RuinKind::Bridgehead] {
            if !plans.contains_key(&kind) {
                return Err(WorldgenError::InvalidSettings {
                    details: format!("ruins: missing {}", kind.shape().0),
                });
            }
        }
        let layouts = plans
            .iter()
            .map(|(&kind, rows)| Ok((kind, Layout::compile(kind, rows)?)))
            .collect::<Result<_, WorldgenError>>()?;
        Ok(Self::builder()
            .layouts(layouts)
            .cobble(cobble)
            .mossy(bind('W', "horizon:mossy_cobblestone")?)
            .bricks(bind('W', "horizon:weathered_stone_bricks")?)
            .planks(bind('P', "horizon:oak_planks")?)
            .stump(bind('L', "horizon:oak_log[axis=y]")?)
            .beam([
                bind('Z', "horizon:oak_log[axis=z]")?,
                bind('Z', "horizon:oak_log[axis=x]")?,
            ])
            .plants(plants)
            .clearance(clearance)
            .build())
    }
}

impl Stack {
    /// Bind fixed feet and caps before drawing weathering for the remaining courses.
    pub(super) fn wall(
        &self,
        materials: &Ruins,
        course: usize,
        foot: bool,
        north: bool,
        draw: impl FnOnce(u64) -> u64,
    ) -> BlockId {
        // Channels 707 through 710 belong to mirroring, rubble, plants and layout selection.
        const WALL_CHANNELS: [u64; HEIGHT] =
            [704, 705, 706, 711, 712, 713, 714];
        if self.pier_height >= 3 {
            // The only exposed stone on a buried pier is its damp foot, even at the cap.
            if foot {
                return materials.mossy;
            }
            if course + 1 == usize::from(self.pier_height) {
                return materials.bricks;
            }
        }
        let damp = if foot { 62 } else { 12 };
        let chance = damp + if north { 22 } else { 0 };
        let channel = WALL_CHANNELS.get(course).expect("bounded wall course");
        if draw(*channel) % 100 < chance {
            materials.mossy
        } else {
            materials.bricks
        }
    }

    /// Return both pier distances so a stepped shoulder can require an adjacent pier.
    fn header_piers(
        &self,
        stacks: &[Self],
        course: usize,
        width: i64,
    ) -> Option<[i64; 2]> {
        use Cell::*;
        let material = self.layers.get(course)?;
        let axis = match material {
            Beam => I64Vec2::Y,
            Wall => I64Vec2::X,
            _ => return None,
        };
        let pier = |direction: I64Vec2| {
            for distance in 1..=width {
                let other = stacks
                    .iter()
                    .find(|s| s.offset == self.offset + distance * direction)?;
                let top = other.layers.get(course)?;
                if !matches!(top, Wall | Beam) {
                    return None;
                }
                // A beam may cap a pier, so only the courses below it must be stone.
                if usize::from(other.pier_height) >= course {
                    return Some(distance);
                }
                // A multi-bay gate or well must keep a continuous course of the same material.
                if top != material
                    || !matches!(other.layers.first(), Some(Opening | Vine))
                {
                    return None;
                }
            }
            None
        };
        let (a, b) = (pier(axis)?, pier(-axis)?);
        (a + b <= width + 1).then_some([a, b])
    }

    /// Validate the hanging links and spanning header before treating it as a solid base.
    fn opening_height(
        &self,
        stacks: &[Self],
        kind: RuinKind,
    ) -> Result<usize, (usize, &'static str)> {
        use Cell::*;
        let opening = self
            .layers
            .iter()
            .take_while(|c| matches!(c, Opening | Vine))
            .count();
        if opening == 0 {
            return Ok(0);
        }
        if opening < 2 {
            return Err((0, "opening must be at least two cells high"));
        }
        let (gap, above) = self.layers.split_at(opening);
        // At most two consecutive vines may hang immediately under the lintel.
        let vines = gap.iter().rev().take_while(|&&c| c == Vine).count();
        if vines > 2 {
            return Err((opening - 3, "vine chain exceeds two links"));
        }
        if let Some(y) = gap.iter().position(|&c| c == Vine)
            && y < opening - vines
        {
            return Err((y, "vine must hang directly below the header"));
        }
        let width = match (kind, above.first()) {
            (RuinKind::Gateway, Some(Wall)) | (RuinKind::Well, Some(Beam)) => 3,
            _ => 1,
        };
        // A continuous same-level header may span the center. Only stones
        // immediately beside a pier can hang below a higher gateway header.
        let shoulder = kind == RuinKind::Gateway
            && above.starts_with(&[Wall, Wall])
            && self
                .header_piers(stacks, opening + 1, width)
                .is_some_and(|ends| ends.contains(&1));
        if !shoulder && self.header_piers(stacks, opening, width).is_none() {
            // If the gap reaches the top, report its last real cell, never padding.
            let y = opening.min(kind.shape().2 - 1);
            return Err((y, "header must span two grounded piers"));
        }
        Ok(opening)
    }

    /// Locate the first unsupported course so pack errors point to the source layer.
    fn supported(
        &self,
        stacks: &[Self],
        kind: RuinKind,
    ) -> Result<(), (usize, &'static str)> {
        use Cell::*;
        let opening = self.opening_height(stacks, kind)?;
        for (y, &cell) in self.layers.iter().enumerate().skip(opening) {
            match cell {
                Empty => continue,
                Opening | Vine => {
                    return Err((y, "opening must start at ground level"));
                },
                Plant if y != 0 => {
                    return Err((y, "plant must be on the ground"));
                },
                // Only a level river deck may need an extra foundation block.
                Deck if y != 0 || kind != RuinKind::Bridgehead => {
                    return Err((y, "deck requires a bridgehead base"));
                },
                Stump if y > 1 => {
                    return Err((y, "stump must be on layer 0 or 1"));
                },
                _ => {},
            }
            // Loose stones and grass are optional and cannot carry another course.
            if y > opening
                && !matches!(
                    self.layers.get(y - 1),
                    Some(Wall | Cobble | Plank | Deck | Beam)
                )
            {
                return Err((y, "missing support directly below"));
            }
        }
        Ok(())
    }
}

impl Layout {
    /// Resolve the closed alphabet and reject suspended or over-budget layouts up front.
    fn compile(
        kind: RuinKind,
        rows: &[Vec<String>],
    ) -> Result<Self, WorldgenError> {
        let (role, radius, height) = kind.shape();
        let error = |reason: String| WorldgenError::InvalidSettings {
            details: format!("ruins.{role}: {reason}"),
        };
        let side =
            usize::try_from(2 * radius + 1).expect("positive plan width");
        // Reject an oversized role before zipping its rows into the fixed site buffers.
        if radius > RUIN_RADIUS
            || height > HEIGHT
            || rows.len() != height
            || rows.iter().any(|layer| {
                layer.len() != side
                    || layer
                        .iter()
                        .any(|line| line.len() != side || !line.is_ascii())
            })
        {
            return Err(error(format!(
                "expected {height} layers of {side} by {side} ASCII cells"
            )));
        }
        let mut stacks = Vec::with_capacity(side * side);
        let mut writes = 0;
        for v in 0..side {
            for u in 0..side {
                let mut layers = [Cell::Empty; HEIGHT];
                for (y, (layer, slot)) in
                    rows.iter().zip(&mut layers).enumerate()
                {
                    let symbol = *layer
                        .get(v)
                        .and_then(|row| row.as_bytes().get(u))
                        .expect("validated plan dimensions");
                    *slot = Cell::try_from(symbol).map_err(|bad| {
                        error(format!("unknown symbol {bad} at ({u},{y},{v})"))
                    })?;
                    // Reserve every optional cell, plus one footing under each level deck plank.
                    writes += usize::from(!matches!(
                        slot,
                        Cell::Empty | Cell::Opening
                    )) + usize::from(y == 0 && *slot == Cell::Deck);
                }
                let offset =
                    I64Vec2::new(u as i64, v as i64) - I64Vec2::splat(radius);
                // Count once per compiled stack, never once per exposed wall block.
                let pier_height = layers
                    .iter()
                    .take_while(|&&cell| cell == Cell::Wall)
                    .count() as u8;
                stacks.push(Stack {
                    offset,
                    layers,
                    pier_height,
                });
            }
        }
        for stack in &stacks {
            // Match the zero-based (column, layer, row) used by symbol errors.
            stack.supported(&stacks, kind).map_err(|(y, reason)| {
                let [u, v] = (stack.offset + I64Vec2::splat(radius)).to_array();
                error(format!("unsupported cell at ({u},{y},{v}): {reason}"))
            })?;
        }
        if !(1..=MAX_WRITES).contains(&writes) {
            return Err(error(format!(
                "expected 1..={MAX_WRITES} cells including potential foundations"
            )));
        }
        // Probe corners and center first so large slopes fail before a full survey.
        stacks.sort_by_key(|s| {
            let distance = s.offset.abs();
            (distance.min_element() != radius, distance.max_element())
        });
        Ok(Self::builder()
            .kind(kind)
            .radius(radius)
            .height(height as i32)
            .stacks(stacks.into_boxed_slice())
            .build())
    }
}
