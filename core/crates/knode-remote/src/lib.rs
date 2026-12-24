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
pub mod tailscale;
pub mod url;

use std::collections::HashMap;
use std::io;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use knode_format::Provenance;
use knode_mcp::{KnodeServer, ServiceBackend};
use knode_service::keys::{KeyStore, default_key_store, fingerprint, generate_key};
use knode_service::protocol::{codes, methods};
use knode_service::{AgentInfo, RemoteAccess, RemoteHost, RpcError};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use api::{Approve, Connected, Deny, Find, PlanFor, Revoke, Status, TurnOn};
use clients::{App, Fetcher, WebFetcher};
use config::{Funnel, Settings, public_origin};
use door::{Connection, Door, Pending};
use limits::Limiter;
use tailscale::{Plan, Readiness};

/// The kind of the agents that connect from elsewhere, next to `claude-code` and the like.
pub const AGENT_KIND: &str = "remote";

/// How long a document of a program is kept: at least, by default, and at most.
const KEEP_DOCUMENT: (u64, u64, u64) = (60, 300, 3600);
/// The most documents kept.
const MAX_DOCUMENTS: usize = 64;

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

    /// The program `client_id`: registered here, or read from its document. Blocking.
    fn app(&self, client_id: &str) -> Result<App, String> {
        if !clients::is_document(client_id) {
            return lock(&self.door)
                .registered(client_id)
                .ok_or_else(|| "it is not registered".into());
        }
        let now = Instant::now();
        {
            let mut documents = lock(&self.documents);
            documents.retain(|_, (_, until)| now < *until);
            if let Some((app, _)) = documents.get(client_id) {
                return Ok(app.clone());
            }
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
            documents.insert(client_id.to_string(), (app.clone(), now + keep));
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

    fn server(&self, connection: &Connection) -> Result<KnodeServer<ServiceBackend>, String> {
        self.backends
            .server(connection, self.host.as_ref(), self.keys.as_ref())
    }

    /// Revokes the agent of a connection that is over and forgets its key. Blocking.
    fn end(&self, connection: &Connection) {
        self.backends.close(&connection.id);
        let by = Provenance::person(&connection.approved_by);
        let _ = self.host.call(
            methods::AGENTS_REVOKE,
            json!({ "agent": connection.agent, "by": by }),
        );
        let _ = self.keys.delete(&connection.agent);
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
            let _ = self.keys.delete(&connection.agent);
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
                self.unmake(&agent, &p.by);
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

    fn make_agent(&self, app: &App, p: &Approve) -> Result<(String, String), RpcError> {
        let taken = self.agents()?;
        let base = agent_name(&app.name);
        // A name nobody had: an old agent keeps its history, and its key is never replaced.
        let name = (1..)
            .map(|n| match n {
                1 => base.clone(),
                n => format!("{base}-{n}"),
            })
            .find(|name| !taken.iter().any(|a| a.name == *name))
            .unwrap_or(base);
        let key = generate_key().map_err(io_error)?;
        let print = fingerprint(&key);
        self.host.call(
            methods::AGENTS_ADD,
            json!({ "name": name, "kind": AGENT_KIND, "fingerprint": print, "by": p.by }),
        )?;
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
            self.unmake(&name, &p.by);
            return Err(e);
        }
        Ok((name, print))
    }

    fn unmake(&self, agent: &str, by: &Provenance) {
        let _ = self
            .host
            .call(methods::AGENTS_REVOKE, json!({ "agent": agent, "by": by }));
        let _ = self.keys.delete(agent);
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
        let revoked = self.host.call(
            methods::AGENTS_REVOKE,
            json!({ "agent": found.agent, "by": p.by }),
        );
        let _ = self.keys.delete(&found.agent);
        revoked.map(|_| ())
    }
}

/// The name of the agent for a program: `Claude` is `claude`. Lower case letters, digits and
/// `-`, starting with a letter, as Knode wants them.
fn agent_name(app: &str) -> String {
    let words: String = app
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let mut name = words
        .split('-')
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    name.truncate(40);
    let name = name.trim_end_matches('-');
    if name.starts_with(|c: char| c.is_ascii_lowercase()) {
        name.to_string()
    } else if name.is_empty() {
        "remote-agent".into()
    } else {
        format!("remote-{name}")
    }
}

struct Running {
    shared: Arc<Shared>,
    server: Option<http::Server>,
    problem: Option<String>,
}

/// Remote access, given to [`knode_service::run_with`].
pub struct Remote {
    options: Options,
    /// Set while the service runs. Held while remote access is turned on or off, so two
    /// commands do not cross; never while a request is answered.
    running: Mutex<Option<Running>>,
}

impl Remote {
    /// Remote access with these options, off until the service starts it.
    pub fn new(options: Options) -> Self {
        Remote {
            options,
            running: Mutex::new(None),
        }
    }

    fn shared(&self) -> Result<Arc<Shared>, RpcError> {
        lock(&self.running)
            .as_ref()
            .map(|r| r.shared.clone())
            .ok_or_else(|| failed("remote access could not start; see service.log"))
    }
}

impl Running {
    /// Listens on the port in the settings, or keeps why it cannot.
    fn listen(&mut self) {
        let port = lock(&self.shared.settings).port;
        if self.server.as_ref().is_some_and(|s| s.port == port) {
            return;
        }
        self.close();
        match http::Server::start(self.shared.clone(), port) {
            Ok(server) => self.server = Some(server),
            Err(e) if e.kind() == io::ErrorKind::AddrInUse => {
                self.problem = Some(format!(
                    "Another program uses port {port} on this computer. Choose another one with \
                     `knode remote setup --port <port>`."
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
        let settings = lock(&self.shared.settings).clone();
        Status {
            enabled: settings.enabled,
            listening: self.server.is_some(),
            port: settings.port,
            address: settings.address(),
            tailscale: settings.tailscale.is_some(),
            problem: self.problem.clone(),
            waiting: lock(&self.shared.door).pending(self.shared.now()).len(),
        }
    }

    fn keep(&self, settings: Settings) -> Result<(), RpcError> {
        settings.save(&self.shared.host.home()).map_err(io_error)?;
        *lock(&self.shared.settings) = settings;
        Ok(())
    }

    /// Takes away the public port Knode set up, if it is still there.
    fn unpublish(&self) -> Result<(), String> {
        let settings = lock(&self.shared.settings).clone();
        match settings.tailscale {
            Some(funnel) if funnel.active => {
                tailscale::unpublish(&funnel.program, funnel.https_port, settings.port)
            }
            _ => Ok(()),
        }
    }

    fn turn_on(&mut self, p: TurnOn) -> Result<Status, RpcError> {
        let before = lock(&self.shared.settings).clone();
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
        let mut plan = None;
        if let Some(url) = &p.public_url {
            next.public_url = Some(public_origin(url).map_err(invalid)?);
            next.tailscale = None;
        } else if p.tailscale.is_some() || before.tailscale.is_some() {
            let expected = p.tailscale.clone().or(before.public_url.clone());
            let found = tailscale::plan(self.shared.options.tailscale.as_deref(), port);
            if found.readiness != Readiness::Ready {
                return Err(failed(found.advice.unwrap_or_default()));
            }
            if found.public_url != expected {
                return Err(failed(
                    "Tailscale would publish Knode at another address than the one you agreed \
                     to. Run `knode remote setup` again.",
                ));
            }
            plan = Some(found);
        } else if next.public_url.is_none() {
            return Err(invalid(
                "remote access is not set up yet: run `knode remote setup`",
            ));
        }
        // What Knode published before, when it is not the same any more.
        let same = plan.as_ref().is_some_and(|plan| {
            port == before.port
                && before.tailscale.as_ref().map(|f| f.https_port) == plan.https_port
        });
        if !same {
            self.unpublish().map_err(failed)?;
        }
        if before.tailscale.is_some() && !same {
            // Written now, so a failure below does not leave a record of what is gone.
            self.keep(Settings {
                tailscale: None,
                ..before.clone()
            })?;
        }
        // Listen first: a public address never leads to a port another program could take.
        let old = lock(&self.shared.settings).clone();
        lock(&self.shared.settings).port = port;
        self.listen();
        if self.server.is_none() {
            let problem = self.problem.clone().unwrap_or_default();
            *lock(&self.shared.settings) = old;
            return Err(failed(problem));
        }
        if let Some(Plan {
            program: Some(program),
            https_port: Some(https_port),
            public_url,
            ..
        }) = plan
        {
            let was_ours = same && before.tailscale.as_ref().is_some_and(|f| f.active);
            match tailscale::publish(&program, https_port, port) {
                Ok(new) => {
                    next.public_url = public_url;
                    next.tailscale = Some(Funnel {
                        program,
                        https_port,
                        active: new || was_ours,
                    });
                }
                Err(e) => {
                    *lock(&self.shared.settings) = old;
                    if !before.enabled {
                        self.close();
                    }
                    return Err(failed(e));
                }
            }
        }
        self.keep(next)?;
        Ok(self.status())
    }

    fn turn_off(&mut self) -> Result<Status, RpcError> {
        self.close();
        let unpublished = self.unpublish();
        let mut next = lock(&self.shared.settings).clone();
        next.enabled = false;
        if let (Ok(()), Some(funnel)) = (&unpublished, &mut next.tailscale) {
            funnel.active = false;
        }
        self.keep(next)?;
        // It is off either way: nothing listens. Say so if the public port is still there.
        unpublished.map_err(|e| {
            failed(format!(
                "Remote access is off, but Tailscale did not take the public port away: {e}"
            ))
        })?;
        Ok(self.status())
    }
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
        let loaded = Settings::load(&home).and_then(|s| Ok((s, Door::load(&home)?)));
        let (settings, door) = match loaded {
            Ok(loaded) => loaded,
            Err(e) => {
                eprintln!("Knode Service: remote access stays off: {e}");
                return;
            }
        };
        let enabled = settings.enabled && settings.public_url.is_some();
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
        };
        if enabled {
            running.listen();
            if let Some(problem) = &running.problem {
                eprintln!("Knode Service: remote access: {problem}");
            }
        }
        *lock(&self.running) = Some(running);
    }

    fn call(&self, method: &str, params: Value) -> Result<Value, RpcError> {
        match method {
            api::STATUS | api::TURN_ON | api::TURN_OFF => {
                let mut running = lock(&self.running);
                let running = running
                    .as_mut()
                    .ok_or_else(|| failed("remote access could not start; see service.log"))?;
                write(match method {
                    api::TURN_ON => running.turn_on(read(params)?)?,
                    api::TURN_OFF => running.turn_off()?,
                    _ => running.status(),
                })
            }
            api::PLAN => {
                let shared = self.shared()?;
                let p: PlanFor = read(params)?;
                let port = p.port.unwrap_or_else(|| lock(&shared.settings).port);
                write(tailscale::plan(shared.options.tailscale.as_deref(), port))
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
            running.close();
            let _ = lock(&running.shared.door).flush();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agents_are_named_after_their_program() {
        assert_eq!(agent_name("Claude"), "claude");
        assert_eq!(agent_name("MCP Inspector (dev)"), "mcp-inspector-dev");
        assert_eq!(agent_name("4chan"), "remote-4chan");
        assert_eq!(agent_name("数据"), "remote-agent");
        assert!(agent_name(&"a".repeat(90)).len() <= 40);
    }
}
