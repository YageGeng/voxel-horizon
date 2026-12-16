//! The same visible, interpolated torso drives click routing and the transient crosshair hint.

use super::*;
use typed_builder::TypedBuilder;
use voxel_assets::{AnimalFoods, Translations};
use voxel_core::{AnimalAction, AnimalKind, GameState};
use voxel_ui::{
    GameSettings,
    theme::{TEXT_ON_DARK, TEXT_SHADOW},
};
use voxel_world::Animal;

/// Session-local selection metadata. A hidden or not-yet-installed body cannot win a click.
#[derive(Component, Clone, Copy, Debug, Eq, PartialEq)]
pub struct AnimalTarget {
    pub id: u64,
    pub kind: AnimalKind,
    pub full: bool,
}

/// The renderer samples the delayed presentation clock, never a private simulation component.
#[derive(Component, Clone, Copy, Debug, Default)]
pub struct AnimalMotion {
    pub action: AnimalAction,
    pub elapsed: f32,
    pub reset: bool,
}

/// A private refusal remains briefly readable even after an animal ran out of the reticle.
#[derive(Resource)]
pub struct FeedNotice {
    pub id: u64,
    pub key: &'static str,
    pub until: f64,
}

#[derive(SystemParam)]
pub(super) struct AnimalTargets<'w, 's> {
    bodies: Query<
        'w,
        's,
        (
            &'static AnimalTarget,
            &'static Transform,
            &'static Visibility,
        ),
    >,
    pub(super) foods: Option<Res<'w, AnimalFoods>>,
}

impl AnimalTargets<'_, '_> {
    /// Compare eye-to-entry distances rather than entity origins or the previous frame's aim.
    pub(super) fn pick(
        &self,
        aim: &CurrentAim<'_, '_>,
        hit: Option<TargetHit>,
    ) -> Option<AnimalTarget> {
        if self.bodies.is_empty() {
            return None;
        }
        let ray = aim.ray()?;
        let block = hit.map(|target| ray.origin.distance(target.point));
        let bodies =
            self.bodies.iter().filter_map(|(target, pose, visible)| {
                (*visible != Visibility::Hidden).then_some((
                    target.id,
                    target.kind,
                    pose.translation,
                    *target,
                ))
            });
        // Carry the winning metadata instead of traversing the ECS query a second time.
        Animal::pick(ray, block, bodies, 0.).map(|(target, _)| target)
    }
}

/// The reticle keeps only the inputs that can change its localized text, never a stale ray hit.
#[derive(Clone, Copy, Eq, PartialEq)]
struct Hint {
    target: Option<AnimalTarget>,
    key: &'static str,
    favorite: Option<u16>,
}

/// The lifetime of the cache matches the text node, including world re-entry.
#[derive(Component, Default)]
pub(crate) struct AnimalHint {
    last: Option<Hint>,
    locale: String,
}

#[derive(SystemParam, TypedBuilder)]
pub(crate) struct HintContext<'w, 's> {
    targets: AnimalTargets<'w, 's>,
    aim: CurrentAim<'w, 's>,
    clicks: Clicks<'w, 's>,
    player: Query<
        'w,
        's,
        (&'static Inventory, &'static HotbarSelection),
        With<LocalPlayer>,
    >,
    #[builder(default)]
    notice: Option<Res<'w, FeedNotice>>,
    time: Res<'w, Time<Real>>,
    settings: Res<'w, GameSettings>,
    translations: Res<'w, Translations>,
    #[builder(default)]
    items: Option<Res<'w, Items>>,
}

impl HintContext<'_, '_> {
    /// Retest geometry and current gameplay inputs each frame without allocating a caption.
    fn hint(&self) -> Option<Hint> {
        if !self.clicks.active() || self.clicks.sneaking() {
            return None;
        }
        let notice = self
            .notice
            .as_ref()
            .filter(|hint| hint.until > self.time.elapsed_secs_f64());
        let Some(target) = self.targets.pick(&self.aim, self.clicks.target.0)
        else {
            return notice.map(|hint| Hint {
                target: None,
                key: hint.key,
                favorite: None,
            });
        };
        let foods = self.targets.foods.as_deref()?;
        let (bag, selected) = self.player.single().ok()?;
        let (key, favorite) =
            if let Some(hint) = notice.filter(|hint| hint.id == target.id) {
                (hint.key, None)
            } else if target.full {
                ("hud.animal.full", None)
            } else if bag
                .selected(selected)
                .is_some_and(|item| foods.accepts(target.kind, item.id()))
            {
                ("hud.animal.feed", None)
            } else {
                ("hud.animal.likes", Some(*foods.diet(target.kind).first()?))
            };
        Some(Hint {
            target: Some(target),
            key,
            favorite,
        })
    }

    /// Resolve species and item names only after the visible hint or its language changes.
    fn caption(&self, locale: &str, hint: Hint) -> Option<String> {
        let message = self.translations.text(locale, hint.key);
        let Some(target) = hint.target else {
            return Some(message.to_owned());
        };
        let species = format!("animal.horizon.{}", target.kind.name());
        let name = self.translations.text(locale, &species);
        if let Some(favorite) = hint.favorite {
            let items = self.items.as_ref()?;
            let item = self.translations.name_of(
                locale,
                items,
                items.0.by_id(favorite)?,
            )?;
            let likes = message.replacen("%s", &item, 1);
            return Some(format!("{name}  ·  {likes}"));
        }
        Some(format!("{name}  ·  {message}"))
    }
}

type HintLabels<'w, 's> = Query<
    'w,
    's,
    (
        &'static mut AnimalHint,
        &'static mut Text,
        &'static mut Visibility,
    ),
    Without<AnimalTarget>,
>;

impl AnimalHint {
    /// A single noninteractive text node is reused for every aim change in this world.
    pub(crate) fn spawn(commands: &mut Commands<'_, '_>) {
        commands
            .spawn((
                Name::new("Animal interaction"),
                DespawnOnExit(GameState::InGame),
                Pickable::IGNORE,
                Node {
                    position_type: PositionType::Absolute,
                    top: percent(50.),
                    width: percent(100.),
                    padding: UiRect::top(px(30)),
                    justify_content: JustifyContent::Center,
                    ..default()
                },
            ))
            .with_child((
                Self::default(),
                Pickable::IGNORE,
                Text::default(),
                TextFont::from_font_size(17.),
                TextColor(TEXT_ON_DARK),
                TEXT_SHADOW,
                Visibility::Hidden,
                Node {
                    padding: UiRect::axes(px(10), px(4)),
                    border_radius: BorderRadius::all(px(3)),
                    ..default()
                },
                BackgroundColor(Color::srgba(0.055, 0.066, 0.062, 0.72)),
            ));
    }

    /// Refresh after gameplay targeting, hiding the caption whenever input focus changes.
    pub(crate) fn update(
        ctx: HintContext<'_, '_>,
        mut labels: HintLabels<'_, '_>,
    ) {
        let Ok((mut cache, mut text, mut visible)) = labels.single_mut() else {
            return;
        };
        let Some(hint) = ctx.hint() else {
            visible.set_if_neq(Visibility::Hidden);
            return;
        };
        let locale = ctx.settings.locale(&ctx.translations);
        // The hint key already incorporates the actual selected item, diet and cooldown.
        // Content replacement can change a name without changing its numerical item ID.
        if cache.last != Some(hint)
            || cache.locale != locale
            || ctx.translations.is_changed()
            || ctx.items.as_ref().is_some_and(|items| items.is_changed())
        {
            let Some(caption) = ctx.caption(locale, hint) else {
                visible.set_if_neq(Visibility::Hidden);
                return;
            };
            text.set_if_neq(Text(caption));
            cache.last = Some(hint);
            locale.clone_into(&mut cache.locale);
        }
        visible.set_if_neq(Visibility::Inherited);
    }
}
