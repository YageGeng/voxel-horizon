//! Sparse placement properties extend only the species that use them. The old
//! unqualified states keep their natural pose and their original save names.

use crate::{BlockDef, BlockId, BlockRegistry, Face};
use glam::Vec3;
use serde::Deserialize;

/// Authored local front for a furnishing, or a south-facing model with a wall plate.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum SpriteFacing {
    North,
    South,
    Wall,
}

/// A placed state can lock a season or a direction, never a biome or a specimen.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PlacedForm {
    Facing(Face, SpriteFacing),
    Season(bool),
}

impl PlacedForm {
    /// Stable suffix for exact save, network and property lookups.
    pub(crate) fn property(self) -> (&'static str, &'static str) {
        match self {
            Self::Facing(face, _) => ("facing", face.name()),
            Self::Season(snow) => {
                ("season", if snow { "snow" } else { "normal" })
            },
        }
    }

    /// Clockwise turns relative to the local front. Wall plates start against -Z.
    pub(crate) fn rotation(self) -> Option<u16> {
        let Self::Facing(face, style) = self else {
            return None;
        };
        let target = Face::HORIZONTAL.iter().position(|&dir| dir == face)?;
        let local = if style == SpriteFacing::North { 0 } else { 2 };
        Some(((target + 4 - local) % 4) as u16 * 90)
    }
}

impl Face {
    /// Horizontal view direction with Z winning exact diagonal ties.
    #[must_use]
    pub fn horizontal(look: Vec3) -> Self {
        if look.x.abs() > look.z.abs() {
            if look.x > 0.0 { Self::East } else { Self::West }
        } else if look.z > 0.0 {
            Self::South
        } else {
            Self::North
        }
    }

    /// Property spelling shared by placement and serialized state names.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Up => "up",
            Self::Down => "down",
            Self::North => "north",
            Self::East => "east",
            Self::South => "south",
            Self::West => "west",
        }
    }
}

impl BlockDef {
    /// Translate an appended form back to its original mixed-radix state offset.
    pub(crate) fn state_parts(
        &self,
        offset: usize,
    ) -> (usize, Option<PlacedForm>) {
        let base_count = usize::from(self.state_count) - self.forms.len();
        offset
            .checked_sub(base_count)
            .and_then(|i| self.forms.get(i))
            .map_or((offset, None), |&(base, form)| (base, Some(form)))
    }

    /// Resolve one supported property of this species without expanding the other species.
    pub(crate) fn form_state(
        &self,
        base: usize,
        key: &str,
        value: &str,
    ) -> Option<BlockId> {
        let start = self.forms.partition_point(|(offset, _)| *offset < base);
        let i = self
            .forms
            .get(start..)?
            .iter()
            .take_while(|(offset, _)| *offset == base)
            .position(|(_, form)| form.property() == (key, value))?;
        let offset =
            usize::from(self.state_count) - self.forms.len() + start + i;
        Some(BlockId(
            self.first_state
                .0
                .checked_add(u16::try_from(offset).ok()?)?,
        ))
    }
}

impl BlockRegistry {
    /// Look up the local placement form without decoding strings during support checks.
    pub(crate) fn form(&self, id: BlockId) -> Option<PlacedForm> {
        let def = self.block_of(id);
        def.state_parts(usize::from(id.0.checked_sub(def.first_state.0)?))
            .1
    }

    /// Rotation and explicit summer poses share the unqualified species' item.
    #[must_use]
    pub fn item_source(&self, id: BlockId) -> BlockId {
        let def = self.block_of(id);
        let (offset, form) = def
            .state_parts(usize::from(id.0.saturating_sub(def.first_state.0)));
        match form {
            Some(PlacedForm::Facing(..) | PlacedForm::Season(false)) => {
                BlockId(def.first_state.0 + offset as u16)
            },
            _ => id,
        }
    }

    /// Resolve a natural plant's appearance while its original supporting cell still exists.
    #[must_use]
    pub fn harvest_state(
        &self,
        id: BlockId,
        on_snow: impl FnOnce() -> bool,
    ) -> BlockId {
        if self
            .state(id)
            .plant
            .is_some_and(|plant| plant.snow.is_some())
            && on_snow()
        {
            self.with_property(id, "season", "snow").unwrap_or(id)
        } else {
            id
        }
    }

    /// Apply this click's orientation to an item identity. A slab's split is
    /// measured in the hit cell, so negative world heights follow the same rule.
    #[must_use]
    pub fn place_from(
        &self,
        mut id: BlockId,
        face: Face,
        horizontal: Vec3,
        hit_y: f32,
    ) -> BlockId {
        if self.form(id) == Some(PlacedForm::Season(true)) {
            return id;
        }
        if let Some(normal) = self.with_property(id, "season", "normal") {
            return normal;
        }
        let axis = match face {
            Face::Up | Face::Down => "y",
            Face::North | Face::South => "z",
            Face::East | Face::West => "x",
        };
        let top = face == Face::Down || (face != Face::Up && hit_y > 0.5);
        let facing = Face::horizontal(-horizontal);
        if let Some(oriented) = self.with_property(id, "facing", facing.name())
        {
            // The unqualified legacy wall model still stands on a valid floor.
            if matches!(
                self.form(oriented),
                Some(PlacedForm::Facing(_, SpriteFacing::Wall))
            ) {
                return self
                    .with_property(id, "facing", face.name())
                    .unwrap_or(id);
            }
            id = oriented;
        }
        for (key, value) in
            [("axis", axis), ("half", if top { "top" } else { "bottom" })]
        {
            id = self.with_property(id, key, value).unwrap_or(id);
        }
        self.orient_by_look(id, horizontal)
    }
}
