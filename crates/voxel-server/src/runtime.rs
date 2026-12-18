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
use voxel_world::{ExitCheckpoint, SaveWorld, WorldSave};

/// A failed final publication must identify the rollback boundary, even on a fresh launch.
#[derive(Debug)]
pub struct ShutdownError {
    pub last_generation: Option<u64>,
    pub reason: String,
}

impl std::fmt::Display for ShutdownError {
    /// Distinguish a new world from an existing generation when reporting unsaved progress.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "progress was not saved. ")?;
        match self.last_generation {
            Some(generation) => {
                write!(f, "Last published checkpoint: g{generation}. ")?
            },
            None => write!(f, "No published checkpoint confirmed. ")?,
        }
        f.write_str(&self.reason)
    }
}

impl std::error::Error for ShutdownError {}

type StopReply = mpsc::Sender<Result<(), ShutdownError>>;

enum Command {
    Open(SocketAddr, mpsc::Sender<Result<SocketAddr, NetError>>),
    // No reply means the owner is gone. Make one final attempt if still running,
    // or release an already failed world without silently attempting another save.
    Stop(Option<StopReply>),
}

#[derive(Resource)]
pub(crate) struct ServerRuntime {
    commands: Mutex<mpsc::Receiver<Command>>,
    stopping: Option<StopReply>,
}

impl ServerRuntime {
    /// Runs control requests on the simulation thread, including save-on-exit observers.
    fn receive(
        mut runtime: ResMut<'_, Self>,
        mut transport: ResMut<'_, ServerTransport>,
        mut exit: MessageWriter<'_, AppExit>,
    ) {
        let runtime = &mut *runtime;
        let rx = runtime
            .commands
            .get_mut()
            .unwrap_or_else(|e| e.into_inner());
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
                Command::Stop(reply) => {
                    // Stop admitting new gameplay before taking the final simulation snapshot.
                    runtime.stopping = reply;
                    transport.host().shutdown();
                    exit.write(AppExit::Success);
                    break;
                },
            }
        }
    }

    /// Report the refusal before parking this thread. A second stop requests a retry,
    /// whereas dropping the handle releases the paused simulation without saving again.
    fn retry_after(&mut self, error: ShutdownError) -> bool {
        let Some(owner) = self.stopping.take() else {
            return false;
        };
        if owner.send(Err(error)).is_err() {
            return false;
        }
        let commands =
            self.commands.get_mut().unwrap_or_else(|e| e.into_inner());
        while let Ok(command) = commands.recv() {
            match command {
                Command::Stop(reply) => {
                    self.stopping = reply;
                    return self.stopping.is_some();
                },
                Command::Open(_, reply) => {
                    let _ = reply.send(Err(NetError::Disconnected));
                },
            }
        }
        false
    }

    /// Set the process exit status or return the failure to the host. While the player
    /// decides, keep the exact simulation frozen here, including dirty chunks and players.
    pub(crate) fn finish(world: &mut World) {
        let mut runtime = world.remove_resource::<Self>();
        while let Some(save) = world.get_resource::<WorldSave>() {
            // A missing result means the chunk barrier never reached the publisher.
            let reason = match world
                .get_resource::<ExitCheckpoint>()
                .and_then(|exit| exit.0.as_ref())
            {
                Some(Ok(_)) => break,
                Some(Err(error)) => error.to_string(),
                None => "Final chunk write did not complete".into(),
            };
            let error = ShutdownError {
                last_generation: save.checkpoint_generation(),
                reason,
            };
            tracing::error!("server shutdown: {}", error);
            if !runtime
                .as_mut()
                .is_some_and(|server| server.retry_after(error))
            {
                // Dedicated servers and explicit discards have no caller awaiting a retry.
                let mut exits = world.resource_mut::<Messages<AppExit>>();
                // Bevy returns the first error. Appending another message would leave
                // Ctrl+C indistinguishable from a normal 130. Preserve unrelated fatal codes.
                for exit in exits.get_cursor().read_mut(&mut exits) {
                    if exit.is_success() || *exit == AppExit::from_code(130) {
                        *exit = AppExit::error();
                    }
                }
                return;
            }
            // Retry through both real save observers without advancing a simulation tick.
            world.insert_resource(ExitCheckpoint::default());
            world.trigger(SaveWorld { wait: true });
            world.flush();
        }
        // An in-memory server has no checkpoint to acknowledge.
        if let Some(reply) = runtime.and_then(|server| server.stopping) {
            let _ = reply.send(Ok(()));
        }
    }
}

/// Keeps the independent simulation alive until shutdown or drop.
#[derive(Resource)]
pub struct ServerHandle {
    commands: mpsc::Sender<Command>,
    worker: Option<JoinHandle<AppExit>>,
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
                    app.insert_resource(ServerRuntime {
                        commands: Mutex::new(rx),
                        stopping: None,
                    })
                    .add_systems(First, ServerRuntime::receive);
                    if ready.send(Ok(())).is_ok() {
                        return app.run();
                    }
                    AppExit::error()
                },
                Err(error) => {
                    let _ = ready.send(Err(error));
                    AppExit::error()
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

    /// Stop networking and wait for the final publish. On failure, call again to retry
    /// the frozen simulation, or explicitly discard it after notifying the player.
    pub fn shutdown(&mut self) -> Result<(), ShutdownError> {
        self.addr = None;
        let stopped = || ShutdownError {
            last_generation: None,
            reason: "Server stopped without confirming the final save".into(),
        };
        let (reply, result) = mpsc::channel();
        self.commands
            .send(Command::Stop(Some(reply)))
            .map_err(|_closed| stopped())?;
        result.recv().map_err(|_closed| stopped())??;
        let worker = self.worker.take().ok_or_else(stopped)?;
        if !worker.join().is_ok_and(|exit| exit.is_success()) {
            return Err(stopped());
        }
        Ok(())
    }
}

impl Drop for ServerHandle {
    /// Dropping a failed handle is an explicit discard. A still-running server makes
    /// its usual final attempt, with no interactive owner left to request a retry.
    fn drop(&mut self) {
        if let Some(worker) = self.worker.take() {
            let _ = self.commands.send(Command::Stop(None));
            if worker.join().is_err() {
                tracing::error!("server thread panicked during shutdown");
            }
        }
    }
}
