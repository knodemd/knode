//! Where remote access plugs into the service ([`RemoteAccess`]), and what it may ask of it
//! ([`RemoteHost`]).
//!
//! The HTTP server and its sign-in live in the `knode-remote` crate, which needs the MCP server
//! and so cannot be a dependency of this one. The service starts it, stops it and hands it the
//! `remote.*` methods, which are for people only. It reads and writes notes as any other agent
//! does: over the socket, with the key of the connection.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};

use serde_json::Value;

use crate::auth::{Session, dispatch};
use crate::paths::SOCKET_FILE;
use crate::protocol::{RpcError, codes};
use crate::server::State;

/// Remote access, run inside Knode Service.
pub trait RemoteAccess: Send + Sync {
    /// The service is running: start listening if remote access is on. Blocking.
    fn start(&self, host: Arc<dyn RemoteHost>);
    /// Answers a `remote.*` method for the person. Blocking.
    fn call(&self, method: &str, params: Value) -> Result<Value, RpcError>;
    /// The service is stopping: stop listening. Blocking.
    fn stop(&self);
}

/// What remote access may ask of the service it runs in.
pub trait RemoteHost: Send + Sync {
    /// The Knode home.
    fn home(&self) -> PathBuf;
    /// The socket agents connect to.
    fn socket(&self) -> PathBuf {
        self.home().join(SOCKET_FILE)
    }
    /// Runs a method as the person who owns the Knode home, such as `agents.add`.
    fn call(&self, method: &str, params: Value) -> Result<Value, RpcError>;
    /// Whether a key, by its fingerprint, is known on this machine and not revoked.
    fn key_is_valid(&self, fingerprint: &str) -> bool;
}

/// The service as remote access sees it. It does not keep the service alive.
pub(crate) struct Host {
    home: PathBuf,
    state: Weak<State>,
}

impl Host {
    pub fn new(home: &Path, state: &Arc<State>) -> Self {
        Host {
            home: home.to_path_buf(),
            state: Arc::downgrade(state),
        }
    }
}

impl RemoteHost for Host {
    fn home(&self) -> PathBuf {
        self.home.clone()
    }

    fn call(&self, method: &str, params: Value) -> Result<Value, RpcError> {
        let state = self
            .state
            .upgrade()
            .ok_or_else(|| RpcError::new(codes::INTERNAL_ERROR, "Knode Service is stopping"))?;
        dispatch(&state, &Session::Person, method, params)
    }

    fn key_is_valid(&self, fingerprint: &str) -> bool {
        self.state
            .upgrade()
            .is_some_and(|state| state.auth.key_is_valid(fingerprint))
    }
}
