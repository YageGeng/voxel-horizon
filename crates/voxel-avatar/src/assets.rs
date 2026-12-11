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
use voxel_ui::GameSettings;
use voxel_ysm::geometry::Geometry;
use voxel_ysm::pack::Pack;

use super::library::LoadedPack;
use super::rig::HasAvatar;
use voxel_player::{Look, Player, PlayerCamera};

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
    fn new(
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

/// Players that wear no avatar yet.
type Bare = (With<Player>, Without<HasAvatar>);

/// Everything needed to spawn an avatar.
#[derive(Clone, TypedBuilder)]
pub(super) struct AvatarRig {
    /// The model's id in the library.
    pub id: String,
    /// The pack.
    pub pack: Arc<Pack>,
    /// The skin shared by the body and the arms.
    pub skin: Handle<StandardMaterial>,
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

    /// Shows texture `name` on the skin, else the pack's default.
    pub(super) fn show_texture(
        &self,
        name: &str,
        materials: &mut Assets<StandardMaterial>,
    ) {
        if let Some(mut skin) = materials.get_mut(&self.skin) {
            skin.base_color_texture =
                self.texture(name).map(|(_, handle)| Handle::clone(handle));
        }
    }
}

/// The asset stores a rig is uploaded into.
#[derive(SystemParam)]
pub(super) struct RigStores<'w> {
    /// Meshes.
    meshes: ResMut<'w, Assets<Mesh>>,
    /// The skin.
    materials: ResMut<'w, Assets<StandardMaterial>>,
    /// Bone bind poses.
    bindposes: ResMut<'w, Assets<SkinnedMeshInverseBindposes>>,
    /// The mixer can be omitted by headless render clients.
    audio: Option<ResMut<'w, Assets<AudioSource>>>,
    /// Textures.
    images: ResMut<'w, Assets<Image>>,
}

impl RigStores<'_> {
    /// Uploads `loaded`, the model `id`, with texture `texture` on its skin (else its
    /// default texture).
    pub(super) fn rig(
        &mut self,
        id: String,
        loaded: LoadedPack,
        texture: &str,
    ) -> AvatarRig {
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
        let skin = self.materials.add(StandardMaterial {
            perceptual_roughness: 1.,
            // Hair ends and fringes are cut out of the boxes.
            alpha_mode: AlphaMode::Mask(0.5),
            ..default()
        });
        let (meshes, bindposes) = (&mut *self.meshes, &mut *self.bindposes);
        let rig = AvatarRig::builder()
            .id(id)
            .body(SkinnedModel::new(&pack.main, meshes, bindposes))
            .arms(
                pack.arm
                    .as_ref()
                    .map(|arm| SkinnedModel::new(arm, meshes, bindposes)),
            )
            .pack(pack)
            .sounds(Arc::new(sounds))
            .skin(skin)
            .textures(textures)
            .build();
        rig.show_texture(texture, &mut self.materials);
        rig
    }
}

/// The rig every player's avatar is spawned from, once a model has loaded.
#[derive(Resource)]
pub(super) struct AvatarAssets {
    /// The rig of the model worn.
    pub rig: Option<AvatarRig>,
}

impl AvatarAssets {
    /// Attaches the avatar to every player that has none yet, with the model's saved config
    /// values, once the rig is built.
    pub(super) fn attach(
        assets: Res<'_, Self>,
        settings: Option<Res<'_, GameSettings>>,
        mut commands: Commands<'_, '_>,
        players: Query<'_, '_, (Entity, &Look), Bare>,
        cameras: Query<'_, '_, (Entity, &ChildOf), With<PlayerCamera>>,
    ) {
        let Some(rig) = &assets.rig else {
            return;
        };
        let saved = settings.as_deref().map(|settings| &settings.avatar);
        for (player, look) in &players {
            let camera = cameras
                .iter()
                .find(|(_, parent)| parent.parent() == player)
                .map(|(camera, _)| camera);
            rig.spawn(&mut commands, player, camera, look.yaw, saved);
            commands.entity(player).insert(HasAvatar);
            tracing::info!("attached avatar {} to player {}", rig.id, player);
        }
    }
}
