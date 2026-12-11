//! Persistent local identity shared by saved worlds and remote servers.

use bevy::prelude::*;
use serde::{Deserialize, Serialize};
use std::{fs, io, path::Path};
use voxel_player::{LocalIdentity, PlayerId};
use voxel_ui::MultiplayerMenu;
use voxel_world::SaveRoot;

#[derive(Resource, Serialize, Deserialize)]
pub(super) struct Profile {
    id: PlayerId,
    name: String,
}

impl Profile {
    /// Loads the selected profile before title actions or CLI auto-connect consume it.
    pub fn initialize(world: &mut World) {
        let root = world.get_resource::<SaveRoot>();
        let profile = match root {
            Some(root) => Self::load(&root.0),
            None => Ok(Self {
                id: PlayerId::local(),
                name: "Player".into(),
            }),
        };
        match profile {
            Ok(profile) => {
                world.insert_resource(LocalIdentity(profile.id.clone()));
                let name = world
                    .remove_resource::<crate::launch::LaunchName>()
                    .map_or_else(|| profile.name.clone(), |value| value.0);
                world.insert_resource(profile);
                let mut menu = world.resource_mut::<MultiplayerMenu>();
                if menu.name.is_empty() {
                    menu.name = name;
                }
            },
            Err(error) => {
                tracing::warn!("cannot load multiplayer identity: {}", error);
                world.resource_mut::<MultiplayerMenu>().notice =
                    Some(error.to_string());
            },
        }
    }

    /// Publishes a complete new profile without replacing one created by another process.
    fn load(dir: &Path) -> io::Result<Self> {
        fs::create_dir_all(dir)?;
        let path = dir.join("identity.json");
        match fs::read(&path) {
            Ok(bytes) => return Ok(serde_json::from_slice(&bytes)?),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {},
            Err(error) => return Err(error),
        }
        let id = PlayerId::new(format!("{:032x}", fastrand::u128(..)))
            .map_err(io::Error::other)?;
        let profile = Self {
            id,
            name: "Player".into(),
        };
        let temp = dir.join(format!(".{}.tmp", profile.id.as_str()));
        fs::write(&temp, serde_json::to_vec(&profile)?)?;
        let linked = fs::hard_link(&temp, &path);
        fs::remove_file(temp)?;
        match linked {
            Ok(()) => Ok(profile),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                Ok(serde_json::from_slice(&fs::read(path)?)?)
            },
            Err(error) => Err(error),
        }
    }

    /// Atomically records the display name used by a successful session.
    pub fn remember(world: &World) -> io::Result<()> {
        let Some(root) = world.get_resource::<SaveRoot>() else {
            return Ok(());
        };
        let path = root.0.join("identity.json");
        let mut profile: Self = serde_json::from_slice(&fs::read(&path)?)?;
        let name = &world.resource::<MultiplayerMenu>().name;
        if profile.name != *name
            && profile.id == world.resource::<LocalIdentity>().0
        {
            profile.name.clone_from(name);
            let temp = root
                .0
                .join(format!(".identity-{:032x}.tmp", fastrand::u128(..)));
            fs::write(&temp, serde_json::to_vec(&profile)?)?;
            fs::rename(temp, path)?;
        }
        Ok(())
    }
}
