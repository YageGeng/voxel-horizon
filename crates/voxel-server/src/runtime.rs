//! OS-thread ownership and synchronous commands for embedded servers.

use std::{
    net::SocketAddr,
    path::Path,
    sync::{Mutex, mpsc},
    thread::{self, JoinHandle},
};

use super::{ServerConfig, ServerError, ServerTransport};
use bevy::prelude::*;
use voxel_assets::ContentRules;
use voxel_net::{NetError, QuicServer};

enum Command {
    Open(SocketAddr, mpsc::Sender<Result<SocketAddr, NetError>>),
    Stop,
}

#[derive(Resource)]
struct ServerRuntime(Mutex<mpsc::Receiver<Command>>);

impl ServerRuntime {
    /// Runs control requests on the simulation thread, including save-on-exit observers.
    fn receive(
        mut runtime: ResMut<'_, Self>,
        mut transport: ResMut<'_, ServerTransport>,
        mut exit: MessageWriter<'_, AppExit>,
    ) {
        let rx = runtime.0.get_mut().unwrap_or_else(|e| e.into_inner());
        while let Ok(command) = rx.try_recv() {
            match command {
                Command::Open(addr, reply) => {
                    let result = match &mut *transport {
                        ServerTransport::Integrated(mux)
                            if mux.local_addr().is_none() =>
                        {
                            QuicServer::bind(addr)
                                .and_then(|server| mux.attach_quic(server))
                        },
                        _ => Err(NetError::Transport(
                            "server already listening".into(),
                        )),
                    };
                    let _ = reply.send(result);
                },
                Command::Stop => {
                    transport.host().shutdown();
                    exit.write(AppExit::Success);
                    break;
                },
            }
        }
    }
}

/// Keeps the independent simulation alive until shutdown or drop.
#[derive(Resource)]
pub struct ServerHandle {
    commands: mpsc::Sender<Command>,
    worker: Option<JoinHandle<()>>,
    addr: Option<SocketAddr>,
}

impl ServerHandle {
    /// Loads a pack and launches its world.
    pub fn from_dir(
        config: ServerConfig,
        content: &Path,
        transport: ServerTransport,
    ) -> Result<Self, ServerError> {
        Self::spawn(config, ContentRules::load_dir(content)?, transport)
    }

    /// Starts a server with shared pack registries and reports initialization errors to the caller.
    pub fn spawn(
        config: ServerConfig,
        rules: ContentRules,
        transport: ServerTransport,
    ) -> Result<Self, ServerError> {
        let addr = match &transport {
            // Custom endpoints own their address discovery outside the simulation.
            ServerTransport::Custom(_) => None,
            ServerTransport::Dedicated(server) => Some(server.local_addr()),
            ServerTransport::Integrated(mux) => mux.local_addr(),
        };
        let (commands, rx) = mpsc::channel();
        let (ready, status) = mpsc::channel();
        let worker = thread::Builder::new().name("voxel-server".into()).spawn(
            move || match config.into_app(rules, transport) {
                Ok(mut app) => {
                    app.insert_resource(ServerRuntime(Mutex::new(rx)))
                        .add_systems(First, ServerRuntime::receive);
                    if ready.send(Ok(())).is_ok() {
                        app.run();
                    }
                },
                Err(error) => {
                    let _ = ready.send(Err(error));
                },
            },
        )?;
        status.recv().map_err(|_closed| ServerError::Stopped)??;
        Ok(Self {
            commands,
            worker: Some(worker),
            addr,
        })
    }

    /// Opens a QUIC listener on the live integrated world and returns the bound address.
    pub fn open_to_lan(
        &mut self,
        addr: SocketAddr,
    ) -> Result<SocketAddr, NetError> {
        let (reply, result) = mpsc::channel();
        self.commands
            .send(Command::Open(addr, reply))
            .map_err(|_closed| NetError::Disconnected)?;
        let bound =
            result.recv().map_err(|_closed| NetError::Disconnected)??;
        self.addr = Some(bound);
        Ok(bound)
    }

    /// Reports the active listener, including an ephemeral port chosen by the OS.
    pub fn lan_addr(&self) -> Option<SocketAddr> {
        self.addr
    }

    /// Stops networking and joins the worker after its final save.
    pub fn shutdown(&mut self) {
        if let Some(worker) = self.worker.take() {
            let _ = self.commands.send(Command::Stop);
            if worker.join().is_err() {
                tracing::error!("server thread panicked during shutdown");
            }
        }
        self.addr = None;
    }
}

impl Drop for ServerHandle {
    /// Releases the world when the integrated client's handle is abandoned.
    fn drop(&mut self) {
        self.shutdown();
    }
}
