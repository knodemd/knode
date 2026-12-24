//! Who asks to come in, who was let in, and the tokens they hold. Only state and rules: no
//! network, no clock of its own, and nothing kept in clear.
//!
//! A request waits in memory until the person approves it. An approved one becomes a
//! [`Connection`], kept in `remote-connections.json` with the SHA-256 of its tokens.

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};

use knode_service::keys::write_private;
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use serde::{Deserialize, Serialize};

use crate::clients::App;
use crate::secret;
use crate::url::same_redirect;

/// The file with the connections, in the Knode home.
pub const CONNECTIONS_FILE: &str = "remote-connections.json";

const SECOND: i64 = 1000;
const MINUTE: i64 = 60 * SECOND;
const DAY: i64 = 24 * 60 * MINUTE;
/// How long a request waits for the person.
pub const WAIT: i64 = 10 * MINUTE;
/// How long an authorization code lasts.
pub const CODE_LIFE: i64 = MINUTE;
/// How long an access token lasts.
pub const ACCESS_LIFE: i64 = 30 * MINUTE;
/// How long a refresh token lasts without being used.
pub const REFRESH_LIFE: i64 = 60 * DAY;
/// The most requests waiting at once, and from one address.
const MAX_WAITING: usize = 40;
const MAX_WAITING_EACH: usize = 5;
/// The most answers kept for a browser that did not come back for them.
const MAX_ANSWERED: usize = 100;
/// The most programs that registered themselves and were never approved.
const MAX_REGISTERED: usize = 100;
/// The most registered programs in all.
const MAX_KEPT: usize = 300;
/// The most access tokens of one connection at a time.
const MAX_ACCESS: usize = 5;
/// How many used refresh tokens are remembered, to notice one used twice.
const MAX_SPENT: usize = 1000;

/// A secret kept as its hash.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Kept {
    hash: String,
    expires_at: i64,
}

/// A program that registered itself.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Registered {
    app: App,
    created_at: i64,
    /// Whether the person ever approved it. It may ask again after its connection is removed.
    approved: bool,
}

/// An agent the person let in.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Connection {
    /// Its id.
    pub id: String,
    /// The Knode agent it acts as.
    pub agent: String,
    /// The fingerprint of the key of that agent.
    pub fingerprint: String,
    /// The program.
    pub app: App,
    /// The host it was sent back to.
    pub returns_to: String,
    /// The address its tokens are for.
    pub resource: String,
    /// The name of the person who approved it.
    pub approved_by: String,
    /// When it was approved, ms UTC.
    pub created_at: i64,
    /// When it last asked for something, ms UTC.
    pub last_used_at: Option<i64>,
    #[serde(default)]
    access: Vec<Kept>,
    #[serde(default)]
    refresh: Option<Kept>,
    #[serde(default)]
    spent: Vec<String>,
}

impl Connection {
    /// Whether the program finished signing in: it has, or had, tokens.
    pub fn is_finished(&self) -> bool {
        self.refresh.is_some()
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Saved {
    #[serde(default)]
    registered: Vec<Registered>,
    #[serde(default)]
    connections: Vec<Connection>,
}

/// What a program asked for at `/authorize`, already checked.
#[derive(Debug, Clone)]
pub struct Asked {
    /// The program.
    pub app: App,
    /// Where it wants to be sent back to, one of its own addresses.
    pub redirect: String,
    /// Its `state`, returned as it came.
    pub state: Option<String>,
    /// Its PKCE challenge, S256.
    pub challenge: String,
    /// The address its tokens will be for.
    pub resource: String,
    /// The address the request came from.
    pub caller: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Answer {
    Waiting,
    /// The person approved it and the connection is being made.
    Approving,
    Approved(String),
    Denied,
}

#[derive(Debug, Clone)]
struct Request {
    asked: Asked,
    code: String,
    /// The hash of the secret in the cookie of the browser that started it.
    browser: String,
    created_at: i64,
    answer: Answer,
}

/// A request waiting for the person, as Knode shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pending {
    /// Its id.
    pub id: String,
    /// The name the program gives itself.
    pub name: String,
    /// The site that backs the name, if any.
    pub site: Option<String>,
    /// The host the browser goes back to.
    pub returns_to: String,
    /// Whether that host is the computer the browser runs on.
    pub returns_to_this_computer: bool,
    /// When it was asked, ms UTC.
    pub created_at: i64,
    /// When it stops waiting, ms UTC.
    pub expires_at: i64,
}

/// What the browser that started a request should see now.
#[derive(Debug, PartialEq, Eq)]
pub enum View {
    /// The code to type in Knode.
    Wait {
        /// The code.
        code: String,
        /// The request.
        pending: Pending,
    },
    /// Go back to the program, at this address.
    Go(String),
    /// Nothing: it expired, was used, or belongs to another browser.
    Gone,
}

#[derive(Debug)]
struct Code {
    hash: String,
    connection: String,
    client_id: String,
    redirect: String,
    challenge: String,
    expires_at: i64,
    used: bool,
}

/// The tokens a program is given.
#[derive(Debug)]
pub struct Tokens {
    /// The access token.
    pub access: String,
    /// The refresh token.
    pub refresh: String,
}

/// Why a program was refused tokens.
#[derive(Debug)]
pub enum Refused {
    /// `invalid_grant`.
    Grant,
    /// `invalid_target`: tokens for something else.
    Target,
    /// The same code or refresh token came twice, so it was stolen or lost: the connection
    /// is over. Its agent must be revoked.
    Reused(Box<Connection>),
    /// This machine failed.
    Failed(String),
}

impl From<io::Error> for Refused {
    fn from(e: io::Error) -> Self {
        Refused::Failed(e.to_string())
    }
}

/// The state of the door.
#[derive(Debug)]
pub struct Door {
    file: PathBuf,
    saved: Saved,
    requests: HashMap<String, Request>,
    codes: Vec<Code>,
    /// Whether only `last_used_at` changed since the file was written.
    stale: bool,
}

/// What is left as it is in a query value.
const QUERY: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

/// `uri` with these query parameters added.
pub fn with_query(uri: &str, pairs: &[(&str, &str)]) -> String {
    let mut out = uri.to_string();
    let mut sep = if uri.contains('?') { '&' } else { '?' };
    for (name, value) in pairs {
        out.push(sep);
        out.push_str(name);
        out.push('=');
        out.extend(utf8_percent_encode(value, QUERY));
        sep = '&';
    }
    out
}

fn host_of(uri: &str) -> (String, bool) {
    crate::url::WebUrl::parse(uri).map_or_else(
        |_| (String::new(), false),
        |url| (url.host.to_string(), url.is_loopback()),
    )
}

impl Request {
    /// Whether it still takes one of the places of the requests that wait.
    fn waits(&self) -> bool {
        matches!(self.answer, Answer::Waiting | Answer::Approving)
    }

    fn pending(&self, id: &str) -> Pending {
        let (returns_to, returns_to_this_computer) = host_of(&self.asked.redirect);
        Pending {
            id: id.to_string(),
            name: self.asked.app.name.clone(),
            site: self.asked.app.site.clone(),
            returns_to,
            returns_to_this_computer,
            created_at: self.created_at,
            expires_at: self.created_at + WAIT,
        }
    }
}

impl Door {
    /// The connections of the Knode home `home`.
    pub fn load(home: &Path) -> io::Result<Door> {
        let file = home.join(CONNECTIONS_FILE);
        let saved = match std::fs::read(&file) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("{CONNECTIONS_FILE} is not valid: {e}"),
                )
            })?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => Saved::default(),
            Err(e) => return Err(e),
        };
        Ok(Door {
            file,
            saved,
            requests: HashMap::new(),
            codes: Vec::new(),
            stale: false,
        })
    }

    /// No connections, for a home whose file cannot be read. Never written: see [`crate::Remote`].
    pub(crate) fn empty(home: &Path) -> Door {
        Door {
            file: home.join(CONNECTIONS_FILE),
            saved: Saved::default(),
            requests: HashMap::new(),
            codes: Vec::new(),
            stale: false,
        }
    }

    fn save(&mut self) -> io::Result<()> {
        let text = serde_json::to_vec_pretty(&self.saved).map_err(io::Error::other)?;
        write_private(&self.file, &text)?;
        self.stale = false;
        Ok(())
    }

    /// Writes when the connections were last used, if that changed.
    pub fn flush(&mut self) -> io::Result<()> {
        if self.stale { self.save() } else { Ok(()) }
    }

    /// Registers a program that describes itself.
    pub fn register(&mut self, app: App, now: i64) -> io::Result<()> {
        let registered = &mut self.saved.registered;
        let waiting = |app: &App| self.requests.values().any(|r| r.asked.app.id == app.id);
        if registered.iter().filter(|r| !r.approved).count() >= MAX_REGISTERED
            && let Some(at) = registered
                .iter()
                .position(|r| !r.approved && !waiting(&r.app))
        {
            registered.remove(at);
        }
        if registered.len() >= MAX_KEPT {
            return Err(io::Error::other("too many programs have registered"));
        }
        registered.push(Registered {
            app,
            created_at: now,
            approved: false,
        });
        // Written with the next sweep: anyone may register, and a write takes the time of all.
        self.stale = true;
        Ok(())
    }

    /// Whether a token or code was given to a connection, so its request goes ahead of those of
    /// strangers. It may still be refused.
    pub fn knows(&self, secret: &str) -> bool {
        let hash = secret::hash(secret);
        self.codes.iter().any(|c| c.hash == hash)
            || self.saved.connections.iter().any(|c| {
                c.refresh.as_ref().is_some_and(|r| r.hash == hash)
                    || c.access.iter().any(|t| t.hash == hash)
            })
    }

    /// The program that registered itself as `id`.
    pub fn registered(&self, id: &str) -> Option<App> {
        self.saved
            .registered
            .iter()
            .find(|r| r.app.id == id)
            .map(|r| r.app.clone())
    }

    /// Keeps a request waiting for the person. Returns its id and the secret for the cookie of
    /// the browser, or `None` when too many wait already. One that was denied, approved or left
    /// for too long does not count.
    pub fn ask(&mut self, asked: Asked, now: i64) -> io::Result<Option<(String, String)>> {
        self.requests.retain(|_, r| now < r.created_at + WAIT);
        let waiting = || self.requests.values().filter(|r| r.waits());
        if waiting().count() >= MAX_WAITING
            || waiting().filter(|r| r.asked.caller == asked.caller).count() >= MAX_WAITING_EACH
        {
            return Ok(None);
        }
        if self.requests.len() >= MAX_WAITING + MAX_ANSWERED {
            let oldest = self
                .requests
                .iter()
                .filter(|(_, r)| !r.waits())
                .min_by_key(|(_, r)| r.created_at)
                .map(|(id, _)| id.clone());
            oldest.and_then(|id| self.requests.remove(&id));
        }
        let mut code = secret::code()?;
        while self.requests.values().any(|r| r.code == code) {
            code = secret::code()?;
        }
        let (id, browser) = (secret::id()?, secret::token("")?);
        self.requests.insert(
            id.clone(),
            Request {
                asked,
                code,
                browser: secret::hash(&browser),
                created_at: now,
                answer: Answer::Waiting,
            },
        );
        Ok(Some((id, browser)))
    }

    /// What the browser with the cookie `browser` should see of the request `id`. When it was
    /// answered, the answer is given once.
    pub fn view(&mut self, id: &str, browser: &str, issuer: &str, now: i64) -> io::Result<View> {
        let Some(request) = self
            .requests
            .get(id)
            .filter(|r| r.browser == secret::hash(browser) && now < r.created_at + WAIT)
        else {
            return Ok(View::Gone);
        };
        let connection = match &request.answer {
            Answer::Waiting | Answer::Approving => {
                return Ok(View::Wait {
                    code: request.code.clone(),
                    pending: request.pending(id),
                });
            }
            Answer::Approved(connection) => Some(connection.clone()),
            Answer::Denied => None,
        };
        let Asked {
            app,
            redirect,
            state,
            challenge,
            ..
        } = request.asked.clone();
        self.requests.remove(id);
        let code = match connection {
            Some(connection) => {
                let code = secret::token("knc_")?;
                self.codes.push(Code {
                    hash: secret::hash(&code),
                    connection,
                    client_id: app.id,
                    redirect: redirect.clone(),
                    challenge,
                    expires_at: now + CODE_LIFE,
                    used: false,
                });
                Some(code)
            }
            None => None,
        };
        let mut pairs = vec![match &code {
            Some(code) => ("code", code.as_str()),
            None => ("error", "access_denied"),
        }];
        if let Some(state) = &state {
            pairs.push(("state", state));
        }
        pairs.push(("iss", issuer));
        Ok(View::Go(with_query(&redirect, &pairs)))
    }

    /// The requests waiting for the person, newest first.
    pub fn pending(&self, now: i64) -> Vec<Pending> {
        let mut list: Vec<Pending> = self
            .requests
            .iter()
            .filter(|(_, r)| r.answer == Answer::Waiting && now < r.created_at + WAIT)
            .map(|(id, r)| r.pending(id))
            .collect();
        list.sort_by(|a, b| b.created_at.cmp(&a.created_at).then(a.id.cmp(&b.id)));
        list
    }

    /// Takes the request that shows `code` to approve it. It keeps showing the code until
    /// [`Door::approved`] or [`Door::put_back`].
    pub fn take(&mut self, code: &str, now: i64) -> Option<(String, Asked)> {
        let (id, request) = self.requests.iter_mut().find(|(_, r)| {
            r.code == code && r.answer == Answer::Waiting && now < r.created_at + WAIT
        })?;
        request.answer = Answer::Approving;
        Some((id.clone(), request.asked.clone()))
    }

    /// The request that shows `code`, without answering it.
    pub fn find(&self, code: &str, now: i64) -> Option<Pending> {
        self.requests
            .iter()
            .find(|(_, r)| {
                r.code == code && r.answer == Answer::Waiting && now < r.created_at + WAIT
            })
            .map(|(id, r)| r.pending(id))
    }

    /// Leaves a request waiting again: it could not be approved.
    pub fn put_back(&mut self, id: &str) {
        if let Some(request) = self.requests.get_mut(id) {
            request.answer = Answer::Waiting;
        }
    }

    /// The request `id` was approved: `agent`, with the key `fingerprint`, was made for it.
    pub fn approved(
        &mut self,
        id: &str,
        agent: &str,
        fingerprint: &str,
        approved_by: &str,
        now: i64,
    ) -> io::Result<Connection> {
        let request = self
            .requests
            .get_mut(id)
            .ok_or_else(|| io::Error::other("the request is not waiting any more"))?;
        let asked = &request.asked;
        let connection = Connection {
            id: secret::id()?,
            agent: agent.to_string(),
            fingerprint: fingerprint.to_string(),
            app: asked.app.clone(),
            returns_to: host_of(&asked.redirect).0,
            resource: asked.resource.clone(),
            approved_by: approved_by.to_string(),
            created_at: now,
            last_used_at: None,
            access: Vec::new(),
            refresh: None,
            spent: Vec::new(),
        };
        request.answer = Answer::Approved(connection.id.clone());
        for registered in &mut self.saved.registered {
            registered.approved |= registered.app.id == connection.app.id;
        }
        self.saved.connections.push(connection.clone());
        if let Err(e) = self.save() {
            self.saved.connections.pop();
            self.put_back(id);
            return Err(e);
        }
        Ok(connection)
    }

    /// The person denied the request `id`. Returns whether it was waiting.
    pub fn deny(&mut self, id: &str) -> bool {
        match self.requests.get_mut(id) {
            Some(request) if request.answer == Answer::Waiting => {
                request.answer = Answer::Denied;
                true
            }
            _ => false,
        }
    }

    /// The person denied every request that waits. Returns how many.
    pub fn deny_all(&mut self) -> usize {
        let waiting = self
            .requests
            .values_mut()
            .filter(|r| r.answer == Answer::Waiting);
        waiting.map(|r| r.answer = Answer::Denied).count()
    }

    /// The connections, newest first.
    pub fn connections(&self) -> Vec<Connection> {
        let mut list = self.saved.connections.clone();
        list.reverse();
        list
    }

    /// Ends a connection: its tokens stop working now.
    pub fn remove(&mut self, id: &str) -> io::Result<Option<Connection>> {
        let Some(at) = self.saved.connections.iter().position(|c| c.id == id) else {
            return Ok(None);
        };
        let connection = self.saved.connections.remove(at);
        self.codes.retain(|c| c.connection != id);
        self.save()?;
        Ok(Some(connection))
    }

    /// Exchanges an authorization code for tokens.
    pub fn exchange(
        &mut self,
        code: &str,
        client_id: &str,
        redirect: Option<&str>,
        verifier: &str,
        resource: Option<&str>,
        now: i64,
    ) -> Result<Tokens, Refused> {
        let hash = secret::hash(code);
        let found = self
            .codes
            .iter_mut()
            .find(|c| c.hash == hash)
            .ok_or(Refused::Grant)?;
        let id = found.connection.clone();
        if found.used {
            return Err(self.reused(&id));
        }
        let well_formed = (43..=128).contains(&verifier.len())
            && verifier
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-._~".contains(&b));
        if now >= found.expires_at
            || found.client_id != client_id
            || redirect.is_some_and(|r| r != found.redirect)
            || !well_formed
            || secret::hash(verifier) != found.challenge
        {
            return Err(Refused::Grant);
        }
        found.used = true;
        self.issue(&id, resource, now)
    }

    /// Exchanges a refresh token for new tokens. The old one stops working, and using it again
    /// ends the connection.
    pub fn refresh(
        &mut self,
        token: &str,
        client_id: &str,
        resource: Option<&str>,
        now: i64,
    ) -> Result<Tokens, Refused> {
        let hash = secret::hash(token);
        let mut found = None;
        let mut spent = None;
        for c in &self.saved.connections {
            if c.refresh.as_ref().is_some_and(|r| r.hash == hash) {
                found = Some(c);
            } else if c.spent.contains(&hash) {
                spent = Some(c.id.clone());
            }
        }
        if let Some(id) = spent {
            return Err(self.reused(&id));
        }
        let connection = found
            .filter(|c| {
                c.app.id == client_id && c.refresh.as_ref().is_some_and(|r| now < r.expires_at)
            })
            .ok_or(Refused::Grant)?;
        let id = connection.id.clone();
        self.issue(&id, resource, now)
    }

    fn reused(&mut self, id: &str) -> Refused {
        match self.remove(id) {
            Ok(Some(connection)) => Refused::Reused(Box::new(connection)),
            Ok(None) => Refused::Grant,
            Err(e) => Refused::Failed(e.to_string()),
        }
    }

    fn issue(&mut self, id: &str, resource: Option<&str>, now: i64) -> Result<Tokens, Refused> {
        let connection = self
            .saved
            .connections
            .iter_mut()
            .find(|c| c.id == id)
            .ok_or(Refused::Grant)?;
        if resource.is_some_and(|r| r != connection.resource) {
            return Err(Refused::Target);
        }
        let tokens = Tokens {
            access: secret::token("kna_")?,
            refresh: secret::token("knr_")?,
        };
        connection.access.retain(|t| now < t.expires_at);
        if connection.access.len() >= MAX_ACCESS {
            connection.access.remove(0);
        }
        connection.access.push(Kept {
            hash: secret::hash(&tokens.access),
            expires_at: now + ACCESS_LIFE,
        });
        let old = connection.refresh.replace(Kept {
            hash: secret::hash(&tokens.refresh),
            expires_at: now + REFRESH_LIFE,
        });
        if let Some(old) = old {
            if connection.spent.len() >= MAX_SPENT {
                connection.spent.remove(0);
            }
            connection.spent.push(old.hash);
        }
        self.save()?;
        Ok(tokens)
    }

    /// The connection an access token belongs to, when it is valid for `resource` now.
    pub fn admit(&mut self, token: &str, resource: &str, now: i64) -> Option<Connection> {
        let hash = secret::hash(token);
        let connection = self.saved.connections.iter_mut().find(|c| {
            c.access
                .iter()
                .any(|t| t.hash == hash && now < t.expires_at)
        })?;
        if connection.resource != resource {
            return None;
        }
        connection.last_used_at = Some(now);
        self.stale = true;
        let mut light = connection.clone();
        light.spent = Vec::new();
        Some(light)
    }

    /// A program gives a token back (RFC 7009). An access token stops working; a refresh token
    /// ends the connection, which is returned so its agent is revoked.
    pub fn give_back(&mut self, token: &str) -> io::Result<Option<Connection>> {
        let hash = secret::hash(token);
        let mut ended = None;
        let mut changed = false;
        for c in &mut self.saved.connections {
            if c.refresh.as_ref().is_some_and(|r| r.hash == hash) {
                ended = Some(c.id.clone());
            }
            let before = c.access.len();
            c.access.retain(|t| t.hash != hash);
            changed |= c.access.len() != before;
        }
        if let Some(id) = ended {
            return self.remove(&id);
        }
        if changed {
            self.save()?;
        }
        Ok(None)
    }

    /// Forgets what expired, writes when connections were last used, and returns the
    /// connections that are over: never finished, or not used for so long that their refresh
    /// token expired. Their agents must be revoked.
    pub fn sweep(&mut self, now: i64) -> io::Result<Vec<Connection>> {
        self.requests.retain(|_, r| now < r.created_at + WAIT);
        self.codes.retain(|c| now < c.expires_at + WAIT);
        let before = self.saved.registered.len();
        self.saved
            .registered
            .retain(|r| r.approved || now < r.created_at + DAY);
        let over = |c: &Connection| match &c.refresh {
            Some(refresh) => now >= refresh.expires_at,
            None => now >= c.created_at + WAIT + CODE_LIFE,
        };
        let (ended, kept) = std::mem::take(&mut self.saved.connections)
            .into_iter()
            .partition(over);
        self.saved.connections = kept;
        let ended: Vec<Connection> = ended;
        if self.stale || !ended.is_empty() || self.saved.registered.len() != before {
            self.save()?;
        }
        Ok(ended)
    }
}

/// Whether `redirect` is one of the addresses of `app`.
pub fn may_return_to(app: &App, redirect: &str) -> bool {
    crate::url::check_redirect(redirect).is_ok()
        && app
            .redirects
            .iter()
            .any(|known| same_redirect(known, redirect))
}
