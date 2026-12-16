//! Validate the closed material alphabet once and bake both possible beam axes.
use super::{HEIGHT, RUIN_RADIUS, Ruins};
use crate::{RuinLayouts, WorldgenError};
use glam::{I64Vec2, Vec3};
use voxel_block::{Aabb, BlockId, BlockRegistry, ViewMedium};

/// All cells, including holes, participate in the terrain survey.
pub(super) struct Layout {
    pub radius: i64,
    pub stacks: Box<[Stack]>,
}

/// The two IDs select a front along Z or X without touching the registry at runtime.
pub(super) struct Stack {
    pub offset: I64Vec2,
    pub layers: [[BlockId; 2]; HEIGHT],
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

    /// Require ordinary, mineable blocks of the expected shape, even in a custom pack.
    fn try_from(
        (plans, blocks): (&RuinLayouts, &BlockRegistry),
    ) -> Result<Self, Self::Error> {
        let bind = |symbol: char, name: &str, shape: Aabb| {
            blocks
                .state_by_name(name)
                .filter(|&id| {
                    let state = blocks.state(id);
                    state.solid
                        && state.collision == [shape]
                        && state.selection == [shape]
                        && state.fluid.is_none()
                        && blocks.block_of(id).view_medium == ViewMedium::Air
                        && !blocks.is_chest(id)
                        && !blocks.is_furnace(id)
                        && !blocks.is_crafting_table(id)
                        && !blocks.needs_support(id)
                        && !blocks.has_connections(id)
                        && blocks.toggled(id).is_none()
                        && blocks.emissions().level(id) == 0
                })
                .ok_or_else(|| WorldgenError::InvalidSettings {
                    details: format!(
                        "ruins material {symbol}: missing or invalid {name}"
                    ),
                })
        };
        let cobble = bind('C', "horizon:cobblestone", Aabb::FULL)?;
        let slab = bind(
            'S',
            "horizon:stone_slab[half=bottom]",
            Aabb {
                min: Vec3::ZERO,
                max: Vec3::new(1., 0.5, 1.),
            },
        )?;
        let planks = bind('P', "horizon:oak_planks", Aabb::FULL)?;
        let post = bind('L', "horizon:oak_log[axis=y]", Aabb::FULL)?;
        let beam = [
            bind('Z', "horizon:oak_log[axis=z]", Aabb::FULL)?,
            bind('Z', "horizon:oak_log[axis=x]", Aabb::FULL)?,
        ];
        let material = |symbol| match symbol {
            b'.' => Some([BlockId::AIR; 2]),
            b'C' => Some([cobble; 2]),
            b'S' => Some([slab; 2]),
            b'P' => Some([planks; 2]),
            b'L' => Some([post; 2]),
            b'Z' => Some(beam),
            _ => None,
        };
        let clearance = (0..blocks.state_count())
            .map(|index| Clearance::from((blocks, BlockId(index as u16))))
            .collect();
        Ok(Self::builder()
            .cottage(Layout::compile(
                "cottage",
                &plans.cottage,
                RUIN_RADIUS,
                material,
            )?)
            .bridgehead(Layout::compile(
                "bridgehead",
                &plans.bridgehead,
                2,
                material,
            )?)
            .cobble(cobble)
            .clearance(clearance)
            .build())
    }
}

impl Layout {
    /// Reject floating upper cells and slabs under another course before baking the stacks.
    fn compile(
        role: &str,
        rows: &[Vec<String>],
        radius: i64,
        material: impl Fn(u8) -> Option<[BlockId; 2]>,
    ) -> Result<Self, WorldgenError> {
        let error = |reason: String| WorldgenError::InvalidSettings {
            details: format!("ruins.{role}: {reason}"),
        };
        let side =
            usize::try_from(2 * radius + 1).expect("positive plan width");
        if rows.len() != HEIGHT
            || rows.iter().any(|layer| {
                layer.len() != side
                    || layer
                        .iter()
                        .any(|line| line.len() != side || !line.is_ascii())
            })
        {
            return Err(error(format!(
                "expected {HEIGHT} layers of {side} by {side} ASCII cells"
            )));
        }
        let mut stacks = Vec::with_capacity(side * side);
        let mut writes = 0;
        for v in 0..side {
            for u in 0..side {
                let mut layers = [[BlockId::AIR; 2]; HEIGHT];
                let mut supported = true;
                for (y, (layer, slot)) in
                    rows.iter().zip(&mut layers).enumerate()
                {
                    let symbol = *layer
                        .get(v)
                        .and_then(|row| row.as_bytes().get(u))
                        .expect("validated plan dimensions");
                    *slot = material(symbol).ok_or_else(|| {
                        error(format!(
                            "unknown symbol {} at ({u},{y},{v})",
                            char::from(symbol)
                        ))
                    })?;
                    if symbol != b'.' {
                        if !supported {
                            return Err(error(format!(
                                "unsupported cell at ({u},{y},{v})"
                            )));
                        }
                        // A bottom cell can require one extra cobblestone on a slope.
                        writes += 1 + usize::from(y == 0);
                    }
                    supported = !matches!(symbol, b'.' | b'S');
                }
                let offset =
                    I64Vec2::new(u as i64, v as i64) - I64Vec2::splat(radius);
                stacks.push(Stack { offset, layers });
            }
        }
        if !(1..=77).contains(&writes) {
            return Err(error(
                "expected 1..=77 cells including potential foundations".into(),
            ));
        }
        // Probe corners and center first so large slopes fail before a full survey.
        stacks.sort_by_key(|s| {
            let distance = s.offset.abs();
            (distance.min_element() != radius, distance.max_element())
        });
        Ok(Self {
            radius,
            stacks: stacks.into_boxed_slice(),
        })
    }
}
