//! Turns a loaded YSM pack into GPU meshes, a skin and the rig an avatar is spawned from.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use bevy::asset::RenderAssetUsages;
use bevy::ecs::system::SystemParam;
use bevy::mesh::skinning::SkinnedMeshInverseBindposes;
use bevy::mesh::{Indices, PrimitiveTopology, VertexAttributeValues};
use bevy::prelude::*;
use typed_builder::TypedBuilder;
use voxel_assets::SoundClip;
use voxel_ui::{AvatarSettings, GameSettings};
use voxel_ysm::geometry::Geometry;
use voxel_ysm::pack::Pack;

use super::library::LoadedPack;
use super::rig::{AvatarRoot, HasAvatar};
use super::{AvatarAppearance, AvatarOwner, ExtraLock};
use voxel_player::{LocalPlayer, Look, Player, PlayerCamera};

/// One geometry's GPU side.
#[derive(Clone)]
pub(super) struct SkinnedModel {
    /// The skinned mesh.
    pub mesh: Handle<Mesh>,
    /// Each bone's inverse bind matrix.
    pub inverse_bindposes: Handle<SkinnedMeshInverseBindposes>,
}

impl SkinnedModel {
    /// Uploads `geometry` as one mesh whose every vertex is bound fully to its one bone.
    /// Bundled wildlife uses the same vertex layout and inverse binds as a player body.
    pub(super) fn new(
        geometry: &Geometry,
        meshes: &mut Assets<Mesh>,
        bindposes: &mut Assets<SkinnedMeshInverseBindposes>,
    ) -> Self {
        let data = &geometry.mesh;
        let joints: Vec<[u16; 4]> =
            data.joints.iter().map(|&j| [j, 0, 0, 0]).collect();
        let weights = vec![[1f32, 0., 0., 0.]; data.joints.len()];
        let mesh = Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::default(),
        )
        .with_inserted_attribute(
            Mesh::ATTRIBUTE_POSITION,
            data.positions.clone(),
        )
        .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, data.normals.clone())
        .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, data.uvs.clone())
        .with_inserted_attribute(
            Mesh::ATTRIBUTE_JOINT_INDEX,
            VertexAttributeValues::Uint16x4(joints),
        )
        .with_inserted_attribute(Mesh::ATTRIBUTE_JOINT_WEIGHT, weights)
        .with_inserted_indices(Indices::U32(data.indices.clone()));
        Self {
            mesh: meshes.add(mesh),
            inverse_bindposes: bindposes.add(
                SkinnedMeshInverseBindposes::from(
                    geometry.skeleton.inverse_binds(),
                ),
            ),
        }
    }
}

/// The inputs and current rig of one player.
type Wearer = (
    Entity,
    &'static Look,
    Has<LocalPlayer>,
    Option<&'static AvatarAppearance>,
    Option<&'static HasAvatar>,
    Has<ExtraLock>,
);

/// The player's skinned body or first-person arms.
type Worn = (
    Entity,
    &'static AvatarOwner,
    &'static mut MeshMaterial3d<StandardMaterial>,
    Option<&'static mut AvatarRoot>,
);

/// A local player and the appearance synchronized from settings.
type LocalAppearance = (
    Entity,
    Ref<'static, LocalPlayer>,
    Option<&'static AvatarAppearance>,
);

/// The players, cameras and worn meshes reconciled during attachment.
#[derive(SystemParam)]
pub(super) struct AvatarWearers<'w, 's> {
    players: Query<'w, 's, Wearer, With<Player>>,
    cameras: Query<'w, 's, (Entity, &'static ChildOf), With<PlayerCamera>>,
    worn: Query<'w, 's, Worn>,
}

/// Everything needed to spawn an avatar.
#[derive(Clone, TypedBuilder)]
pub(super) struct AvatarRig {
    /// The model's id in the library.
    pub id: String,
    /// The pack.
    pub pack: Arc<Pack>,
    /// Immutable materials by resolved texture name, shared by the matching meshes.
    #[builder(default)]
    materials: HashMap<String, Handle<StandardMaterial>>,
    /// The body.
    pub body: SkinnedModel,
    /// The first-person arms, if the pack has them.
    #[builder(default)]
    pub arms: Option<SkinnedModel>,
    /// Local sounds shared by all wearers of this rig.
    #[builder(default)]
    pub sounds: Arc<HashMap<String, SoundClip>>,
    /// The model's textures by name.
    #[builder(default)]
    pub textures: Vec<(String, Handle<Image>)>,
}

impl AvatarRig {
    /// The texture shown for the choice `name`: the one called `name`, else the pack's
    /// default one, else the first; with its name.
    fn texture(&self, name: &str) -> Option<&(String, Handle<Image>)> {
        let named = |name: &str| {
            self.textures.iter().find(|(texture, _)| texture == name)
        };
        let default = Path::new(self.pack.texture())
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or_default();
        named(name)
            .or_else(|| named(default))
            .or_else(|| self.textures.first())
    }

    /// The name of the texture shown for the choice `name` (empty for the default).
    pub(super) fn texture_name(&self, name: &str) -> &str {
        self.texture(name)
            .map_or("", |(texture, _)| texture.as_str())
    }

    /// Returns the shared material for this texture, creating it once.
    fn material_for(
        &mut self,
        name: &str,
        materials: &mut Assets<StandardMaterial>,
    ) -> Handle<StandardMaterial> {
        if let Some(material) = self.materials.get(name) {
            return Handle::clone(material);
        }
        let material = materials.add(StandardMaterial {
            base_color_texture: self
                .texture(name)
                .map(|(_, handle)| Handle::clone(handle)),
            perceptual_roughness: 1.,
            // Hair ends and fringes are cut out of the boxes.
            alpha_mode: AlphaMode::Mask(0.5),
            ..default()
        });
        self.materials
            .insert(name.to_owned(), Handle::clone(&material));
        material
    }
}

/// The asset stores a rig is uploaded into.
#[derive(SystemParam)]
pub(super) struct RigStores<'w> {
    /// Meshes.
    meshes: ResMut<'w, Assets<Mesh>>,
    /// Bone bind poses.
    bindposes: ResMut<'w, Assets<SkinnedMeshInverseBindposes>>,
    /// The mixer can be omitted by headless render clients.
    audio: Option<ResMut<'w, Assets<AudioSource>>>,
    /// Textures.
    images: ResMut<'w, Assets<Image>>,
}

impl RigStores<'_> {
    /// Uploads the geometry, sounds and textures of the loaded model.
    pub(super) fn rig(&mut self, id: String, loaded: LoadedPack) -> AvatarRig {
        let LoadedPack {
            pack,
            textures,
            sounds,
        } = loaded;
        let sounds = self
            .audio
            .as_deref_mut()
            .map(|store| {
                sounds
                    .into_iter()
                    .map(|(name, prepared)| (name, prepared.register(store)))
                    .collect()
            })
            .unwrap_or_default();
        let textures = textures
            .into_iter()
            .map(|(name, image)| (name, self.images.add(image)))
            .collect();
        let (meshes, bindposes) = (&mut *self.meshes, &mut *self.bindposes);
        AvatarRig::builder()
            .id(id)
            .body(SkinnedModel::new(&pack.main, meshes, bindposes))
            .arms(
                pack.arm
                    .as_ref()
                    .map(|arm| SkinnedModel::new(arm, meshes, bindposes)),
            )
            .pack(pack)
            .sounds(Arc::new(sounds))
            .textures(textures)
            .build()
    }
}

/// Compiled rigs shared by players wearing the same model.
#[derive(Default, Resource)]
pub(super) struct AvatarAssets {
    /// Rigs by library model id.
    pub rigs: HashMap<String, AvatarRig>,
}

impl AvatarAppearance {
    /// Applies saved appearance settings to the local player when either is new or changed.
    pub(super) fn sync_local(
        library: Res<'_, super::AvatarLibrary>,
        settings: Option<Res<'_, GameSettings>>,
        players: Query<'_, '_, LocalAppearance, With<Player>>,
        mut last: Local<'_, Option<Self>>,
        mut commands: Commands<'_, '_>,
    ) {
        // Server echoes own the local component while a remote catalog is active.
        if library.remote_active() {
            return;
        }
        let Some(settings) = settings else {
            return;
        };
        // Compare just the worn model and texture; animation settings can change independently.
        let saved = &settings.avatar;
        let changed = last.as_ref().is_none_or(|appearance| {
            appearance.model != saved.model
                || appearance.texture != saved.texture
        });
        if changed {
            *last = Some(Self::from(saved));
        }
        for (entity, local, appearance) in &players {
            if (changed || local.is_added() || appearance.is_none())
                && appearance != last.as_ref()
                && let Some(saved) = last.as_ref()
            {
                commands.entity(entity).insert(saved.clone());
            }
        }
    }
}

impl AvatarAssets {
    /// Allows attachment only after a rig is ready to wear.
    pub(super) fn has_rigs(assets: Res<'_, Self>) -> bool {
        !assets.rigs.is_empty()
    }

    /// Attaches or updates each player's worn meshes as appearances and rigs become available.
    pub(super) fn attach(
        mut assets: ResMut<'_, Self>,
        mut materials: ResMut<'_, Assets<StandardMaterial>>,
        settings: Option<Res<'_, GameSettings>>,
        mut commands: Commands<'_, '_>,
        mut wearers: AvatarWearers<'_, '_>,
    ) {
        for (player, look, local, appearance, current, has_lock) in
            &wearers.players
        {
            let saved = settings
                .as_deref()
                .filter(|_| local)
                .map(|settings| &settings.avatar);
            let (model, texture) = appearance.map_or_else(
                || {
                    saved.map_or((AvatarSettings::BUILTIN, ""), |saved| {
                        (saved.model.as_str(), saved.texture.as_str())
                    })
                },
                |appearance| {
                    (appearance.model.as_str(), appearance.texture.as_str())
                },
            );
            let rig_id = if assets.rigs.contains_key(model) {
                model
            } else {
                AvatarSettings::BUILTIN
            };
            let Some(rig) = assets.rigs.get(rig_id) else {
                continue;
            };
            // Resolve the name against the worn rig, which may be the built-in fallback.
            let texture = rig.texture_name(texture);
            let same_model =
                current.is_some_and(|current| current.model == rig_id);
            if current
                .is_some_and(|current| same_model && current.texture == texture)
            {
                continue;
            }
            let texture = texture.to_owned();
            // Filling a material cache leaves the available rigs and textures unchanged.
            let rig = assets
                .bypass_change_detection()
                .rigs
                .get_mut(rig_id)
                .expect("rig was resolved");
            let material = rig.material_for(&texture, &mut materials);
            if same_model {
                // The body and arms share a material handle, but only this owner's handles change.
                for (_, owner, mut skin, root) in &mut wearers.worn {
                    if owner.0 == player {
                        skin.0 = Handle::clone(&material);
                        if let Some(mut root) = root {
                            root.animator_mut().set_texture(&texture);
                        }
                    }
                }
                tracing::info!(
                    "changed avatar texture for player {} to {}",
                    player,
                    texture
                );
            } else {
                if current.is_some() {
                    for (entity, owner, _, _) in &mut wearers.worn {
                        if owner.0 == player {
                            commands.entity(entity).despawn();
                        }
                    }
                }
                let camera = local
                    .then(|| {
                        wearers
                            .cameras
                            .iter()
                            .find(|(_, parent)| parent.parent() == player)
                            .map(|(camera, _)| camera)
                    })
                    .flatten();
                rig.spawn(
                    &mut commands,
                    (player, local, look.yaw),
                    camera,
                    saved,
                    (&texture, &material),
                );
                tracing::info!(
                    "attached avatar {} to player {}",
                    rig.id,
                    player
                );
            }
            let mut player = commands.entity(player);
            player.insert(HasAvatar {
                model: rig.id.clone(),
                texture,
            });
            if !has_lock {
                player.insert(ExtraLock::default());
            }
        }
    }
}
