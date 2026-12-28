//! Remote access to Knode, for agents that do not run on the person's computer: claude.ai,
//! Claude on a phone, ChatGPT, or any MCP client that takes the address of a server.
//!
//! Knode Service itself answers, on a port of `127.0.0.1`. The person publishes only that port
//! with Tailscale Funnel ([`tailscale`]), or with another `https` proxy, so TLS ends on their
//! computer. It is off until they turn it on.
//!
//! An agent signs in with OAuth 2.1, as the MCP authorization specification asks. Nobody types
//! a password in a browser: the page shows a short code, and the person types it in Knode and
//! chooses the spaces and whether the agent may write. That makes one more agent of this
//! machine, with its own key, grants and name in the history (decision 0008 of the handbook).
//! Its requests reach the service over its socket, with that key, and are checked there like
//! any other agent's.

#![warn(missing_docs)]
#![cfg(unix)]

pub mod api;
pub mod clients;
pub mod config;
pub mod door;
mod http;
mod limits;
mod mcp;
mod page;
mod secret;
pub mod url;

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::{Duration, Instant};

use knode_format::Provenance;
use knode_service::keys::{KeyStore, default_key_store, fingerprint, generate_key};
use knode_service::protocol::{codes, methods};
use knode_service::{AgentInfo, RemoteAccess, RemoteHost, RpcError};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use api::{Approve, Connected, Denied, Deny, Find, PlanFor, Revoke, Status, TurnOn};
use clients::{App, Fetcher, WebFetcher};
use config::{Funnel, Settings, public_origin};
use door::{Connection, Door, Pending};
pub use knode_service::tailscale;
use limits::Limiter;
use tailscale::{Plan, Readiness};

/// How long a document of a program is kept: at least, by default, and at most.
const KEEP_DOCUMENT: (u64, u64, u64) = (60, 300, 3600);
/// The most documents kept, and read at once: a read is slow, and any stranger can ask for one.
const MAX_DOCUMENTS: usize = 64;
const MAX_READING: usize = 8;
/// How long Knode waits before it asks Tailscale again: at first, and at most.
const AGAIN: (Duration, Duration) = (Duration::from_secs(2), Duration::from_secs(60));

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Tells the time, in ms UTC.
pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

/// What remote access uses of the machine. Tests give their own.
#[derive(Clone)]
pub struct Options {
    /// The `tailscale` program, or `None` to look for it.
    pub tailscale: Option<PathBuf>,
    /// Reads the documents of programs.
    pub fetcher: Arc<dyn Fetcher>,
    /// Where the keys of the agents are kept, or `None` for the store of this machine.
    pub keys: Option<Arc<dyn KeyStore>>,
    /// The time, ms UTC.
    pub clock: Clock,
}

impl Options {
    /// The options of `knode service run`.
    pub fn from_env() -> Self {
        Options {
            tailscale: std::env::var_os(tailscale::TAILSCALE_VAR).map(PathBuf::from),
            fetcher: Arc::new(WebFetcher::new()),
            keys: None,
            clock: Arc::new(|| knode_format::Timestamp::now().0),
        }
    }
}

/// How often strangers and agents may ask.
struct Limits {
    pages: Mutex<Limiter>,
    authorize: Mutex<Limiter>,
    register: Mutex<Limiter>,
    token: Mutex<Limiter>,
    mcp: Mutex<Limiter>,
}

/// The text of an error, without its last period: the apps add their own.
fn sentence(message: impl Into<String>) -> String {
    let mut message = message.into();
    if message.ends_with('.') {
        message.pop();
    }
    message
}

/// What the HTTP server and the `remote.*` methods share.
pub(crate) struct Shared {
    host: Arc<dyn RemoteHost>,
    keys: Arc<dyn KeyStore>,
    options: Options,
    settings: Mutex<Settings>,
    door: Mutex<Door>,
    backends: mcp::Backends,
    documents: Mutex<HashMap<String, (App, Instant)>>,
    reading: Arc<tokio::sync::Semaphore>,
    limits: Limits,
}

fn failed(message: impl Into<String>) -> RpcError {
    RpcError::new(codes::INTERNAL_ERROR, sentence(message))
}

fn invalid(message: impl Into<String>) -> RpcError {
    RpcError::new(codes::INVALID_PARAMS, sentence(message))
}

fn no_request() -> RpcError {
    invalid(
        "No request shows that code now. A code lasts ten minutes: look at the browser again, \
         or start again from the agent.",
    )
}

fn io_error(e: io::Error) -> RpcError {
    failed(e.to_string())
}

impl Shared {
    fn now(&self) -> i64 {
        (self.options.clock)()
    }

    /// The program `client_id`, when it registered here or its document was read lately.
    fn known_app(&self, client_id: &str) -> Option<App> {
        if !clients::is_document(client_id) {
            return lock(&self.door).registered(client_id);
        }
        let now = Instant::now();
        let mut documents = lock(&self.documents);
        documents.retain(|_, (_, until)| now < *until);
        documents.get(client_id).map(|(app, _)| app.clone())
    }

    /// Reads the document of the program `client_id`. Blocking.
    fn read_app(&self, client_id: &str) -> Result<App, String> {
        if !clients::is_document(client_id) {
            return Err("it is not registered".into());
        }
        let (bytes, max_age) = self
            .options
            .fetcher
            .fetch(client_id)
            .map_err(|_| "its document cannot be read")?;
        let app = clients::from_document(client_id, &bytes)?;
        let (least, usual, most) = KEEP_DOCUMENT;
        let keep = Duration::from_secs(max_age.unwrap_or(usual).clamp(least, most));
        let mut documents = lock(&self.documents);
        if documents.len() < MAX_DOCUMENTS {
            documents.insert(client_id.to_string(), (app.clone(), Instant::now() + keep));
        }
        Ok(app)
    }

    /// The connection of a valid access token, whose agent was not revoked.
    fn admit(&self, token: &str, resource: &str) -> Option<Connection> {
        let connection = lock(&self.door).admit(token, resource, self.now())?;
        self.is_valid(&connection).then_some(connection)
    }

    fn is_valid(&self, connection: &Connection) -> bool {
        self.host.key_is_valid(&connection.fingerprint)
    }

    fn server(&self, connection: &Connection) -> Result<mcp::RemoteServer, String> {
        self.backends
            .server(connection, self.host.as_ref(), self.keys.as_ref())
    }

    /// Revokes the agent of a connection that is over and forgets its key. Blocking.
    fn end(&self, connection: &Connection) {
        self.backends.close(&connection.id);
        let by = Provenance::person(&connection.approved_by);
        self.unmake(&connection.agent, &connection.fingerprint, &by);
    }

    /// Revokes a remote agent by the fingerprint of its key, and forgets the key. Blocking.
    fn unmake(&self, agent: &str, print: &str, by: &Provenance) {
        let _ = self.host.revoke_remote_agent(print, by);
        self.forget_key(agent, print);
    }

    /// Forgets the key filed under the name `agent`, if it is the one with this fingerprint.
    fn forget_key(&self, agent: &str, print: &str) {
        if let Ok(Some(key)) = self.keys.get(agent)
            && fingerprint(&key) == print
        {
            let _ = self.keys.delete(agent);
        }
    }

    /// Forgets what expired, and the connections whose agent was revoked elsewhere. Blocking.
    fn sweep(&self) {
        let ended = lock(&self.door).sweep(self.now()).unwrap_or_default();
        for connection in &ended {
            self.end(connection);
        }
        self.drop_revoked();
    }

    fn drop_revoked(&self) {
        let connections = lock(&self.door).connections();
        for connection in connections.iter().filter(|c| !self.is_valid(c)) {
            self.backends.close(&connection.id);
            let _ = lock(&self.door).remove(&connection.id);
            self.forget_key(&connection.agent, &connection.fingerprint);
        }
    }

    fn agents(&self) -> Result<Vec<AgentInfo>, RpcError> {
        let list = self.host.call(methods::AGENTS_LIST, json!({}))?;
        serde_json::from_value(list).map_err(|e| failed(e.to_string()))
    }

    fn connected(&self, connection: &Connection, agents: &[AgentInfo]) -> Connected {
        Connected {
            id: connection.id.clone(),
            agent: connection.agent.clone(),
            name: connection.app.name.clone(),
            site: connection.app.site.clone(),
            returns_to: connection.returns_to.clone(),
            created_at: connection.created_at,
            last_used_at: connection.last_used_at,
            finished: connection.is_finished(),
            spaces: agents
                .iter()
                .find(|a| a.name == connection.agent)
                .map(|a| a.spaces.clone())
                .unwrap_or_default(),
        }
    }

    fn find(&self, p: &Find) -> Result<Pending, RpcError> {
        secret::read_code(&p.code)
            .and_then(|code| lock(&self.door).find(&code, self.now()))
            .ok_or_else(no_request)
    }

    /// Lets a request in: makes its agent, with a new key and the grants the person chose.
    fn approve(&self, p: Approve) -> Result<Connected, RpcError> {
        if p.spaces.is_empty() {
            return Err(invalid("choose at least one space it may use"));
        }
        for access in &p.spaces {
            if mcp::level(&access.level).is_none() {
                return Err(invalid("a level is read or write"));
            }
        }
        let code = secret::read_code(&p.code).ok_or_else(no_request)?;
        let taken = lock(&self.door).take(&code, self.now());
        let (request, asked) = taken.ok_or_else(no_request)?;
        let made = self.make_agent(&asked.app, &p).and_then(|(agent, print)| {
            let approved =
                lock(&self.door).approved(&request, &agent, &print, &p.by.actor, self.now());
            approved.map_err(|e| {
                self.unmake(&agent, &print, &p.by);
                io_error(e)
            })
        });
        match made {
            Ok(connection) => {
                let agents = self.agents().unwrap_or_default();
                Ok(self.connected(&connection, &agents))
            }
            Err(e) => {
                lock(&self.door).put_back(&request);
                Err(e)
            }
        }
    }

    /// Makes the agent of a program: a new one always, under a name of its own.
    fn make_agent(&self, app: &App, p: &Approve) -> Result<(String, String), RpcError> {
        let key = generate_key().map_err(io_error)?;
        let print = fingerprint(&key);
        let name = self.host.add_remote_agent(&app.name, &print, &p.by)?.name;
        let given = self
            .keys
            .set(&name, &key)
            .map_err(|e| {
                failed(format!(
                    "cannot keep the key in {}: {e}",
                    self.keys.describe()
                ))
            })
            .and_then(|()| {
                p.spaces.iter().try_for_each(|access| {
                    self.host
                        .call(
                            methods::GRANTS_SET,
                            json!({ "agent": name, "space": access.space, "level": access.level,
                                "by": p.by }),
                        )
                        .map(|_| ())
                })
            });
        if let Err(e) = given {
            self.unmake(&name, &print, &p.by);
            return Err(e);
        }
        Ok((name, print))
    }

    fn revoke(&self, p: &Revoke) -> Result<(), RpcError> {
        let found = lock(&self.door)
            .connections()
            .into_iter()
            .find(|c| c.id == p.connection || c.agent == p.connection)
            .ok_or_else(|| invalid(format!("there is no connection {:?}", p.connection)))?;
        // Its tokens stop first: whatever happens next, it is out.
        lock(&self.door).remove(&found.id).map_err(io_error)?;
        self.backends.close(&found.id);
        let revoked = self.host.revoke_remote_agent(&found.fingerprint, &p.by);
        self.forget_key(&found.agent, &found.fingerprint);
        revoked
    }
}

struct Running {
    shared: Arc<Shared>,
    server: Option<http::Server>,
    problem: Option<String>,
    /// Why remote access cannot be used at all: one of its files cannot be read. It is not
    /// written over.
    broken: Option<String>,
    /// Whether that file is the settings, so the port is a guess.
    guessed: bool,
    /// Names the thread that may still ask Tailscale for something: only the last one does.
    turn: u64,
}

/// Remote access, given to [`knode_service::run_with`].
pub struct Remote {
    options: Options,
    /// Set while the service runs. Held while remote access is turned on or off, so two
    /// commands do not cross; never while a request is answered.
    running: Arc<Mutex<Option<Running>>>,
}

fn not_started() -> RpcError {
    failed("remote access could not start; see service.log")
}

impl Remote {
    /// Remote access with these options, off until the service starts it.
    pub fn new(options: Options) -> Self {
        Remote {
            options,
            running: Arc::new(Mutex::new(None)),
        }
    }

    fn shared(&self) -> Result<Arc<Shared>, RpcError> {
        let running = lock(&self.running);
        let running = running.as_ref().ok_or_else(not_started)?;
        match &running.broken {
            Some(broken) => Err(failed(broken.clone())),
            None => Ok(running.shared.clone()),
        }
    }

    /// Makes Tailscale agree with the settings in a thread of its own, trying again until it
    /// does: at login it may start after Knode.
    fn settle(&self, running: &mut Running) {
        let turn = running.new_turn();
        let all = Arc::downgrade(&self.running);
        std::thread::spawn(move || keep_settling(&all, turn));
    }
}

fn keep_settling(all: &Weak<Mutex<Option<Running>>>, turn: u64) {
    let (mut wait, most) = AGAIN;
    loop {
        {
            let Some(all) = all.upgrade() else { return };
            let mut running = lock(&all);
            let mine = running.as_mut().filter(|r| r.turn == turn);
            if mine.is_none_or(Running::settle) {
                return;
            }
        }
        std::thread::sleep(wait);
        wait = (wait * 2).min(most);
    }
}

/// The `tailscale` program to undo with: the one Knode published with, or the one there is now.
fn program_of(funnel: &Funnel, given: Option<&Path>) -> Result<PathBuf, String> {
    let known = Some(&*funnel.program).filter(|p| p.is_absolute());
    known
        .and_then(|known| tailscale::find(Some(known)))
        .or_else(|| tailscale::find(given))
        .ok_or_else(|| {
            "the tailscale program is not on this computer any more, so Knode cannot check".into()
        })
}

/// Takes away the public port of the Knode home `home` when the service is not running and
/// could not do it itself: it was killed, or Tailscale did not answer. Returns whether there was
/// anything to do.
pub fn take_away(home: &Path, tailscale: Option<&Path>) -> Result<bool, String> {
    let mut settings = Settings::load(home).map_err(|e| {
        format!("{e}. See whether anything is public with `tailscale funnel status`")
    })?;
    let port = settings.port;
    let Some(funnel) = settings.tailscale.as_mut().filter(|f| f.active) else {
        return Ok(false);
    };
    let program = program_of(funnel, tailscale)?;
    tailscale::unpublish(&program, port, tailscale::PATIENT)?;
    funnel.active = false;
    settings.save(home).map_err(|e| e.to_string())?;
    Ok(true)
}

impl Running {
    fn new_turn(&mut self) -> u64 {
        static TURNS: AtomicU64 = AtomicU64::new(1);
        self.turn = TURNS.fetch_add(1, Ordering::Relaxed);
        self.turn
    }

    fn settings(&self) -> Settings {
        lock(&self.shared.settings).clone()
    }

    /// Listens on the port in the settings, or keeps why it cannot.
    fn listen(&mut self) {
        let port = self.settings().port;
        if self.server.as_ref().is_some_and(|s| s.port == port) {
            return;
        }
        self.close();
        match http::Server::start(self.shared.clone(), port) {
            Ok(server) => self.server = Some(server),
            Err(e) if e.kind() == io::ErrorKind::AddrInUse => {
                self.problem = Some(format!(
                    "Another program uses port {port} on this computer, so nothing is public. \
                     Choose another one with `knode remote setup --port <port>`."
                ));
            }
            Err(e) => self.problem = Some(format!("Cannot listen on port {port}: {e}.")),
        }
    }

    fn close(&mut self) {
        self.problem = None;
        if let Some(server) = self.server.take() {
            server.stop();
        }
        self.shared.backends.close_all();
    }

    fn status(&self) -> Status {
        let settings = self.settings();
        Status {
            enabled: settings.enabled,
            listening: self.server.is_some() && settings.enabled,
            port: settings.port,
            address: settings.address(),
            tailscale: settings.tailscale.is_some(),
            problem: self.broken.clone().or_else(|| self.problem.clone()),
            waiting: lock(&self.shared.door).pending(self.shared.now()).len(),
        }
    }

    fn keep(&self, settings: Settings) -> io::Result<()> {
        let saved = match self.guessed {
            true => Ok(()),
            false => settings.save(&self.shared.host.home()),
        };
        *lock(&self.shared.settings) = settings;
        saved
    }

    /// Writes down whether the port may be public. Always before it is, and only after it is not.
    fn mark(&self, active: bool) -> Result<(), String> {
        let mut settings = self.settings();
        match &mut settings.tailscale {
            Some(funnel) if funnel.active != active => funnel.active = active,
            _ => return Ok(()),
        }
        self.keep(settings).map_err(|e| e.to_string())
    }

    /// Makes the port public, as set up. Only while Knode listens on it.
    fn publish(&self, wait: Duration) -> Result<(), String> {
        let settings = self.settings();
        let Some(funnel) = settings.tailscale else {
            return Ok(());
        };
        self.mark(true)?;
        let program = program_of(&funnel, self.shared.options.tailscale.as_deref())?;
        tailscale::publish(&program, funnel.https_port, settings.port, wait)
    }

    /// Takes the public port away and makes sure that it is gone.
    fn unpublish(&self, wait: Duration) -> Result<(), String> {
        let settings = self.settings();
        let Some(funnel) = settings.tailscale else {
            return Ok(());
        };
        let program = program_of(&funnel, self.shared.options.tailscale.as_deref())?;
        tailscale::unpublish(&program, settings.port, wait)?;
        self.mark(false)
    }

    /// Makes what is public agree with the settings and with whether Knode listens. Returns
    /// whether it does now.
    fn settle(&mut self) -> bool {
        let settings = self.settings();
        let may_be_public = settings.tailscale.as_ref().is_some_and(|f| f.active);
        if settings.enabled && self.server.is_some() {
            return match self.publish(tailscale::BRIEF) {
                Ok(()) => {
                    self.problem = None;
                    true
                }
                Err(e) => {
                    self.problem = Some(format!(
                        "Agents cannot reach this address yet: {}. Knode tries again by itself.",
                        sentence(e)
                    ));
                    false
                }
            };
        }
        if may_be_public && let Err(e) = self.unpublish(tailscale::BRIEF) {
            self.problem = Some(still_public(&e));
            return false;
        }
        if !settings.enabled {
            self.close();
        }
        true
    }

    fn turn_on(&mut self, p: TurnOn) -> Result<Status, RpcError> {
        if let Some(broken) = &self.broken {
            return Err(failed(broken.clone()));
        }
        let before = self.settings();
        if p.public_url.is_some() && p.tailscale.is_some() {
            return Err(invalid(
                "give an address of your own or use Tailscale, not both",
            ));
        }
        let port = p.port.unwrap_or(before.port);
        if port < 1024 {
            return Err(invalid("choose a port from 1024 on"));
        }
        let mut next = Settings {
            enabled: true,
            port,
            ..before.clone()
        };
        if let Some(url) = &p.public_url {
            next.public_url = Some(public_origin(url).map_err(invalid)?);
            next.tailscale = None;
        } else if p.tailscale.is_some() || before.tailscale.is_some() {
            let expected = p.tailscale.clone().or(before.public_url.clone());
            let found = self.plan(port);
            let Plan {
                readiness: Readiness::Ready,
                program: Some(program),
                https_port: Some(https_port),
                public_url,
                ..
            } = found
            else {
                return Err(failed(found.advice.unwrap_or_default()));
            };
            if public_url != expected {
                return Err(failed(
                    "Tailscale would publish Knode at another address than the one you agreed \
                     to. Run `knode remote setup` again.",
                ));
            }
            next.public_url = public_url;
            next.tailscale = Some(Funnel {
                program,
                https_port,
                active: true,
            });
        } else if next.public_url.is_none() {
            return Err(invalid(
                "remote access is not set up yet: run `knode remote setup`",
            ));
        }
        // What Knode published before goes first, when it is not the same any more: its port is
        // let go below.
        let place = |s: &Settings| (s.port, s.tailscale.as_ref().map(|f| f.https_port));
        if place(&before) != place(&next) {
            self.unpublish(tailscale::PATIENT)
                .map_err(|e| failed(format!("the old public port is still there: {e}")))?;
        }
        let before = self.settings();
        // Listen first, then write it down, then publish: a public address never leads to a
        // port another program could take, nor is it forgotten.
        lock(&self.shared.settings).port = port;
        self.listen();
        if self.server.is_none() {
            let problem = self.problem.clone().unwrap_or_default();
            self.go_back(before);
            return Err(failed(problem));
        }
        if let Err(e) = self.keep(next) {
            self.go_back(before);
            return Err(io_error(e));
        }
        if let Err(e) = self.publish(tailscale::PATIENT) {
            // It may be public all the same.
            let Err(left) = self.unpublish(tailscale::PATIENT) else {
                self.go_back(before);
                return Err(failed(e));
            };
            let mut off = self.settings();
            off.enabled = false;
            let _ = self.keep(off);
            return Err(failed(format!("{}. {}", sentence(e), still_public(&left))));
        }
        self.problem = None;
        Ok(self.status())
    }

    /// Leaves everything as it was, after something that did not work. Nothing is public now.
    fn go_back(&mut self, mut before: Settings) {
        if let Some(funnel) = &mut before.tailscale {
            funnel.active = false;
        }
        let enabled = before.enabled;
        let _ = self.keep(before);
        if enabled {
            self.listen();
        } else {
            self.close();
        }
    }

    fn plan(&self, port: u16) -> Plan {
        let settings = self.settings();
        let ours = settings.tailscale.map(|_| settings.port);
        tailscale::plan(self.shared.options.tailscale.as_deref(), port, ours)
    }

    fn turn_off(&mut self) -> Result<Status, RpcError> {
        // From here on every request is refused, whatever happens next.
        let mut next = self.settings();
        next.enabled = false;
        let kept = self.keep(next);
        self.shared.backends.close_all();
        if let Err(e) = self.unpublish(tailscale::PATIENT) {
            // Knode keeps the port and answers nobody on it, so no other program gets it.
            let problem = still_public(&e);
            self.problem = Some(problem.clone());
            return Err(failed(problem));
        }
        self.close();
        kept.map_err(io_error)?;
        match &self.broken {
            Some(broken) if self.guessed => Err(failed(format!(
                "{broken} Nothing public leads to port {} now, but it may have been set up with \
                 another one: look with `tailscale funnel status`",
                self.settings().port
            ))),
            _ => Ok(self.status()),
        }
    }
}

fn still_public(e: &str) -> String {
    format!(
        "Knode answers nobody from elsewhere now, but its public port may still be there: {}. \
         Knode tries again by itself while it runs.",
        sentence(e)
    )
}

fn read<T: DeserializeOwned>(params: Value) -> Result<T, RpcError> {
    let params = if params.is_null() { json!({}) } else { params };
    serde_json::from_value(params).map_err(|e| invalid(format!("the parameters are wrong: {e}")))
}

fn write(value: impl serde::Serialize) -> Result<Value, RpcError> {
    serde_json::to_value(value).map_err(|e| failed(e.to_string()))
}

impl RemoteAccess for Remote {
    fn start(&self, host: Arc<dyn RemoteHost>) {
        let home = host.home();
        let (settings, guessed) = match Settings::load(&home) {
            Ok(settings) => (Ok(settings), false),
            Err(e) => (Err(e), true),
        };
        let (door, mut broken) = match Door::load(&home) {
            Ok(door) => (door, None),
            Err(e) => (Door::empty(&home), Some(e)),
        };
        let settings = settings.unwrap_or_else(|e| {
            broken = Some(e);
            // It was set up once, so the usual port may be public.
            Settings {
                tailscale: Some(Funnel {
                    program: PathBuf::from("tailscale"),
                    https_port: tailscale::PORTS[0],
                    active: true,
                }),
                ..Settings::default()
            }
        });
        let broken = broken.map(|e| {
            eprintln!("Knode Service: remote access stays off: {e}");
            format!(
                "Remote access cannot be used: {e}. Move that file out of {} and set it up again.",
                home.display()
            )
        });
        let listens = settings.enabled && settings.public_url.is_some() && broken.is_none();
        let mut running = Running {
            shared: Arc::new(Shared {
                keys: self
                    .options
                    .keys
                    .clone()
                    .unwrap_or_else(|| default_key_store(&home).into()),
                host,
                options: self.options.clone(),
                settings: Mutex::new(settings),
                door: Mutex::new(door),
                backends: mcp::Backends::default(),
                documents: Mutex::new(HashMap::new()),
                reading: Arc::new(tokio::sync::Semaphore::new(MAX_READING)),
                limits: Limits {
                    pages: Mutex::new(Limiter::new(60, 120)),
                    authorize: Mutex::new(Limiter::new(10, 10)),
                    register: Mutex::new(Limiter::new(10, 10)),
                    token: Mutex::new(Limiter::new(30, 60)),
                    mcp: Mutex::new(Limiter::new(60, 240)),
                },
            }),
            server: None,
            problem: None,
            broken,
            guessed,
            turn: 0,
        };
        if listens {
            running.listen();
            if let Some(problem) = &running.problem {
                eprintln!("Knode Service: remote access: {problem}");
            }
        }
        let mut all = lock(&self.running);
        // Publishes, or takes away what a service that was killed left public.
        self.settle(all.insert(running));
    }

    fn call(&self, method: &str, params: Value) -> Result<Value, RpcError> {
        match method {
            api::STATUS => write(
                lock(&self.running)
                    .as_ref()
                    .ok_or_else(not_started)?
                    .status(),
            ),
            api::TURN_ON | api::TURN_OFF => {
                let mut running = lock(&self.running);
                let running = running.as_mut().ok_or_else(not_started)?;
                running.new_turn();
                let done = match method {
                    api::TURN_ON => read(params).and_then(|p| running.turn_on(p)),
                    _ => running.turn_off(),
                };
                if done.is_err() {
                    self.settle(running);
                }
                write(done?)
            }
            api::PLAN => {
                let p: PlanFor = read(params)?;
                let running = lock(&self.running);
                let running = running.as_ref().ok_or_else(not_started)?;
                write(running.plan(p.port.unwrap_or_else(|| running.settings().port)))
            }
            api::REQUESTS => {
                let shared = self.shared()?;
                write(lock(&shared.door).pending(shared.now()))
            }
            api::FIND => write(self.shared()?.find(&read(params)?)?),
            api::APPROVE => write(self.shared()?.approve(read(params)?)?),
            api::DENY => {
                let shared = self.shared()?;
                let p: Deny = read(params)?;
                if !lock(&shared.door).deny(&p.request) {
                    return Err(invalid("that request is not waiting any more"));
                }
                Ok(json!({}))
            }
            api::DENY_ALL => {
                let denied = lock(&self.shared()?.door).deny_all();
                write(Denied { denied })
            }
            api::CONNECTIONS => {
                let shared = self.shared()?;
                shared.drop_revoked();
                let agents = shared.agents()?;
                let list: Vec<Connected> = lock(&shared.door)
                    .connections()
                    .iter()
                    .map(|c| shared.connected(c, &agents))
                    .collect();
                write(list)
            }
            api::REVOKE => {
                self.shared()?.revoke(&read(params)?)?;
                Ok(json!({}))
            }
            _ => Err(RpcError::new(
                codes::METHOD_NOT_FOUND,
                format!("no method named {method:?}"),
            )),
        }
    }

    fn stop(&self) {
        if let Some(mut running) = lock(&self.running).take() {
            // The public port goes first: nobody may take the local one while it is there.
            let settings = running.settings();
            let may_be_public = settings.tailscale.is_some_and(|f| f.active);
            if may_be_public && let Err(e) = running.unpublish(tailscale::BRIEF) {
                eprintln!(
                    "Knode Service: remote access: the public port may still be there: {e}. The \
                     next start tries again."
                );
            }
            running.close();
            let _ = lock(&running.shared.door).flush();
        }
    }
}
