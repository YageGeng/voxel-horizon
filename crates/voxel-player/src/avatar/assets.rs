//! Loads the avatar's YSM pack through Bevy's asset server and turns it into GPU meshes.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use bevy::asset::io::Reader;
use bevy::asset::{AssetLoader, LoadContext, RenderAssetUsages};
use bevy::image::{ImageLoaderSettings, ImageSampler};
use bevy::mesh::skinning::SkinnedMeshInverseBindposes;
use bevy::mesh::{Indices, PrimitiveTopology, VertexAttributeValues};
use bevy::prelude::*;
use typed_builder::TypedBuilder;
use voxel_ysm::geometry::Geometry;
use voxel_ysm::pack::{Manifest, Pack, PackError};

use super::rig::HasAvatar;
use crate::{Look, Player, PlayerCamera};

/// The pack the avatar wears.
const DEFAULT_PACK: &str = "ysm/default/ysm.json";

/// A loaded YSM pack and its default texture.
#[derive(Asset, TypePath)]
pub(super) struct YsmPackAsset {
    /// The pack.
    pub pack: Arc<Pack>,
    /// Its default texture, nearest-filtered.
    pub texture: Handle<Image>,
}

/// Why a pack failed to load.
#[derive(Debug, thiserror::Error)]
pub(super) enum YsmLoadError {
    /// The index or a file it names could not be read.
    #[error(transparent)]
    Read(#[from] bevy::asset::ReadAssetBytesError),
    /// The index could not be read.
    #[error(transparent)]
    Io(#[from] std::io::Error),
    /// The pack is malformed.
    #[error(transparent)]
    Pack(#[from] PackError),
}

/// Loads `ysm.json` and the JSON files it names; textures load as dependencies.
#[derive(Default, TypePath)]
pub(super) struct YsmLoader;

impl AssetLoader for YsmLoader {
    type Asset = YsmPackAsset;
    type Settings = ();
    type Error = YsmLoadError;

    /// Reads the index, then every model and animation it names, and builds the pack.
    async fn load(
        &self,
        reader: &mut dyn Reader,
        _settings: &(),
        load_context: &mut LoadContext<'_>,
    ) -> Result<YsmPackAsset, YsmLoadError> {
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).await?;
        let manifest = Manifest::parse(&bytes)?;
        let root = load_context
            .path()
            .path()
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_default();
        let mut files = HashMap::new();
        for file in manifest.files() {
            if file.ends_with(".json") {
                let bytes =
                    load_context.read_asset_bytes(root.join(&file)).await?;
                files.insert(file, bytes);
            }
        }
        let (pack, diagnostics) = Pack::build(manifest, &files)?;
        if let Some(summary) = diagnostics.summary() {
            tracing::warn!("player model {}: {}", load_context.path(), summary);
        }
        let texture = load_context
            .load_builder()
            .with_settings(|settings: &mut ImageLoaderSettings| {
                settings.sampler = ImageSampler::nearest();
            })
            .load(root.join(pack.texture()));
        tracing::info!(
            "loaded player model {} with {} bones and {} animations",
            load_context.path(),
            pack.main.skeleton.bones.len(),
            pack.animations.names().count()
        );
        Ok(YsmPackAsset {
            pack: Arc::new(pack),
            texture,
        })
    }

    /// Never chosen by extension: the avatar loads its pack by type, and `ysm.json`'s
    /// extension is plain `json`.
    fn extensions(&self) -> &[&str] {
        &["ysm.json"]
    }
}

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
    /// The pack.
    pub pack: Arc<Pack>,
    /// The skin shared by the body and the arms.
    pub skin: Handle<StandardMaterial>,
    /// The body.
    pub body: SkinnedModel,
    /// The first-person arms, if the pack has them.
    #[builder(default)]
    pub arms: Option<SkinnedModel>,
}

impl AvatarRig {
    /// Uploads `pack`'s models and a skin over `texture`.
    pub(super) fn new(
        pack: Arc<Pack>,
        texture: Handle<Image>,
        meshes: &mut Assets<Mesh>,
        materials: &mut Assets<StandardMaterial>,
        bindposes: &mut Assets<SkinnedMeshInverseBindposes>,
    ) -> Self {
        let skin = materials.add(StandardMaterial {
            base_color_texture: Some(texture),
            perceptual_roughness: 1.,
            // Hair ends and fringes are cut out of the boxes.
            alpha_mode: AlphaMode::Mask(0.5),
            ..default()
        });
        Self::builder()
            .body(SkinnedModel::new(&pack.main, meshes, bindposes))
            .arms(
                pack.arm
                    .as_ref()
                    .map(|arm| SkinnedModel::new(arm, meshes, bindposes)),
            )
            .pack(pack)
            .skin(skin)
            .build()
    }
}

/// The avatar's pack and, once it has loaded, its rig.
#[derive(Resource)]
pub(super) struct AvatarAssets {
    /// The pack, loading asynchronously.
    pub pack: Handle<YsmPackAsset>,
    /// The rig, built once the pack has loaded.
    pub rig: Option<AvatarRig>,
}

impl AvatarAssets {
    /// Requests the pack once per session.
    pub(super) fn load(
        mut commands: Commands<'_, '_>,
        server: Res<'_, AssetServer>,
    ) {
        commands.insert_resource(Self {
            pack: server.load(DEFAULT_PACK),
            rig: None,
        });
    }

    /// Whether the rig still waits for its pack; building stops once it exists.
    pub(super) fn unbuilt(assets: Option<Res<'_, Self>>) -> bool {
        assets.is_some_and(|assets| assets.rig.is_none())
    }

    /// Builds the rig once the pack has loaded.
    pub(super) fn build(
        mut assets: ResMut<'_, Self>,
        packs: Res<'_, Assets<YsmPackAsset>>,
        mut meshes: ResMut<'_, Assets<Mesh>>,
        mut materials: ResMut<'_, Assets<StandardMaterial>>,
        mut bindposes: ResMut<'_, Assets<SkinnedMeshInverseBindposes>>,
    ) {
        if let Some(loaded) = packs.get(&assets.pack) {
            assets.rig = Some(AvatarRig::new(
                Arc::clone(&loaded.pack),
                Handle::clone(&loaded.texture),
                &mut meshes,
                &mut materials,
                &mut bindposes,
            ));
        }
    }

    /// Attaches the avatar to every player that has none yet, once the rig is built.
    pub(super) fn attach(
        assets: Res<'_, Self>,
        mut commands: Commands<'_, '_>,
        players: Query<'_, '_, (Entity, &Look), Bare>,
        cameras: Query<'_, '_, (Entity, &ChildOf), With<PlayerCamera>>,
    ) {
        let Some(rig) = &assets.rig else {
            return;
        };
        for (player, look) in &players {
            let camera = cameras
                .iter()
                .find(|(_, parent)| parent.parent() == player)
                .map(|(camera, _)| camera);
            rig.spawn(&mut commands, player, camera, look.yaw);
            commands.entity(player).insert(HasAvatar);
            tracing::info!("attached avatar to player {}", player);
        }
    }
}
