//! Pixel alignment for the final UI glyph quads.

use super::VoxelUiPlugin;
use bevy::prelude::*;
use bevy::ui_render::{ExtractedUiItem, ExtractedUiNodes};

impl VoxelUiPlugin {
    /// Align freshly extracted glyphs without changing layout, selection or caret geometry.
    pub(super) fn align_glyphs(nodes: ResMut<'_, ExtractedUiNodes>) {
        // Bevy caches unchanged layers. Text and shadows already include the
        // physical node position, scroll offset and DPI scale at this point.
        let ExtractedUiNodes { uinodes, changed } = nodes.into_inner();
        for entity in changed.iter() {
            let Some((_, layers)) = uinodes.get_mut(entity) else {
                continue;
            };
            for layer in layers.values_mut() {
                let ExtractedUiItem::Glyphs { glyphs } = &mut layer.item else {
                    continue;
                };
                // Only a translated, native-size quad maps texels to pixels 1:1.
                if layer.transform.matrix2 != Mat2::IDENTITY {
                    continue;
                }
                for glyph in glyphs {
                    // The translation is the center. Round the edge instead so
                    // odd-sized glyphs keep their half-pixel center and the
                    // sampler does not blur the already antialiased bitmap.
                    let corner = layer.transform.translation
                        + glyph.translation
                        - glyph.rect.size() * 0.5;
                    glyph.translation += corner.round() - corner;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::ecs::system::RunSystemOnce;
    use bevy::math::Affine2;
    use bevy::ui_render::{ExtractedGlyph, ExtractedUiNode};

    /// Fractional scrolling and shadow offsets must not blur odd or even glyphs.
    #[test]
    fn align_changed_layers_in_physical_pixels() {
        let mut world = World::new();
        let mut nodes = ExtractedUiNodes::default();
        let text = world.spawn_empty().id().into();
        let cached = world.spawn_empty().id().into();
        nodes.changed.insert(text);
        // Removed or hidden labels may be invalidated without being extracted.
        nodes.changed.insert(world.spawn_empty().id().into());
        let origin = Vec2::new(10.25, -2.375);
        let position = Vec2::new(7.125, 6.25);
        for (owner, transform) in [
            (text, Affine2::from_translation(origin)),
            (text, Affine2::from_translation(origin + 1.25)),
            (text, Affine2::from_scale(Vec2::splat(1.5))),
            (cached, Affine2::from_translation(origin)),
        ] {
            let glyphs = [Vec2::new(5., 8.), Vec2::new(8., 7.)].map(|size| {
                ExtractedGlyph {
                    color: LinearRgba::WHITE,
                    translation: position,
                    rect: Rect::from_corners(Vec2::ZERO, size),
                }
            });
            nodes
                .uinodes
                .entry(owner)
                .or_insert_with(|| (Entity::PLACEHOLDER, default()))
                .1
                .insert(
                    world.spawn_empty().id(),
                    ExtractedUiNode {
                        z_order: 0.,
                        image: default(),
                        clip: None,
                        item: ExtractedUiItem::Glyphs {
                            glyphs: glyphs.into(),
                        },
                        transform,
                    },
                );
        }
        world.insert_resource(nodes);
        world
            .run_system_once(VoxelUiPlugin::align_glyphs)
            .expect("align text");
        let nodes = world.resource::<ExtractedUiNodes>();
        let mut checked = 0;
        for (owner, (_, layers)) in &nodes.uinodes {
            for layer in layers.values() {
                let ExtractedUiItem::Glyphs { glyphs } = &layer.item else {
                    continue;
                };
                for glyph in glyphs {
                    if *owner == cached
                        || layer.transform.matrix2 != Mat2::IDENTITY
                    {
                        assert_eq!(glyph.translation, position);
                    } else {
                        let corner = layer.transform.translation
                            + glyph.translation
                            - glyph.rect.size() * 0.5;
                        assert_eq!(corner, corner.round());
                        assert!(
                            (glyph.translation - position).abs().max_element()
                                <= 0.5
                        );
                    }
                    checked += 1;
                }
            }
        }
        assert_eq!(checked, 8);
    }
}
