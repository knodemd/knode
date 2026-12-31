//! The service: one process that opens spaces and serves them on a Unix socket.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::future::Future;
use std::io;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::os::unix::net::UnixListener as StdUnixListener;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use knode_format::{ChangeId, ChangeOp, NewNode, NodeId, Provenance, Space, actions, link_kinds};
use knode_vault::{LiveFolder, PullReport};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::unix::OwnedReadHalf;
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{broadcast, mpsc, oneshot};
use tokio::task::JoinSet;

use crate::Result;
use crate::auth::{self, Auth, Session};
use crate::capture::{CaptureOptions, CaptureTask, Routes};
use crate::lock::InstanceLock;
use crate::paths::{LOCK_FILE, SOCKET_FILE, knode_home};
use crate::protocol::*;
use crate::remote::{Host, RemoteAccess};
use crate::search::{Index, IndexOptions};
pub(crate) use sources::known_spaces;

use crate::devices::{DevicesOptions, DevicesRuntime};
use crate::sources::{Registry, SourcesOptions, SourcesTask};
use crate::spaces::{self, SpaceEvent, SpaceEventKind};
use crate::sync::{SyncOptions, SyncRuntime};

mod calendar;
mod devices;
mod import;
mod maps;
mod moving;
mod photos;
mod photos_library;
mod recordings;
mod sources;
mod storage;
mod sync;

/// How many changes a subscribed connection may fall behind before it gets `lagged`.
const CHANGE_BUFFER: usize = 1024;
/// How many outgoing messages wait for a slow connection.
const OUTBOX: usize = 256;
/// How many `activity` notices a connection may fall behind before the oldest are dropped. They
/// have their own feed, so a burst of reads never makes a connection miss a change.
const ACTIVITY_BUFFER: usize = 64;
/// How long a node one agent read is not announced again for that agent.
const ACTIVITY_QUIET: std::time::Duration = std::time::Duration::from_secs(1);
/// How often the service writes the live Markdown folders whose changes are due.
const LIVE_TICK: std::time::Duration = std::time::Duration::from_secs(1);
/// How often the service checks that its socket is still there. A service whose socket was
/// removed cannot be reached, so it stops.
const SOCKET_CHECK: std::time::Duration = std::time::Duration::from_secs(5);
/// How often the service counts the days of the files people discarded in the open spaces, and
/// frees those whose days are over ([`Space::free_expired`]).
const FREE_TICK: std::time::Duration = std::time::Duration::from_secs(10 * 60);

/// Where the service keeps its socket and lock, and whether it captures conversations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    /// The Knode home. The socket is `service.sock` and the lock `service.lock` inside it.
    pub home: PathBuf,
    /// Capture of agent conversations into the spaces, or `None` for no capture.
    pub capture: Option<CaptureOptions>,
    /// Indexing of the open spaces for search by meaning, or `None` for search by words only.
    pub index: Option<IndexOptions>,
    /// Running the connectors switched on in the spaces, or `None` for none. `sources.*`
    /// answers either way.
    pub sources: Option<SourcesOptions>,
    /// Sync of the spaces the person chose, or `None` for none. Nothing syncs until they set it
    /// up.
    pub sync: Option<SyncOptions>,
    /// How it runs a server for the person's devices, when they ask for one. Only with sync.
    pub devices: DevicesOptions,
}

impl Config {
    /// A service in this Knode home, without capture.
    pub fn new(home: impl Into<PathBuf>) -> Self {
        Config {
            home: home.into(),
            capture: None,
            index: None,
            sources: None,
            sync: None,
            devices: DevicesOptions::default(),
        }
    }

    /// A service in the default Knode home (see [`knode_home`](crate::knode_home)) that
    /// captures conversations, indexes spaces for search by meaning and runs the connectors of
    /// the spaces as `config.toml` says. This is `knode service run`.
    pub fn from_env() -> Result<Self> {
        Ok(Config::new(knode_home()?)
            .with_capture(CaptureOptions::default())
            .with_index(IndexOptions::default())
            .with_sources(SourcesOptions::default())
            .with_sync(SyncOptions::default()))
    }

    /// The same service, syncing the spaces the person chose with these options.
    pub fn with_sync(mut self, options: SyncOptions) -> Self {
        self.sync = Some(options);
        self
    }

    /// The same service, with these options for the server of the person's devices.
    pub fn with_devices(mut self, options: DevicesOptions) -> Self {
        self.devices = options;
        self
    }

    /// The same service, running the connectors switched on in the spaces with these options,
    /// while `sources` and `capture` are on in `config.toml`.
    pub fn with_sources(mut self, options: SourcesOptions) -> Self {
        self.sources = Some(options);
        self
    }

    /// The same service, indexing the open spaces for search by meaning with these options,
    /// while `embeddings` is on in `config.toml`. Builds without the `semantic` feature search
    /// by words only.
    pub fn with_index(mut self, options: IndexOptions) -> Self {
        self.index = Some(options);
        self
    }

    /// The same service, capturing conversations with these options.
    pub fn with_capture(mut self, options: CaptureOptions) -> Self {
        self.capture = Some(options);
        self
    }

    /// The socket the service listens on.
    pub fn socket_path(&self) -> PathBuf {
        self.home.join(SOCKET_FILE)
    }

    /// The lock file that keeps a second service from starting.
    pub fn lock_path(&self) -> PathBuf {
        self.home.join(LOCK_FILE)
    }
}

/// Runs Knode Service in this thread until it receives SIGTERM or SIGINT. This is
/// `knode service run`.
///
/// Fails at once with [`Error::AlreadyRunning`](crate::Error::AlreadyRunning) when another
/// service runs in the same Knode home. On the way out it removes the socket and releases the
/// lock.
pub fn run(config: Config) -> Result<()> {
    run_with(config, None)
}

/// [`run`], with remote access when it is given.
pub fn run_with(config: Config, remote: Option<Arc<dyn RemoteAccess>>) -> Result<()> {
    let mut bound = Bound::bind(&config)?;
    bound.remote = remote;
    let runtime = runtime()?;
    eprintln!(
        "Knode Service {} listening on {}",
        crate::version(),
        bound.socket.display()
    );
    runtime.block_on(async move {
        let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
        let shutdown = async move {
            tokio::select! {
                _ = term.recv() => {}
                _ = tokio::signal::ctrl_c() => {}
            }
        };
        serve(bound, shutdown).await
    })?;
    eprintln!("Knode Service stopped");
    Ok(())
}

/// Starts Knode Service on a background thread and returns once it is listening. Used by
/// tests and by apps that embed the service. The service stops when the handle is stopped or
/// dropped.
pub fn start(config: Config) -> Result<ServiceHandle> {
    start_with(config, None)
}

/// [`start`], with remote access when it is given.
pub fn start_with(config: Config, remote: Option<Arc<dyn RemoteAccess>>) -> Result<ServiceHandle> {
    let mut bound = Bound::bind(&config)?;
    bound.remote = remote;
    let socket = bound.socket.clone();
    let runtime = runtime()?;
    let (stop, stopped) = oneshot::channel::<()>();
    let thread = thread::Builder::new()
        .name("knode-service".into())
        .spawn(move || {
            runtime.block_on(serve(bound, async move {
                let _ = stopped.await;
            }))
        })?;
    Ok(ServiceHandle {
        socket,
        stop: Some(stop),
        thread: Some(thread),
    })
}

/// A service started with [`start`].
#[derive(Debug)]
pub struct ServiceHandle {
    socket: PathBuf,
    stop: Option<oneshot::Sender<()>>,
    thread: Option<thread::JoinHandle<io::Result<()>>>,
}

impl ServiceHandle {
    /// The socket the service listens on.
    pub fn socket_path(&self) -> &Path {
        &self.socket
    }

    /// Stops the service and waits until it has closed every space and released the lock.
    pub fn stop(mut self) -> Result<()> {
        self.shutdown()
    }

    fn shutdown(&mut self) -> Result<()> {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(thread) = self.thread.take() {
            thread
                .join()
                .map_err(|_| io::Error::other("the service thread panicked"))??;
        }
        Ok(())
    }
}

impl Drop for ServiceHandle {
    fn drop(&mut self) {
        let _ = self.shutdown();
    }
}

fn runtime() -> io::Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_multi_thread()
        .thread_name("knode-service")
        .enable_all()
        .build()
}

/// The lock and the listening socket, taken before the runtime starts so that errors come back
/// to the caller at once.
struct Bound {
    lock: InstanceLock,
    listener: StdUnixListener,
    socket: PathBuf,
    home: PathBuf,
    capture: Option<CaptureOptions>,
    index: Option<IndexOptions>,
    sources: Option<SourcesOptions>,
    sync: Option<SyncOptions>,
    devices: DevicesOptions,
    auth: Auth,
    remote: Option<Arc<dyn RemoteAccess>>,
}

impl Bound {
    fn bind(config: &Config) -> Result<Self> {
        crate::paths::check_socket_path(&config.socket_path())?;
        if !config.home.exists() {
            fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(&config.home)?;
        }
        let lock = InstanceLock::acquire(&config.lock_path())?;
        let auth = Auth::load(&config.home)?;
        // Holding the lock means no other service is running: a socket left here is stale.
        let socket = config.socket_path();
        match fs::remove_file(&socket) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        let listener = StdUnixListener::bind(&socket)?;
        fs::set_permissions(&socket, fs::Permissions::from_mode(0o600))?;
        listener.set_nonblocking(true)?;
        Ok(Bound {
            lock,
            listener,
            socket,
            home: config.home.clone(),
            capture: config.capture.clone(),
            index: config.index.clone(),
            sources: config.sources.clone(),
            sync: config.sync.clone(),
            devices: config.devices.clone(),
            auth,
            remote: None,
        })
    }
}

/// Accepts connections until `shutdown` completes, then closes them, removes the socket and
/// releases the lock.
async fn serve(bound: Bound, shutdown: impl Future<Output = ()>) -> io::Result<()> {
    let Bound {
        lock,
        listener,
        socket,
        home,
        capture,
        index,
        sources,
        sync,
        devices,
        auth,
        remote,
    } = bound;
    let listener = UnixListener::from_std(listener)?;
    let (connectors, contacts) = match &sources {
        Some(options) => (options.connectors.clone(), options.contacts.clone()),
        None => {
            let contacts = Arc::new(crate::sources::ContactBook::new());
            (crate::sources::builtin_connectors_with(&contacts), contacts)
        }
    };
    let registry = Arc::new(Registry::with_contacts(&home, connectors, contacts));
    let state = Arc::new(State::new(auth, registry));
    if let Some(remote) = remote {
        let host = Arc::new(Host::new(&home, &state));
        let _ = state.remote.set(remote.clone());
        tokio::task::spawn_blocking(move || remote.start(host)).await?;
    }
    let index = index.and_then(|options| state.index.start(state.clone(), &home, options));
    let sources = match sources {
        Some(options) => Some(SourcesTask::start(state.clone(), home.clone(), options)?),
        None => None,
    };
    let sync = match sync {
        Some(options) => Some(SyncRuntime::start(&state, home.clone(), options)?),
        None => None,
    };
    if let Some(sync) = &sync {
        let devices = DevicesRuntime::start(&home, sync.clone(), devices);
        state.set_devices(Some(Arc::new(devices)));
    }
    let capture = match capture {
        Some(options) => Some(CaptureTask::start(state.clone(), home, options)?),
        None => None,
    };
    let mut connections = JoinSet::new();
    let mut check = tokio::time::interval(SOCKET_CHECK);
    let mut live = tokio::time::interval(LIVE_TICK);
    live.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut flushing: Option<tokio::task::JoinHandle<()>> = None;
    let mut free = tokio::time::interval(FREE_TICK);
    free.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut freeing: Option<tokio::task::JoinHandle<()>> = None;
    tokio::pin!(shutdown);
    loop {
        tokio::select! {
            _ = &mut shutdown => break,
            _ = live.tick() => {
                // One flush at a time: a slow folder never piles up work.
                if flushing.as_ref().is_none_or(|f| f.is_finished()) {
                    let state = state.clone();
                    flushing = Some(tokio::task::spawn_blocking(move || state.flush_live(false)));
                }
            }
            _ = free.tick() => {
                if freeing.as_ref().is_none_or(|f| f.is_finished()) {
                    let state = state.clone();
                    freeing = Some(tokio::task::spawn_blocking(move || state.free_expired()));
                }
            }
            _ = check.tick() => {
                if !socket.exists() {
                    eprintln!("Knode Service: {} was removed; stopping", socket.display());
                    break;
                }
            }
            accepted = listener.accept() => match accepted {
                Ok((stream, _)) => {
                    connections.spawn(connection(stream, state.clone()));
                }
                Err(e) => {
                    eprintln!("Knode Service: accept failed: {e}");
                    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                }
            },
            Some(_) = connections.join_next(), if !connections.is_empty() => {}
        }
    }
    drop(listener);
    // Before the socket goes, so who waits for that knows that nothing is public any more.
    if let Some(remote) = state.remote.get().cloned() {
        tokio::task::spawn_blocking(move || remote.stop()).await?;
    }
    let _ = fs::remove_file(&socket);
    connections.shutdown().await;
    // Indexing and capture hold spaces open: stop them before the spaces close.
    if let Some(index) = index {
        tokio::task::spawn_blocking(move || index.stop()).await?;
    }
    if let Some(capture) = capture {
        tokio::task::spawn_blocking(move || capture.stop()).await?;
    }
    if let Some(sources) = sources {
        tokio::task::spawn_blocking(move || sources.stop()).await?;
    }
    if let Some(devices) = state.devices() {
        tokio::task::spawn_blocking(move || devices.shut_down()).await?;
    }
    state.set_devices(None);
    if let Some(sync) = sync {
        tokio::task::spawn_blocking(move || sync.shut_down()).await?;
    }
    state.set_sync(None);
    if let Some(flushing) = flushing {
        let _ = flushing.await;
    }
    if let Some(freeing) = freeing {
        let _ = freeing.await;
    }
    // Writes already running finish in their blocking threads; wait for them before closing
    // the spaces and releasing the lock. Live Markdown folders are written one last time.
    tokio::task::spawn_blocking(move || state.close()).await?;
    drop(lock);
    Ok(())
}

/// Each open space, by canonical path.
type OpenSpaces = HashMap<PathBuf, Arc<Mutex<Space>>>;

/// Which folder a package is, whatever its path: its device and inode.
fn folder_id(path: &Path) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    fs::metadata(path).ok().map(|m| (m.dev(), m.ino()))
}

/// What subscribed connections hear about.
#[derive(Debug, Clone)]
pub(crate) enum Notice {
    /// A node changed: `changed`.
    Node(Change),
    /// A space was renamed, or its settings or folders changed: `space`.
    Space(SpaceEvent),
}

impl Notice {
    fn space(&self) -> &Path {
        match self {
            Notice::Node(change) => &change.space,
            Notice::Space(event) => &event.space,
        }
    }
}

/// What every connection shares: the open spaces and the change feed.
pub(crate) struct State {
    /// Each open space, by canonical path. A space is only used with its mutex held, so writes
    /// to one space happen one at a time, in one place.
    spaces: Mutex<OpenSpaces>,
    /// The folder each open space was when it was opened, by canonical path. Locked after
    /// `spaces`, and never held while another lock is taken.
    folder_ids: Mutex<HashMap<PathBuf, Option<(u64, u64)>>>,
    changes: broadcast::Sender<Notice>,
    /// What agents read, for the person: a feed of its own, so it never crowds out a change.
    activity: broadcast::Sender<Activity>,
    /// When each node was last announced as read, by agent and space, to announce it once per
    /// [`ACTIVITY_QUIET`].
    reads: Mutex<HashMap<(String, PathBuf, NodeId), std::time::Instant>>,
    clients: AtomicU64,
    next_client: AtomicU64,
    connections: Mutex<BTreeMap<u64, ConnectedClient>>,
    /// Set when the service is stopping: no space opens after that.
    closing: AtomicBool,
    /// The space conversations are captured into, while capture runs.
    capturing: Mutex<Option<PathBuf>>,
    /// Wakes capture up to read the folders and settings of the spaces again.
    capture_wake: Mutex<Option<std::sync::mpsc::Sender<()>>>,
    /// Where captured conversations go. Locked after a space, never before one.
    routes: Mutex<Routes>,
    /// Counts the changes clients made to the routes, so capture never overwrites one with
    /// folders it read before it.
    routes_generation: AtomicU64,
    /// The owner token, the agents of this machine and the access log.
    pub(crate) auth: Auth,
    /// The live Markdown folder of each open space that has one, by canonical path of the
    /// space. Always locked after the space, never before.
    live: Mutex<HashMap<PathBuf, LiveFolder>>,
    /// The Loro documents of the bodies edited together, in every space. Always locked after
    /// the space and after `live`, never before either: a live folder merges the bodies edited
    /// in it through them.
    docs: Mutex<knode_sync::Docs>,
    /// Search by meaning: the index of the open spaces.
    pub(crate) index: Index,
    /// The connectors, and what they did on this machine. Locked after a space, never before.
    sources: Arc<Registry>,
    /// Remote access, when the program that runs the service has it.
    remote: std::sync::OnceLock<Arc<dyn RemoteAccess>>,
    /// Wakes the runtime of the sources up, while it runs.
    sources_wake: Mutex<Option<std::sync::mpsc::Sender<crate::sources::runtime::Wake>>>,
    /// Sync, while it runs.
    sync: Mutex<Option<Arc<SyncRuntime>>>,
    /// The devices of the person, while sync runs.
    devices: Mutex<Option<Arc<DevicesRuntime>>>,
}

impl State {
    fn new(auth: Auth, sources: Arc<Registry>) -> Self {
        State {
            sources,
            remote: std::sync::OnceLock::new(),
            sources_wake: Mutex::new(None),
            sync: Mutex::new(None),
            devices: Mutex::new(None),
            auth,
            spaces: Mutex::new(HashMap::new()),
            folder_ids: Mutex::new(HashMap::new()),
            changes: broadcast::channel(CHANGE_BUFFER).0,
            activity: broadcast::channel(ACTIVITY_BUFFER).0,
            reads: Mutex::new(HashMap::new()),
            clients: AtomicU64::new(0),
            next_client: AtomicU64::new(1),
            connections: Mutex::new(BTreeMap::new()),
            closing: AtomicBool::new(false),
            capturing: Mutex::new(None),
            capture_wake: Mutex::new(None),
            routes: Mutex::new(Routes::default()),
            routes_generation: AtomicU64::new(0),
            live: Mutex::new(HashMap::new()),
            docs: Mutex::new(knode_sync::Docs::new()),
            index: Index::new(),
        }
    }

    /// The Loro documents, locked. Lock the space first.
    pub(crate) fn docs(&self) -> MutexGuard<'_, knode_sync::Docs> {
        lock_ignoring_poison(&self.docs)
    }

    /// The open space at `path`, opening it the first time, and again when the package there is
    /// another one: a space that was renamed or deleted, with its grants, must not answer for
    /// the one now at its path.
    pub(crate) fn space(&self, path: &Path) -> Result<Arc<Mutex<Space>>, RpcError> {
        require_absolute(path)?;
        let key = fs::canonicalize(path)
            .map_err(|_| RpcError::from(knode_format::Error::NotASpace(path.to_path_buf())))?;
        let mut spaces = self.open_spaces()?;
        let folder = folder_id(&key);
        if let Some(space) = spaces.get(&key)
            && lock_ignoring_poison(&self.folder_ids).get(&key) == Some(&folder)
        {
            return Ok(space.clone());
        }
        let space = Arc::new(Mutex::new(Space::open(&key)?));
        // Hold the space while its live folder catches up, so no change is made before.
        let mut guard = lock_ignoring_poison(&space);
        let replaced = spaces.insert(key.clone(), space.clone()).is_some();
        lock_ignoring_poison(&self.folder_ids).insert(key.clone(), folder);
        drop(spaces);
        if replaced {
            // Nothing kept of the old package goes into this one, a copy with its id included.
            lock_ignoring_poison(&self.live).remove(&key);
            self.docs().forget_space(&guard);
        }
        self.start_live(&mut guard);
        drop(guard);
        self.index.changed(&key);
        Ok(space)
    }

    /// The space open at `path` (canonical), without opening it.
    pub(crate) fn open_space(&self, path: &Path) -> Option<Arc<Mutex<Space>>> {
        self.open_spaces().ok()?.get(path).cloned()
    }

    /// Starts the live Markdown folder of an open space, if it has one, reading in the files
    /// edited in it and writing the whole space to it, or stops the one it had. Called with the
    /// space locked.
    fn start_live(&self, space: &mut Space) {
        let folder = match crate::markdown::live_folder(space) {
            Ok(folder) => folder,
            Err(e) => {
                eprintln!(
                    "Knode Service: cannot read the Markdown folder of {}: {e}",
                    space.path().display()
                );
                return;
            }
        };
        let mut live = lock_ignoring_poison(&self.live);
        let key = space.path().to_path_buf();
        if let Some(mut old) = live.remove(&key) {
            if folder.path.as_deref() == Some(old.dir()) {
                live.insert(key, old);
                return;
            }
            if let Err(e) = old.flush(space) {
                eprintln!(
                    "Knode Service: cannot write the Markdown folder {}: {e}",
                    old.dir().display()
                );
            }
        }
        let Some(dir) = folder.path else {
            return;
        };
        if let Some(warning) = &folder.warning {
            eprintln!("Knode Service: {warning}");
        }
        let mark = last_change(space).unwrap_or_default();
        let started = crate::markdown::start_live_folder(space, &dir, &mut self.docs());
        match started {
            Ok((folder, report)) => {
                live.insert(key, folder);
                drop(live);
                self.notify_pull(space, mark, &dir, &report);
            }
            Err(e) => eprintln!(
                "Knode Service: cannot write the Markdown folder {}: {e}",
                dir.display()
            ),
        }
    }

    /// Announces the changes a live Markdown folder read in since `mark`.
    fn notify_pull(&self, space: &Space, mark: ChangeId, dir: &Path, report: &PullReport) {
        crate::markdown::log_pull(dir, report);
        if report.changes.is_empty() {
            return;
        }
        if let Err(e) = self.notify_since(space, mark) {
            eprintln!("Knode Service: {e:?}");
        }
        for id in &report.marked {
            self.notify(space, *id, ChangeKind::Update);
        }
        // Bodies merged through their documents, with their versions, for open editors.
        for body in &report.bodies {
            let mut change = Change::new(space.path().to_path_buf(), body.id, ChangeKind::Update);
            change.version = Some(body.version.to_json());
            change.by = Some(body.by.clone());
            change.update = Some(BASE64.encode(&body.update));
            self.send_change(change);
        }
    }

    /// Reads the edits made in the live Markdown folders and writes the changes made in Knode to
    /// them: those that are due, or all of them with `all`. A failed write keeps its changes for
    /// the next time.
    fn flush_live(&self, all: bool) {
        let keys: Vec<PathBuf> = lock_ignoring_poison(&self.live).keys().cloned().collect();
        for key in keys {
            let Some(space) = lock_ignoring_poison(&self.spaces).get(&key).cloned() else {
                continue;
            };
            let mut space = lock_ignoring_poison(&space);
            let mut live = lock_ignoring_poison(&self.live);
            let Some(folder) = live.get_mut(&key) else {
                continue;
            };
            let mark = last_change(&space).unwrap_or_default();
            let dir = folder.dir().to_path_buf();
            let owner = crate::markdown::folder_owner();
            let result = folder.tick_with(&mut space, &owner, all, &mut self.docs());
            drop(live);
            match result {
                Ok(report) => self.notify_pull(&space, mark, &dir, &report),
                Err(e) => {
                    eprintln!(
                        "Knode Service: cannot sync the Markdown folder {}: {e}",
                        dir.display()
                    );
                    // What was read before the failure is announced too.
                    let _ = self.notify_since(&space, mark);
                }
            }
        }
    }

    /// Frees the discarded files whose days are over in every open space.
    fn free_expired(&self) {
        let spaces: Vec<_> = lock_ignoring_poison(&self.spaces)
            .values()
            .cloned()
            .collect();
        for space in spaces {
            let mut space = lock_ignoring_poison(&space);
            let system = Provenance::system();
            if let Err(e) = space.free_expired(knode_format::Timestamp::now(), &system) {
                eprintln!(
                    "Knode Service: cannot free the discarded files of {}: {e}",
                    space.path().display()
                );
            }
        }
    }

    /// The map of open spaces, locked, unless the service is stopping.
    fn open_spaces(&self) -> Result<MutexGuard<'_, OpenSpaces>, RpcError> {
        let spaces = lock_ignoring_poison(&self.spaces);
        if self.closing.load(Ordering::SeqCst) {
            return Err(RpcError::new(
                codes::INTERNAL_ERROR,
                "Knode Service is stopping",
            ));
        }
        Ok(spaces)
    }

    /// Stops opening spaces and closes the open ones, waiting for writes in progress, after
    /// writing what is left to their live Markdown folders.
    fn close(&self) {
        self.flush_live(true);
        let spaces = {
            let mut spaces = lock_ignoring_poison(&self.spaces);
            self.closing.store(true, Ordering::SeqCst);
            std::mem::take(&mut *spaces)
        };
        for space in spaces.into_values() {
            drop(lock_ignoring_poison(&space));
        }
    }

    fn create_space(&self, path: &Path, name: &str) -> Result<SpaceInfo, RpcError> {
        require_absolute(path)?;
        let mut spaces = self.open_spaces()?;
        drop(Space::create(path, name)?);
        let key = fs::canonicalize(path).map_err(knode_format::Error::from)?;
        let space = Space::open(&key)?;
        let info = SpaceInfo::of(&space)?;
        let folder = folder_id(&key);
        let replaced = spaces
            .insert(key.clone(), Arc::new(Mutex::new(space)))
            .is_some();
        lock_ignoring_poison(&self.folder_ids).insert(key.clone(), folder);
        drop(spaces);
        if replaced {
            lock_ignoring_poison(&self.live).remove(&key);
        }
        Ok(info)
    }

    fn notify(&self, space: &Space, node_id: NodeId, op: ChangeKind) {
        self.notify_path(space.path(), node_id, op);
    }

    /// Announces a change to the space opened at `space`.
    pub(crate) fn notify_path(&self, space: &Path, node_id: NodeId, op: ChangeKind) {
        self.send_change(Change::new(space.to_path_buf(), node_id, op));
    }

    /// Announces a change, which may carry the version of a body's document.
    pub(crate) fn send_change(&self, change: Change) {
        if let Some(folder) = lock_ignoring_poison(&self.live).get_mut(&change.space) {
            let op = match change.op {
                ChangeKind::Create => ChangeOp::Create,
                ChangeKind::Delete => ChangeOp::Delete,
                ChangeKind::Update | ChangeKind::Link | ChangeKind::Unlink => ChangeOp::Update,
            };
            folder.record(change.node_id, op);
        }
        self.index.changed(&change.space);
        // No receivers is not an error: nobody is subscribed.
        let _ = self.changes.send(Notice::Node(change));
    }

    /// Announces that an agent read nodes of a space, for the person watching. A node the same
    /// agent read less than [`ACTIVITY_QUIET`] ago is left out, and nothing is sent when no node
    /// is left, so an agent reading in a loop sends at most one notice per node per interval.
    pub(crate) fn notify_activity(&self, mut activity: Activity) {
        if self.activity.receiver_count() == 0 {
            return;
        }
        let now = std::time::Instant::now();
        {
            let mut reads = lock_ignoring_poison(&self.reads);
            reads.retain(|_, at| now.duration_since(*at) < ACTIVITY_QUIET);
            activity.nodes.retain(|node| {
                let key = (activity.agent.clone(), activity.space.clone(), *node);
                if reads.contains_key(&key) {
                    return false;
                }
                reads.insert(key, now);
                true
            });
        }
        if !activity.nodes.is_empty() {
            let _ = self.activity.send(activity);
        }
    }

    /// Announces that a space was renamed, or that its settings or folders changed. Capture
    /// reads the folders and settings again.
    pub(crate) fn notify_space(
        &self,
        space: &Space,
        what: SpaceEventKind,
        detail: impl FnOnce(&mut SpaceEvent),
    ) {
        let mut event = SpaceEvent {
            space: space.path().to_path_buf(),
            what,
            name: None,
            key: None,
            folder: None,
            link_kind: None,
            view: None,
        };
        detail(&mut event);
        if matches!(what, SpaceEventKind::Settings | SpaceEventKind::Folders) {
            self.reroute(space);
            self.wake_capture();
        }
        let _ = self.changes.send(Notice::Space(event));
    }

    /// Where captured conversations go.
    pub(crate) fn routes(&self) -> MutexGuard<'_, Routes> {
        lock_ignoring_poison(&self.routes)
    }

    /// How many times clients changed the routes.
    pub(crate) fn routes_generation(&self) -> u64 {
        self.routes_generation.load(Ordering::SeqCst)
    }

    /// Replaces the routes with those capture read, unless a client changed them since
    /// `generation`. Returns whether they were replaced.
    pub(crate) fn set_routes(&self, routes: Routes, generation: u64) -> bool {
        let mut current = self.routes();
        if self.routes_generation() != generation {
            return false;
        }
        *current = routes;
        true
    }

    /// Reads the folders and settings of a space again into the routes, after a client
    /// changed them: capture follows the change before the client hears back. Called with the
    /// space locked.
    pub(crate) fn reroute(&self, space: &Space) {
        let mut routes = self.routes();
        self.routes_generation.fetch_add(1, Ordering::SeqCst);
        if let Err(e) = routes.replace(space) {
            eprintln!(
                "Knode Service: cannot read the folders of {}: {e}",
                space.path().display()
            );
        }
    }

    /// Asks capture to read the folders and settings of the spaces again now.
    pub(crate) fn wake_capture(&self) {
        if let Some(wake) = lock_ignoring_poison(&self.capture_wake).as_ref() {
            let _ = wake.send(());
        }
    }

    /// Where [`State::wake_capture`] sends its wake-ups, or `None` when capture stops.
    pub(crate) fn set_capture_wake(&self, wake: Option<std::sync::mpsc::Sender<()>>) {
        *lock_ignoring_poison(&self.capture_wake) = wake;
    }

    /// Sync, while it runs.
    pub(crate) fn sync(&self) -> Option<Arc<SyncRuntime>> {
        lock_ignoring_poison(&self.sync).clone()
    }

    pub(crate) fn devices(&self) -> Option<Arc<DevicesRuntime>> {
        lock_ignoring_poison(&self.devices).clone()
    }

    pub(crate) fn set_devices(&self, devices: Option<Arc<DevicesRuntime>>) {
        *lock_ignoring_poison(&self.devices) = devices;
    }

    pub(crate) fn set_sync(&self, sync: Option<Arc<SyncRuntime>>) {
        *lock_ignoring_poison(&self.sync) = sync;
    }

    /// The connectors, and what they did on this machine.
    pub(crate) fn registry(&self) -> &Registry {
        &self.sources
    }

    /// Where [`State::wake_sources`] sends its wake-ups, or `None` when the runtime stops.
    pub(crate) fn set_sources_wake(
        &self,
        wake: Option<std::sync::mpsc::Sender<crate::sources::runtime::Wake>>,
    ) {
        *lock_ignoring_poison(&self.sources_wake) = wake;
    }

    /// Wakes the runtime of the sources up, if it runs.
    pub(crate) fn wake_sources(&self, wake: crate::sources::runtime::Wake) {
        if let Some(sender) = lock_ignoring_poison(&self.sources_wake).as_ref() {
            let _ = sender.send(wake);
        }
    }

    /// The canonical paths of the spaces the service has open.
    pub(crate) fn open_paths(&self) -> Vec<PathBuf> {
        let mut paths: Vec<PathBuf> = lock_ignoring_poison(&self.spaces).keys().cloned().collect();
        paths.sort();
        paths
    }

    /// Announces every node written by the changes made after `after`, oldest first: for the
    /// writes that touch many nodes, such as an undo or an import.
    pub(crate) fn notify_since(&self, space: &Space, after: ChangeId) -> Result<(), RpcError> {
        let mut changes = Vec::new();
        let mut before = None;
        'pages: loop {
            let page = space.changes(MAX_LIMIT, before)?;
            let Some(last) = page.last() else { break };
            before = Some(last.id);
            for change in page {
                if change.id <= after {
                    break 'pages;
                }
                changes.push(change);
            }
        }
        for change in changes.into_iter().rev() {
            let Some(detail) = space.change(change.id)? else {
                continue;
            };
            for version in &detail.versions {
                let op = match version.op {
                    ChangeOp::Create => ChangeKind::Create,
                    ChangeOp::Update => ChangeKind::Update,
                    ChangeOp::Delete => ChangeKind::Delete,
                };
                self.notify(space, version.node_id, op);
            }
            for link in &detail.links {
                let op = match link.op {
                    ChangeOp::Create => ChangeKind::Link,
                    _ => ChangeKind::Unlink,
                };
                self.notify(space, link.from, op);
            }
            if change.action == actions::NODE_PURGE {
                if let Ok(id) = NodeId::parse(&change.subject) {
                    self.notify(space, id, ChangeKind::Delete);
                }
            }
        }
        Ok(())
    }

    /// Records the space capture writes to, or that capture stopped.
    pub(crate) fn set_capturing(&self, space: Option<PathBuf>) {
        *lock_ignoring_poison(&self.capturing) = space;
    }

    pub(crate) fn status(&self) -> Status {
        let spaces = self.open_paths();
        let connections = {
            let connections = lock_ignoring_poison(&self.connections);
            connections.values().cloned().collect()
        };
        let capture = lock_ignoring_poison(&self.capturing).clone();
        let capture_waits = capture
            .as_deref()
            .is_some_and(|space| self.routes().waits(space));
        Status {
            version: crate::version().to_string(),
            pid: std::process::id(),
            spaces,
            clients: self.clients.load(Ordering::Relaxed),
            connections,
            capture,
            capture_waits,
            index: Some(self.index.status()),
        }
    }
}

pub(crate) fn lock_ignoring_poison<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

pub(crate) fn require_absolute(path: &Path) -> Result<(), RpcError> {
    if path.is_absolute() {
        Ok(())
    } else {
        Err(RpcError::invalid_params(format!(
            "space must be an absolute path: {}",
            path.display()
        )))
    }
}

pub(crate) fn require_absolute_dir(dir: &Path) -> Result<(), RpcError> {
    if dir.is_absolute() {
        Ok(())
    } else {
        Err(RpcError::invalid_params(format!(
            "dir must be an absolute path: {}",
            dir.display()
        )))
    }
}

/// The id of the newest change of the space, or 0 when it has none.
pub(crate) fn last_change(space: &Space) -> Result<ChangeId, RpcError> {
    Ok(space.changes(1, None)?.first().map_or(0, |c| c.id))
}

pub(crate) fn params<T: DeserializeOwned>(method: &str, params: Value) -> Result<T, RpcError> {
    let params = if params.is_null() {
        Value::Object(Map::new())
    } else {
        params
    };
    serde_json::from_value(params)
        .map_err(|e| RpcError::invalid_params(format!("invalid params for {method}: {e}")))
}

pub(crate) fn to_value(value: impl Serialize) -> Result<Value, RpcError> {
    serde_json::to_value(value).map_err(|e| RpcError::new(codes::INTERNAL_ERROR, e.to_string()))
}

/// Runs one method on the spaces. Blocking: called on a blocking thread.
pub(crate) fn call(state: &State, method: &str, raw: Value) -> Result<Value, RpcError> {
    match method {
        methods::SPACE_CREATE => {
            let p: SpaceCreateParams = params(method, raw)?;
            to_value(state.create_space(&p.space, &p.name)?)
        }
        methods::SPACE_OPEN => {
            let p: SpaceParams = params(method, raw)?;
            let space = state.space(&p.space)?;
            let space = lock_ignoring_poison(&space);
            to_value(SpaceInfo::of(&space)?)
        }
        methods::SPACE_RENAME => {
            let p: SpaceRenameParams = params(method, raw)?;
            let space = state.space(&p.space)?;
            let mut space = lock_ignoring_poison(&space);
            let before = space.manifest().name.clone();
            let info = spaces::rename(&mut space, &p.name, &p.by)?;
            if info.name != before {
                state.notify_space(&space, SpaceEventKind::Renamed, |e| {
                    e.name = Some(info.name.clone());
                });
            }
            to_value(info)
        }
        methods::SETTINGS_GET => {
            let p: SpaceParams = params(method, raw)?;
            let space = state.space(&p.space)?;
            let space = lock_ignoring_poison(&space);
            to_value(spaces::settings(&space)?)
        }
        methods::SETTINGS_SET => {
            let p: SettingsSetParams = params(method, raw)?;
            let space = state.space(&p.space)?;
            let mut space = lock_ignoring_poison(&space);
            let mark = last_change(&space)?;
            let changed = spaces::set_setting(&mut space, &p.key, p.value.as_deref(), &p.by)?;
            // Turning photo locations off rewrites the photos that had one.
            state.notify_since(&space, mark)?;
            if changed {
                state.notify_space(&space, SpaceEventKind::Settings, |e| {
                    e.key = Some(p.key.clone());
                });
            }
            to_value(spaces::settings(&space)?)
        }
        methods::FOLDERS_LIST => {
            let p: SpaceParams = params(method, raw)?;
            let space = state.space(&p.space)?;
            let space = lock_ignoring_poison(&space);
            to_value(spaces::folders(&space)?)
        }
        methods::FOLDERS_SET => {
            let p: FolderSetParams = params(method, raw)?;
            let space = state.space(&p.space)?;
            let mut space = lock_ignoring_poison(&space);
            let mark = last_change(&space)?;
            let folder = spaces::set_folder(&mut space, &p.folder, &p.by)?;
            if let Some(project) = folder.project.as_ref().filter(|p| p.created) {
                state.notify(&space, project.node.id, ChangeKind::Create);
            }
            if last_change(&space)? != mark {
                state.notify_space(&space, SpaceEventKind::Folders, |e| {
                    e.folder = Some(folder.folder.id.clone());
                });
            }
            to_value(folder)
        }
        methods::FOLDERS_REMOVE => {
            let p: FolderRemoveParams = params(method, raw)?;
            let space = state.space(&p.space)?;
            let mut space = lock_ignoring_poison(&space);
            let removed = spaces::remove_folder(&mut space, &p.id, &p.by)?;
            if removed {
                state.notify_space(&space, SpaceEventKind::Folders, |e| {
                    e.folder = Some(p.id.clone());
                });
            }
            to_value(removed)
        }
        methods::FOLDERS_OVERLAPS => {
            let p: FolderOverlapsParams = params(method, raw)?;
            let mut all = Vec::new();
            for path in &p.spaces {
                let space = state.space(path)?;
                let space = lock_ignoring_poison(&space);
                all.push(spaces::SpaceFolders::of(&space)?);
            }
            to_value(spaces::folder_overlaps(&all))
        }
        methods::NODE_CREATE => {
            let p: NodeCreateParams = params(method, raw)?;
            let space = state.space(&p.space)?;
            let mut space = lock_ignoring_poison(&space);
            let new = NewNode {
                kind: p.kind,
                title: p.title,
                body: p.body,
                tags: p.tags,
            };
            let node = match &p.project {
                Some(project) => space.create_node_in(new, project, &p.by)?,
                None => space.create_node(new, &p.by)?,
            };
            state.notify(&space, node.id, ChangeKind::Create);
            to_value(node)
        }
        methods::NODE_GET => {
            let p: NodeParams = params(method, raw)?;
            let space = state.space(&p.space)?;
            let space = lock_ignoring_poison(&space);
            to_value(space.get_node(&p.id)?)
        }
        methods::NODE_FIND_BY_TITLE => {
            let p: TitleParams = params(method, raw)?;
            let space = state.space(&p.space)?;
            let space = lock_ignoring_poison(&space);
            to_value(space.find_by_title(&p.title)?)
        }
        methods::NODE_UPDATE => {
            let p: NodeUpdateParams = params(method, raw)?;
            let space = state.space(&p.space)?;
            let mut space = lock_ignoring_poison(&space);
            // A new title rewrites `[[links]]` in the nodes that mention this one.
            let mut rewritten = Vec::new();
            if p.update.title.is_some() {
                for link in space.backlinks(&p.id)? {
                    if link.kind == link_kinds::MENTIONS
                        && link.from != p.id
                        && !rewritten.contains(&link.from)
                    {
                        rewritten.push(link.from);
                    }
                }
            }
            let before = space.get_node(&p.id)?;
            // A body goes through the node's document when it has one or the caller sent the
            // version it read; that write is announced with the document's version.
            let (node, body) = crate::coedit::update_node(
                state,
                &mut space,
                &p.id,
                p.update,
                p.version.as_deref(),
                p.base.as_deref(),
                &p.by,
            )?;
            let short_fields_changed = before.as_ref().is_none_or(|b| {
                (&b.title, &b.kind, &b.tags) != (&node.title, &node.kind, &node.tags)
            });
            let changed = match body {
                Some(_) => short_fields_changed,
                None => before.as_ref() != Some(&node),
            };
            if changed {
                state.notify(&space, node.id, ChangeKind::Update);
            }
            if before.as_ref() != Some(&node) {
                for id in rewritten {
                    state.notify(&space, id, ChangeKind::Update);
                }
            }
            let mut value = to_value(node)?;
            if let (Some(body), Value::Object(object)) = (body, &mut value) {
                object.insert("version".into(), Value::String(body.version));
                object.insert("seen".into(), Value::String(body.seen));
            }
            Ok(value)
        }
        methods::NODE_DELETE => {
            let p: NodeDeleteParams = params(method, raw)?;
            let space = state.space(&p.space)?;
            let mut space = lock_ignoring_poison(&space);
            space.delete_node(&p.id, &p.by)?;
            state.notify(&space, p.id, ChangeKind::Delete);
            Ok(Value::Null)
        }
        methods::LINK_CREATE => {
            let p: LinkCreateParams = params(method, raw)?;
            let space = state.space(&p.space)?;
            let mut space = lock_ignoring_poison(&space);
            let link = space.link(&p.from, &p.to, &p.kind, &p.by)?;
            state.notify(&space, p.from, ChangeKind::Link);
            to_value(link)
        }
        methods::LINK_DELETE => {
            let p: LinkDeleteParams = params(method, raw)?;
            let space = state.space(&p.space)?;
            let mut space = lock_ignoring_poison(&space);
            let by = p.by.unwrap_or_else(Provenance::system);
            let removed = space.unlink_by(&p.from, &p.to, &p.kind, &by)?;
            if removed {
                state.notify(&space, p.from, ChangeKind::Unlink);
            }
            to_value(removed)
        }
        methods::LINKS_FROM
        | methods::LINKS_BACK
        | methods::LINKS_UNRESOLVED
        | methods::HISTORY => {
            let p: NodeParams = params(method, raw)?;
            let space = state.space(&p.space)?;
            let space = lock_ignoring_poison(&space);
            match method {
                methods::LINKS_FROM => to_value(space.links_from(&p.id)?),
                methods::LINKS_BACK => to_value(space.backlinks(&p.id)?),
                methods::LINKS_UNRESOLVED => to_value(space.unresolved_links(&p.id)?),
                _ => to_value(space.history(&p.id)?),
            }
        }
        methods::SEARCH => crate::search::search(state, raw),
        methods::INDEX_STATUS => crate::search::index_status(state),
        methods::INDEX_RUN => crate::search::index_run(state, raw),
        methods::RECENT => {
            let p: RecentParams = params(method, raw)?;
            let space = state.space(&p.space)?;
            let space = lock_ignoring_poison(&space);
            to_value(space.recent(p.limit.min(MAX_LIMIT))?)
        }
        methods::PROJECTS => {
            let p: ProjectsParams = params(method, raw)?;
            let space = state.space(&p.space)?;
            let space = lock_ignoring_poison(&space);
            to_value(space.projects()?)
        }
        methods::SPACE_SET_UP => {
            let p: SpaceParams = params(method, raw)?;
            let space = state.space(&p.space)?;
            let space = lock_ignoring_poison(&space);
            let set_up = knode_vault::onboarding::setup_was_answered(&space)?;
            Ok(json!({ "set_up": set_up }))
        }
        methods::ONBOARDING_APPLY_INTO => {
            let p: OnboardingApplyIntoParams = params(method, raw)?;
            let space = state.space(&p.space)?;
            let mut space = lock_ignoring_poison(&space);
            let mark = last_change(&space)?;
            let capture = crate::spaces::capture_enabled(&space)?;
            let receipt = knode_vault::onboarding::apply_into(&p.plan, &mut space, &p.by);
            // What was written before a failure is announced too.
            state.notify_since(&space, mark)?;
            if crate::spaces::capture_enabled(&space)? != capture {
                state.notify_space(&space, SpaceEventKind::Settings, |e| {
                    e.key = Some(knode_format::setting_keys::CAPTURE_ENABLED.to_string());
                });
            }
            to_value(receipt?)
        }
        methods::PROJECTS_UNFILED => {
            let p: RecentParams = params(method, raw)?;
            let space = state.space(&p.space)?;
            let space = lock_ignoring_poison(&space);
            to_value(space.notes_without_project(p.limit.min(MAX_LIMIT))?)
        }
        methods::PROJECT_NOTES => {
            let p: ProjectNotesParams = params(method, raw)?;
            let space = state.space(&p.space)?;
            let space = lock_ignoring_poison(&space);
            to_value(space.project_notes(&p.id, p.limit.min(MAX_LIMIT))?)
        }
        methods::CHANGES => {
            let p: ChangesParams = params(method, raw)?;
            let space = state.space(&p.space)?;
            let space = lock_ignoring_poison(&space);
            let limit = p.limit.min(MAX_LIMIT);
            match (&p.subject, p.before) {
                (Some(_), Some(_)) => Err(RpcError::invalid_params(
                    "changes takes subject or before, not both",
                )),
                (Some(subject), None) => to_value(space.changes_of(subject, limit)?),
                (None, before) => to_value(space.changes(limit, before)?),
            }
        }
        methods::CHANGE => {
            let p: ChangeParams = params(method, raw)?;
            let space = state.space(&p.space)?;
            let space = lock_ignoring_poison(&space);
            to_value(space.change(p.id)?)
        }
        methods::UNDO => {
            let p: UndoParams = params(method, raw)?;
            let space = state.space(&p.space)?;
            let mut space = lock_ignoring_poison(&space);
            let mark = last_change(&space)?;
            let change = space.undo(p.change, &p.by, p.force)?;
            state.notify_since(&space, mark)?;
            to_value(change)
        }
        methods::RESTORE => {
            let p: RestoreParams = params(method, raw)?;
            let space = state.space(&p.space)?;
            let mut space = lock_ignoring_poison(&space);
            let mark = last_change(&space)?;
            let node = space.restore(&p.id, p.version, &p.by)?;
            state.notify_since(&space, mark)?;
            to_value(node)
        }
        methods::DELETED_LIST => {
            let p: DeletedListParams = params(method, raw)?;
            let space = state.space(&p.space)?;
            let space = lock_ignoring_poison(&space);
            to_value(space.deleted_nodes(p.limit.min(MAX_LIMIT))?)
        }
        methods::PURGE => {
            let p: PurgeParams = params(method, raw)?;
            let space = state.space(&p.space)?;
            let mut space = lock_ignoring_poison(&space);
            let mark = last_change(&space)?;
            let change = match p.version {
                Some(version) => space.purge_deleted(&p.id, version, &p.by)?,
                None => space.purge(&p.id, &p.by)?,
            };
            crate::coedit::purged(state, &space, &p.id);
            if let Some(sync) = state.sync() {
                sync.erased(&space);
            }
            state.notify_since(&space, mark)?;
            to_value(change)
        }
        methods::VAULT_IMPORT => {
            let p: VaultImportParams = params(method, raw)?;
            require_absolute_dir(&p.dir)?;
            let space = state.space(&p.space)?;
            let mut space = lock_ignoring_poison(&space);
            let mark = last_change(&space)?;
            let report = knode_vault::import(&mut space, &p.dir, &p.by);
            // What was written before a failure is announced too.
            state.notify_since(&space, mark)?;
            to_value(report?)
        }
        methods::MARKDOWN_FOLDER_GET => {
            let p: SpaceParams = params(method, raw)?;
            let space = state.space(&p.space)?;
            let space = lock_ignoring_poison(&space);
            to_value(crate::markdown::live_folder(&space)?)
        }
        methods::MARKDOWN_DELETED_LIST => {
            let p: SpaceParams = params(method, raw)?;
            let space = state.space(&p.space)?;
            let space = lock_ignoring_poison(&space);
            to_value(crate::markdown::deleted_notes(&space)?)
        }
        methods::MARKDOWN_DELETED_KEEP => {
            let p: NodeParams = params(method, raw)?;
            let space = state.space(&p.space)?;
            let mut space = lock_ignoring_poison(&space);
            let kept = crate::markdown::keep_deleted(&mut space, &p.id)?;
            if kept {
                // The live folder hears of it, and writes the file again.
                state.notify(&space, p.id, ChangeKind::Update);
            }
            to_value(kept)
        }
        methods::MARKDOWN_FOLDER_SET => {
            let p: MarkdownFolderSetParams = params(method, raw)?;
            let space = state.space(&p.space)?;
            let mut space = lock_ignoring_poison(&space);
            let mark = last_change(&space)?;
            let folder = crate::markdown::set_live_folder(&mut space, p.folder.as_deref(), &p.by)?;
            state.start_live(&mut space);
            if last_change(&space)? != mark {
                state.notify_space(&space, SpaceEventKind::Settings, |e| {
                    e.key = Some(knode_format::setting_keys::MARKDOWN_FOLDER.to_string());
                });
            }
            to_value(folder)
        }
        methods::DOC_OPEN
        | methods::DOC_EDIT
        | methods::DOC_PEER
        | methods::DOC_MERGE
        | methods::DOC_UPDATES => crate::coedit::call(state, method, raw),
        methods::IMPORT_RUN => import::run(state, raw),
        methods::PROJECT_MOVE => moving::move_project(state, raw),
        methods::PROJECT_MOVE_UNDO => moving::undo_move(state, raw),
        m if m.starts_with(methods::SOURCES_PREFIX) => sources::call(state, m, raw),
        m if m.starts_with(methods::CALENDAR_PREFIX) => calendar::call(state, m, raw),
        m if m.starts_with(methods::RECORDINGS_PREFIX) => recordings::call(state, m, raw),
        m if m.starts_with(methods::PHOTOS_PREFIX) => photos::call(state, m, raw),
        m if m.starts_with(methods::PHOTOS_LIBRARY_PREFIX) => photos_library::call(state, m, raw),
        m if [
            methods::SYNC_PREFIX,
            methods::TEAM_PREFIX,
            methods::SHARE_PREFIX,
        ]
        .iter()
        .any(|p| m.starts_with(p)) =>
        {
            sync::call(state, m, raw)
        }
        m if m.starts_with(methods::DEVICES_PREFIX) => devices::call(state, m, raw),
        m if m.starts_with(methods::STORAGE_PREFIX) => storage::call(state, m, raw),
        m if m.starts_with(methods::REMOTE_PREFIX) && state.remote.get().is_some() => state
            .remote
            .get()
            .map_or(Ok(Value::Null), |r| r.call(m, raw)),
        _ => maps::call(state, method, raw).unwrap_or_else(|| {
            Err(RpcError::new(
                codes::METHOD_NOT_FOUND,
                format!("no method named {method:?}"),
            ))
        }),
    }
}

/// Which changes a connection receives.
#[derive(Debug, Default)]
enum Filter {
    #[default]
    Nothing,
    All,
    Spaces(HashSet<PathBuf>),
}

impl Filter {
    fn wants(&self, space: &Path) -> bool {
        match self {
            Filter::Nothing => false,
            Filter::All => true,
            Filter::Spaces(spaces) => spaces.contains(space),
        }
    }
}

/// One client connection. Requests on a connection run one after another, in order; many
/// connections run at once.
async fn connection(stream: UnixStream, state: Arc<State>) {
    state.clients.fetch_add(1, Ordering::Relaxed);
    let connection_id = state.next_client.fetch_add(1, Ordering::Relaxed);
    let (read, mut write) = stream.into_split();
    let (outbox, mut outgoing) = mpsc::channel::<String>(OUTBOX);
    let writer = tokio::spawn(async move {
        while let Some(mut line) = outgoing.recv().await {
            line.push('\n');
            if write.write_all(line.as_bytes()).await.is_err() {
                break;
            }
        }
    });
    let filter = Arc::new(Mutex::new(Filter::Nothing));
    let updates = Arc::new(AtomicBool::new(false));
    let mut session = Session::default();
    let mut forwarder: Option<tokio::task::JoinHandle<()>> = None;
    let mut reader = BufReader::new(read);
    let mut line = Vec::new();
    loop {
        line.clear();
        match read_line(&mut reader, &mut line).await {
            Ok(true) => {}
            Ok(false) => break,
            Err(e) => {
                let error = RpcError::new(codes::INVALID_REQUEST, e.to_string());
                let _ = outbox.send(response(Value::Null, Err(error))).await;
                break;
            }
        }
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        let request = match parse_request(&line) {
            Ok(request) => request,
            Err(error) => {
                if outbox
                    .send(response(Value::Null, Err(error)))
                    .await
                    .is_err()
                {
                    break;
                }
                continue;
            }
        };
        let used_space = if matches!(
            request.method.as_str(),
            methods::AUTH | methods::SERVICE_STATUS
        ) {
            None
        } else {
            request
                .params
                .get("space")
                .and_then(Value::as_str)
                .map(PathBuf::from)
        };
        let result = match request.method.as_str() {
            methods::AUTH => auth::handshake(&state, &mut session, request.params),
            _ if matches!(session, Session::Anonymous) => Err(auth::anonymous()),
            methods::SUBSCRIBE => {
                subscribe(
                    &state,
                    &session,
                    &filter,
                    &updates,
                    &mut forwarder,
                    &outbox,
                    request.params,
                )
                .await
            }
            methods::UNSUBSCRIBE => {
                *lock_ignoring_poison(&filter) = Filter::Nothing;
                Ok(Value::Bool(true))
            }
            methods::SERVICE_STATUS if matches!(session, Session::Person) => {
                to_value(state.status())
            }
            _ => {
                let state = state.clone();
                let session = session.clone();
                let method = request.method.clone();
                tokio::task::spawn_blocking(move || {
                    auth::dispatch(&state, &session, &method, request.params)
                })
                .await
                .unwrap_or_else(|e| {
                    Err(RpcError::new(
                        codes::INTERNAL_ERROR,
                        format!("{} failed inside the service: {e}", request.method),
                    ))
                })
            }
        };
        if request.method == methods::AUTH {
            if let Ok(value) = &result
                && let Ok(identity) = serde_json::from_value::<crate::Identity>(value.clone())
            {
                lock_ignoring_poison(&state.connections).insert(
                    connection_id,
                    ConnectedClient {
                        id: connection_id,
                        identity,
                        space: None,
                    },
                );
            }
        } else if result.is_ok()
            && let Some(path) = used_space
                .and_then(|path| fs::canonicalize(path).ok())
                .filter(|path| {
                    let spaces = lock_ignoring_poison(&state.spaces);
                    spaces.contains_key(path)
                })
            && let Some(client) = lock_ignoring_poison(&state.connections).get_mut(&connection_id)
        {
            client.space = Some(path);
        }
        if let Some(id) = request.id {
            if outbox.send(response(id, result)).await.is_err() {
                break;
            }
        }
    }
    if let Some(forwarder) = forwarder {
        forwarder.abort();
    }
    drop(outbox);
    let _ = writer.await;
    lock_ignoring_poison(&state.connections).remove(&connection_id);
    state.clients.fetch_sub(1, Ordering::Relaxed);
}

async fn subscribe(
    state: &Arc<State>,
    session: &Session,
    filter: &Arc<Mutex<Filter>>,
    updates: &Arc<AtomicBool>,
    forwarder: &mut Option<tokio::task::JoinHandle<()>>,
    outbox: &mpsc::Sender<String>,
    raw: Value,
) -> Result<Value, RpcError> {
    let p: SubscribeParams = params(methods::SUBSCRIBE, raw)?;
    if p.updates {
        updates.store(true, Ordering::SeqCst);
    }
    let agent = session.agent().cloned();
    if let (Some(agent), Some(space)) = (&agent, &p.space) {
        let (state, agent, space) = (state.clone(), agent.clone(), space.clone());
        tokio::task::spawn_blocking(move || auth::check_subscribe(&state, &agent, &space))
            .await
            .map_err(|e| RpcError::new(codes::INTERNAL_ERROR, e.to_string()))??;
    }
    {
        let mut filter = lock_ignoring_poison(filter);
        match p.space {
            None => *filter = Filter::All,
            Some(path) => {
                require_absolute(&path)?;
                let key = fs::canonicalize(&path)
                    .map_err(|_| RpcError::from(knode_format::Error::NotASpace(path)))?;
                match &mut *filter {
                    Filter::All => {}
                    Filter::Spaces(spaces) => {
                        spaces.insert(key);
                    }
                    Filter::Nothing => *filter = Filter::Spaces(HashSet::from([key])),
                }
            }
        }
    }
    if forwarder.is_none() {
        // Subscribe to the feed before answering, so no change made after the answer is missed.
        let mut changes = state.changes.subscribe();
        // What one agent reads is for the person, not for other agents.
        let mut activity = agent.is_none().then(|| state.activity.subscribe());
        let filter = filter.clone();
        let updates = updates.clone();
        let outbox = outbox.clone();
        let state = state.clone();
        *forwarder = Some(tokio::spawn(async move {
            loop {
                let received = tokio::select! {
                    // Changes first: an activity notice never holds one back.
                    biased;
                    received = changes.recv() => received,
                    read = next_activity(&mut activity) => {
                        // A notice for the person to watch, never a change: one that finds the
                        // outbox full, or that this connection fell behind on, is dropped, so
                        // reads never slow the changes down or make them lag.
                        match read {
                            Ok(read) if lock_ignoring_poison(&filter).wants(&read.space) => {
                                let _ = outbox.try_send(notification(methods::ACTIVITY, &read));
                            }
                            Err(broadcast::error::RecvError::Closed) => activity = None,
                            _ => {}
                        }
                        continue;
                    }
                };
                let message = match received {
                    Ok(notice) => {
                        if !lock_ignoring_poison(&filter).wants(notice.space()) {
                            continue;
                        }
                        // An agent hears only about the spaces it may see, checked on each
                        // change so a lower grant takes effect at once.
                        if let Some(agent) = &agent {
                            let (state, agent, space) =
                                (state.clone(), agent.clone(), notice.space().to_path_buf());
                            let visible = tokio::task::spawn_blocking(move || {
                                auth::can_read(&state, &agent, &space)
                            })
                            .await
                            .unwrap_or(false);
                            if !visible {
                                continue;
                            }
                        }
                        // Loro updates are for people only: they hold the text as it is stored,
                        // with the ids of references an agent may not follow.
                        match &notice {
                            Notice::Node(change)
                                if change.update.is_some()
                                    && (agent.is_some() || !updates.load(Ordering::SeqCst)) =>
                            {
                                let change = Change {
                                    update: None,
                                    ..change.clone()
                                };
                                notification(methods::CHANGED, &change)
                            }
                            Notice::Node(change) => notification(methods::CHANGED, change),
                            Notice::Space(event) => notification(methods::SPACE, event),
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(missed)) => {
                        notification(methods::LAGGED, &LaggedParams { missed })
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                };
                if outbox.send(message).await.is_err() {
                    break;
                }
            }
        }));
    }
    Ok(Value::Bool(true))
}

/// The next `activity` notice, or never for a connection that does not hear them.
async fn next_activity(
    activity: &mut Option<broadcast::Receiver<Activity>>,
) -> std::result::Result<Activity, broadcast::error::RecvError> {
    match activity {
        Some(activity) => activity.recv().await,
        None => std::future::pending().await,
    }
}

struct Request {
    /// `None` for a notification, which gets no answer.
    id: Option<Value>,
    method: String,
    params: Value,
}

fn parse_request(line: &[u8]) -> Result<Request, RpcError> {
    let value: Value = serde_json::from_slice(line)
        .map_err(|e| RpcError::new(codes::PARSE_ERROR, format!("not valid JSON: {e}")))?;
    let Value::Object(mut object) = value else {
        let message = if value.is_array() {
            "batches are not supported: send one request per line"
        } else {
            "a request must be a JSON object"
        };
        return Err(RpcError::new(codes::INVALID_REQUEST, message));
    };
    if object.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return Err(RpcError::new(
            codes::INVALID_REQUEST,
            "\"jsonrpc\" must be \"2.0\"",
        ));
    }
    let id = match object.remove("id") {
        None => None,
        Some(id @ (Value::Null | Value::Number(_) | Value::String(_))) => Some(id),
        Some(_) => {
            return Err(RpcError::new(
                codes::INVALID_REQUEST,
                "\"id\" must be a string, a number or null",
            ));
        }
    };
    let method = match object.remove("method") {
        Some(Value::String(method)) => method,
        _ => {
            return Err(RpcError::new(
                codes::INVALID_REQUEST,
                "\"method\" must be a string",
            ));
        }
    };
    let params = match object.remove("params") {
        None | Some(Value::Null) => Value::Null,
        Some(params @ Value::Object(_)) => params,
        Some(_) => {
            return Err(RpcError::invalid_params(
                "params must be an object with named fields",
            ));
        }
    };
    Ok(Request { id, method, params })
}

fn response(id: Value, result: Result<Value, RpcError>) -> String {
    let message = match result {
        Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
        Err(error) => json!({ "jsonrpc": "2.0", "id": id, "error": error }),
    };
    message.to_string()
}

fn notification(method: &str, params: &impl Serialize) -> String {
    json!({ "jsonrpc": "2.0", "method": method, "params": params }).to_string()
}

/// Reads one line, without its newline, into `line`. Returns `false` at the end of the stream.
/// Fails when a line is longer than [`MAX_LINE`].
async fn read_line(reader: &mut BufReader<OwnedReadHalf>, line: &mut Vec<u8>) -> io::Result<bool> {
    loop {
        let available = reader.fill_buf().await?;
        if available.is_empty() {
            return Ok(!line.is_empty());
        }
        let (taken, done) = match available.iter().position(|b| *b == b'\n') {
            Some(i) => {
                line.extend_from_slice(&available[..i]);
                (i + 1, true)
            }
            None => {
                line.extend_from_slice(available);
                (available.len(), false)
            }
        };
        reader.consume(taken);
        if line.len() > MAX_LINE {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("a message is longer than {MAX_LINE} bytes"),
            ));
        }
        if done {
            return Ok(true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_are_checked() {
        let ok =
            parse_request(br#"{"jsonrpc":"2.0","id":1,"method":"recent","params":{}}"#).unwrap();
        assert_eq!(ok.id, Some(json!(1)));
        let note = parse_request(br#"{"jsonrpc":"2.0","method":"recent"}"#).unwrap();
        assert!(note.id.is_none());
        let null_id = parse_request(br#"{"jsonrpc":"2.0","id":null,"method":"x"}"#).unwrap();
        assert_eq!(null_id.id, Some(Value::Null));

        let code = |line: &[u8]| parse_request(line).err().unwrap().code;
        assert_eq!(code(b"{nope"), codes::PARSE_ERROR);
        assert_eq!(code(b"[]"), codes::INVALID_REQUEST);
        assert_eq!(code(br#"{"id":1,"method":"x"}"#), codes::INVALID_REQUEST);
        assert_eq!(
            code(br#"{"jsonrpc":"2.0","id":{},"method":"x"}"#),
            codes::INVALID_REQUEST
        );
        assert_eq!(code(br#"{"jsonrpc":"2.0","id":1}"#), codes::INVALID_REQUEST);
        assert_eq!(
            code(br#"{"jsonrpc":"2.0","id":1,"method":"x","params":[1]}"#),
            codes::INVALID_PARAMS
        );
    }
}
