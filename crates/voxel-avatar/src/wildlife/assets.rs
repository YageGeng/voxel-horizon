//! Decode each bundled geometry, skin and animation once, outside the render thread.

use std::{collections::BTreeMap, path::Path};

use crate::assets::SkinnedModel;
use bevy::{
    asset::RenderAssetUsages,
    image::{CompressedImageFormats, ImageSampler, ImageType},
    mesh::skinning::SkinnedMeshInverseBindposes,
    prelude::*,
    tasks::{AsyncComputeTaskPool, Task, futures::check_ready},
};
use voxel_core::{AnimalAction, AnimalKind};
use voxel_ysm::{
    animation::NumericClips,
    geometry::{Geometry, Skeleton},
};

/// A missing component degrades independently of network selection and motion.
struct Decoded {
    geometry: Option<Geometry>,
    skin: Option<Image>,
    clips: Option<NumericClips>,
}

impl Decoded {
    /// Parse the fixed, trusted asset directory with no discovery of player packs or scripts.
    fn read(kind: AnimalKind) -> Self {
        let dir = Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../assets/wildlife"
        ))
        .join(kind.name());
        let read = |name: &str| {
            std::fs::read(dir.join(name)).map_err(|e| format!("{name}: {e}"))
        };
        let geometry = read("body.geo.json")
            .and_then(|bytes| {
                Geometry::parse(&bytes).map_err(|e| e.to_string())
            })
            .and_then(|geometry| {
                if geometry.mesh.positions.is_empty()
                    || geometry.skeleton.bones.is_empty()
                    || geometry.texture_size != UVec2::new(256, 128)
                {
                    Err("invalid skeletal geometry".to_owned())
                } else {
                    Ok(geometry)
                }
            });
        let skin = read("skin.png")
            .and_then(|bytes| {
                Image::from_buffer(
                    &bytes,
                    ImageType::Extension("png"),
                    CompressedImageFormats::NONE,
                    true,
                    ImageSampler::nearest(),
                    RenderAssetUsages::default(),
                )
                .map_err(|e| e.to_string())
            })
            .and_then(|image| {
                if image.size() == UVec2::new(256, 128) {
                    Ok(image)
                } else {
                    Err("invalid skin size".to_owned())
                }
            });
        let clips = geometry
            .as_ref()
            .ok()
            .map(|geo| {
                let tracks = NumericClips::parse(
                    &read("motion.animation.json")?,
                    &geo.skeleton,
                )?;
                for action in [
                    AnimalAction::Idle,
                    AnimalAction::Walk,
                    AnimalAction::Forage,
                    AnimalAction::Follow,
                    AnimalAction::Flee,
                    AnimalAction::Eat,
                    AnimalAction::Recover,
                    AnimalAction::Wade,
                ] {
                    if action == AnimalAction::Wade
                        && kind != AnimalKind::Reedheron
                    {
                        continue;
                    }
                    if tracks.timing(action.clip()).is_none() {
                        return Err(format!("missing {} clip", action.clip()));
                    }
                }
                Ok(tracks)
            })
            .transpose();
        // A damaged installation produces one diagnostic per kind and never a retry per entity.
        let errors: Vec<_> = [
            geometry.as_ref().err(),
            skin.as_ref().err(),
            clips.as_ref().err(),
        ]
        .into_iter()
        .flatten()
        .map(String::as_str)
        .collect();
        if !errors.is_empty() {
            tracing::error!(
                "wildlife asset fallback for {}: {}",
                kind.name(),
                errors.join(", ")
            );
        }
        Self {
            geometry: geometry.ok(),
            skin: skin.ok(),
            clips: clips.ok().flatten(),
        }
    }
}

/// All instances of one species share a single mesh, material, texture, bind set and clip bank.
pub(super) enum Model {
    Skinned {
        body: SkinnedModel,
        skeleton: Skeleton,
        material: Handle<StandardMaterial>,
        clips: Option<NumericClips>,
    },
    Box {
        mesh: Handle<Mesh>,
        material: Handle<StandardMaterial>,
    },
}

#[derive(Default, Resource)]
pub(super) struct WildlifeAssets {
    pending: Vec<(AnimalKind, Task<Decoded>)>,
    pub(super) ready: BTreeMap<AnimalKind, Model>,
}

impl WildlifeAssets {
    /// Queue the fixed three-file manifests in parallel, independent of the player's avatar.
    pub(super) fn start(mut assets: ResMut<'_, Self>) {
        for kind in AnimalKind::ALL {
            assets.pending.push((
                kind,
                AsyncComputeTaskPool::get()
                    .spawn(async move { Decoded::read(kind) }),
            ));
        }
    }

    /// Avoid taking exclusive asset-store borrows after all three uploads complete.
    pub(super) fn loading(assets: Res<'_, Self>) -> bool {
        !assets.pending.is_empty()
    }

    /// Upload decoded resources exactly once on the main thread, including visible fallbacks.
    pub(super) fn upload(
        mut assets: ResMut<'_, Self>,
        mut meshes: ResMut<'_, Assets<Mesh>>,
        mut materials: ResMut<'_, Assets<StandardMaterial>>,
        mut binds: ResMut<'_, Assets<SkinnedMeshInverseBindposes>>,
        mut images: ResMut<'_, Assets<Image>>,
    ) {
        let Self { pending, ready } = &mut *assets;
        pending.retain_mut(|(kind, task)| {
            let Some(loaded) = check_ready(task) else {
                return true;
            };
            let texture = loaded
                .skin
                .filter(|_| loaded.geometry.is_some())
                .map(|skin| images.add(skin));
            let material = materials.add(StandardMaterial {
                base_color: if texture.is_some() {
                    Color::WHITE
                } else {
                    Color::srgb(0.80, 0.76, 0.69)
                },
                base_color_texture: texture,
                perceptual_roughness: 1.,
                metallic: 0.,
                alpha_mode: AlphaMode::Mask(0.5),
                ..default()
            });
            let model = if let Some(geometry) = loaded.geometry {
                Model::Skinned {
                    body: SkinnedModel::new(&geometry, &mut meshes, &mut binds),
                    skeleton: geometry.skeleton,
                    material,
                    clips: loaded.clips,
                }
            } else {
                Model::Box {
                    mesh: meshes.add(Cuboid::from_size(kind.size())),
                    material,
                }
            };
            ready.insert(*kind, model);
            false
        });
    }

    /// Classic cameras have no PBR sky fill. Match the classic open-sky light curve
    /// on the same three materials so back-facing pelts remain readable without emission.
    pub(super) fn lighting(
        assets: Res<'_, Self>,
        options: Res<'_, voxel_render::ShaderOptions>,
        clock: Option<Res<'_, voxel_core::DayTime>>,
        mut materials: ResMut<'_, Assets<StandardMaterial>>,
    ) {
        use voxel_render::DayTimeVisuals;
        let classic = options.classic;
        let light = if classic {
            // Quantize twilight so tiny sun movements do not invalidate the GPU asset every frame.
            let sky =
                clock.as_deref().copied().unwrap_or_default().sky_factor();
            let level = (sky * 255.).round() / 255.;
            Color::srgb(0.95 * level, 0.97 * level, level)
        } else {
            Color::WHITE
        };
        for model in assets.ready.values() {
            let handle = match model {
                Model::Skinned { material, .. }
                | Model::Box { material, .. } => material,
            };
            if let Some(mut material) = materials.get_mut(handle) {
                let tint = if material.base_color_texture.is_some() {
                    light
                } else {
                    Color::srgb(0.80, 0.76, 0.69)
                };
                if material.unlit != classic || material.base_color != tint {
                    material.unlit = classic;
                    material.base_color = tint;
                }
            }
        }
    }

    /// Cancel unfinished loads and release strong GPU handles on every world exit.
    pub(super) fn clear(mut assets: ResMut<'_, Self>) {
        *assets = Self::default();
    }
}
