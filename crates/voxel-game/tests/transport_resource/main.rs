//! Checks that a game update can own and poll the synchronous transport handles.

use bevy::prelude::*;
use voxel_net::{
    ClientEvent, NetClient, NetServer, ServerEvent, ServerMux, local_pair,
};

#[derive(Resource)]
struct Server(ServerMux);

#[derive(Resource)]
struct Client(Box<dyn NetClient>);

/// Accepts the integrated peer and initiates closure in a normal ECS update.
fn accept(mut server: ResMut<'_, Server>) {
    let mut events = Vec::new();
    server.0.poll_events(&mut events);
    for event in events {
        if let ServerEvent::Connected(id) = event {
            server.0.disconnect(id, "world closed".into());
        }
    }
}

/// Polls both handles through Bevy resources without starting a renderer or async executor.
#[test]
fn integrated_handles_in_game_update() {
    let (server, client) = local_pair(1);
    let mut app = App::new();
    app.insert_resource(Server(ServerMux::new(server)))
        .insert_resource(Client(Box::new(client)))
        .add_systems(Update, accept);
    app.update();
    let mut events = Vec::new();
    app.world_mut()
        .resource_mut::<Client>()
        .0
        .poll_events(&mut events);
    assert_eq!(events, [ClientEvent::Disconnected("world closed".into())]);
}

/// Closing the client world's server resource joins the independent simulation thread.
#[test]
fn dropping_the_game_world_closes_its_integrated_server() {
    use std::path::Path;
    use voxel_server::{ServerConfig, ServerHandle, ServerTransport};

    let (server, mut client) = local_pair(1);
    let config = ServerConfig::builder()
        .world_name("Integrated".into())
        .seed(0)
        .view_radius(1)
        .build();
    let content =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/content");
    // The shutdown test exercises transport lifetime, without generating a full continent.
    let mut rules =
        voxel_assets::ContentRules::load_dir(&content).expect("content");
    rules.worldgen.0 =
        include_str!("../../../voxel-worldgen/tests/fixtures/flat.json").into();
    let handle = ServerHandle::spawn(
        config,
        rules,
        ServerTransport::Integrated(ServerMux::new(server)),
    )
    .expect("start integrated world");
    let mut game = App::new();
    game.insert_resource(handle);
    drop(game);
    let mut events = Vec::new();
    client.poll_events(&mut events);
    assert_eq!(
        events,
        [ClientEvent::Disconnected("server shutdown".into())]
    );
}
