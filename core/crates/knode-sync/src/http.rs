//! A Knode Cloud server as carrier, as `PROTOCOL.md` of knodemd/cloud says. The server never gets
//! anything it can read, and nothing it answers is believed: members, roles and keys come from the
//! log that the engine checks, and updates and snapshots from their signatures.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, sync_channel};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as BASE64;
use flate2::read::GzDecoder;
use knode_format::NodeId;
use serde_json::{Value, json};
use ureq::http::{Method, Request, Response, StatusCode};
use ureq::{Agent, Body, SendBody};

use crate::keys::{Person, plain_text};
use crate::transport::{
    Invitation, Invite, Page, RemoteMember, RemoteSpace, Role, SealedKey, SealedSnapshot,
    SealedUpdate, SharedLink, SpaceState, Teams, Transport, TransportError, TransportResult, Usage,
};

const CONNECT: Duration = Duration::from_secs(15);
/// How long an answer may take to start, and a small one to arrive.
const TIMEOUT: Duration = Duration::from_secs(60);
/// The slowest a file may go, in bytes a second: the server gives up below 4 KiB.
const SLOWEST: u64 = 8 * 1024;
/// How much is asked for at a time, in bytes: what a line that is cut may lose.
const PULL_BYTES: usize = 1024 * 1024;
const MAX_ANSWER: u64 = 64 * 1024 * 1024;
const MAX_FILE: u64 = 1024 * 1024 * 1024;
/// How many times a download goes on from where it stopped without a single byte more.
const RESUMES: u32 = 4;
/// A sign-in lasts 30 days. One this old is changed for a new one.
const RENEW_AFTER: Duration = Duration::from_secs(10 * 24 * 60 * 60);
/// The server says something every 25 seconds. A line quiet for longer is dead.
const QUIET: Duration = Duration::from_secs(70);
/// More entries than any log of the server has.
const MAX_LOG: usize = 200_000;
/// And how many bytes, the same as the largest file.
const MAX_LOG_BYTES: usize = 256 * 1024 * 1024;
/// The longest line of news that is read.
const MAX_LINE: u64 = 64 * 1024;
/// How much a log may ask for in one request.
const LOG_PAGE: usize = 1000;

/// Sync through a Knode Cloud server.
pub struct HttpTransport {
    url: String,
    host: String,
    person: Person,
    device: String,
    device_name: String,
    agent: Agent,
    tokens: Mutex<HashMap<String, Token>>,
    events: Mutex<Option<Events>>,
    paused: AtomicBool,
    meter: Meter,
}

const PAUSED: &str = "sync is paused";

/// How much of what a round downloads is here.
#[derive(Default)]
struct Meter {
    received: AtomicU64,
    expected: AtomicU64,
}

impl Meter {
    /// More is on its way, after all that was expected before.
    fn expects(&self, bytes: u64) {
        let received = self.received.load(Ordering::Relaxed);
        self.expected
            .store(received.saturating_add(bytes), Ordering::Relaxed);
    }
}

/// Reads until it is paused, and counts.
struct Pausing<'a, R> {
    inner: R,
    paused: &'a AtomicBool,
    meter: Option<&'a Meter>,
}

impl<R: Read> Read for Pausing<'_, R> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        if self.paused.load(Ordering::Relaxed) {
            return Err(std::io::Error::other(PAUSED));
        }
        let read = self.inner.read(buffer)?;
        if let Some(meter) = self.meter {
            meter.received.fetch_add(read as u64, Ordering::Relaxed);
        }
        Ok(read)
    }
}

#[derive(Clone)]
struct Token {
    text: String,
    since: SystemTime,
}

/// The line on which the server says that something changed.
struct Events {
    lines: Receiver<bool>,
    heard: Instant,
}

/// A device that signed in to the account, as the server lists them. Each space syncs under an id
/// of its own on every device, so a device has several.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignedDevice {
    /// The id of the device.
    pub id: String,
    /// The name it gave.
    pub name: String,
    /// When it signed in first, in seconds since 1970.
    pub created_at: i64,
    /// When it asked for something last.
    pub last_seen_at: i64,
    /// Whether it is this one.
    pub current: bool,
    /// The ids its spaces sync under.
    pub others: Vec<String>,
}

/// How a pairing is, as the server tells the person who opened it.
pub(crate) enum PairingPhase {
    Waiting,
    Asking {
        box_key: [u8; 32],
        name_ct: Vec<u8>,
        proof: Vec<u8>,
    },
    Answered,
    Taken,
    Contested,
}

/// How long a pairing has left, in seconds and never more than an hour.
fn lasts(answer: &Value) -> TransportResult<i64> {
    let lasts = number(&answer["expires_in"], "how long it lasts")?;
    Ok(lasts.min(3600) as i64)
}

enum Sent<'a> {
    Nothing,
    /// Nothing, and the answer may come compressed: bytes are text in JSON, a third longer.
    Packs,
    Json(Value),
    Bytes(&'a [u8], Vec<(&'static str, String)>),
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn unreachable(e: impl std::fmt::Display) -> TransportError {
    TransportError::Unreachable(e.to_string())
}

fn odd(what: &str) -> TransportError {
    TransportError::refused(
        "bad_answer",
        format!("the server gave an answer without {what}"),
    )
}

fn bytes(value: &Value, what: &str) -> TransportResult<Vec<u8>> {
    value
        .as_str()
        .and_then(|text| BASE64.decode(text).ok())
        .ok_or_else(|| odd(what))
}

/// A header that is a number of bytes.
fn length(answer: &Response<Body>, name: &str) -> Option<u64> {
    answer.headers().get(name)?.to_str().ok()?.parse().ok()
}

fn is_packed(answer: &Response<Body>) -> bool {
    let how = answer.headers().get("content-encoding");
    how.is_some_and(|how| how.as_bytes().eq_ignore_ascii_case(b"gzip"))
}

/// An answer that came compressed, which may not be bigger than one that did not.
fn unpacked(bytes: &[u8]) -> TransportResult<Vec<u8>> {
    let mut plain = Vec::new();
    GzDecoder::new(bytes)
        .take(MAX_ANSWER + 1)
        .read_to_end(&mut plain)
        .map_err(|_| odd("an answer that is whole"))?;
    if plain.len() as u64 > MAX_ANSWER {
        return Err(odd("an answer of a size that fits"));
    }
    Ok(plain)
}

fn text(value: &Value, what: &str) -> TransportResult<String> {
    value.as_str().map(str::to_owned).ok_or_else(|| odd(what))
}

fn number(value: &Value, what: &str) -> TransportResult<u64> {
    value.as_u64().ok_or_else(|| odd(what))
}

fn epoch(value: &Value) -> TransportResult<u32> {
    u32::try_from(number(value, "an epoch")?).map_err(|_| odd("an epoch"))
}

fn time(value: &Value, what: &str) -> TransportResult<i64> {
    value.as_i64().ok_or_else(|| odd(what))
}

fn hash(value: &Value, what: &str) -> TransportResult<[u8; 32]> {
    bytes(value, what)?.try_into().map_err(|_| odd(what))
}

fn role(value: &Value) -> TransportResult<Role> {
    value
        .as_str()
        .and_then(Role::parse)
        .ok_or_else(|| odd("a role"))
}

fn list<'a>(value: &'a Value, what: &str) -> TransportResult<&'a Vec<Value>> {
    value.as_array().ok_or_else(|| odd(what))
}

/// The id of a space: it goes in addresses and names files, so it is nothing else.
fn space_id(value: &Value) -> TransportResult<String> {
    let id = text(value, "the id of a space")?;
    NodeId::parse(&id).map_err(|_| odd("the id of a space"))?;
    Ok(id)
}

/// Whether a code can be a part of an address.
fn code_is_safe(code: &str) -> bool {
    let ok = |b: u8| b.is_ascii_alphanumeric() || b == b'-' || b == b'_';
    (1..=128).contains(&code.len()) && code.bytes().all(ok)
}

fn no_invitation() -> TransportError {
    TransportError::refused(
        "no_invitation",
        "the invitation does not exist, was used or has ended: ask for another",
    )
}

/// What the server answered instead of a success.
fn failure(status: StatusCode, retry_after: Option<u64>, said: &Value) -> TransportError {
    let code = said["error"]["code"].as_str().unwrap_or_default();
    let message = said["error"]["message"]
        .as_str()
        .map_or_else(|| format!("the server answered {status}"), plain_text);
    match (status, code) {
        (_, "seq_conflict") => TransportError::Conflict,
        (_, "log_conflict") => TransportError::LogConflict,
        (_, "device_revoked") => TransportError::SignedOut,
        (_, "sign_in_failed") => TransportError::UnknownAccount,
        (StatusCode::TOO_MANY_REQUESTS | StatusCode::SERVICE_UNAVAILABLE, _) => {
            TransportError::Wait {
                seconds: retry_after.unwrap_or(30).clamp(1, 3600),
                message: "the server asks to wait a moment".into(),
            }
        }
        // The disk of the server is full: waiting a little does not help, and a person must know.
        (StatusCode::INSUFFICIENT_STORAGE, _) => TransportError::refused("disk_full", message),
        // The server says what is not there. Without its code something else answered, such as a
        // proxy, and nothing is known.
        (StatusCode::NOT_FOUND, "not_found") => TransportError::NotFound,
        (StatusCode::NOT_FOUND, "") => TransportError::Unreachable(message),
        (StatusCode::REQUEST_TIMEOUT, _) => TransportError::Unreachable(message),
        _ if status.is_server_error() => TransportError::Unreachable(message),
        _ if status.is_redirection() => TransportError::refused(
            "redirected",
            "the server sends to another address: check the one you wrote",
        ),
        _ => TransportError::refused(code, message),
    }
}

/// The address of a server as its scheme, host and port, and the host as it is signed.
pub(crate) fn server_address(url: &str) -> TransportResult<(String, String)> {
    let bad = |why: &str| TransportError::refused("bad_address", format!("{url}: {why}"));
    let uri: ureq::http::Uri = url
        .trim()
        .trim_end_matches('/')
        .parse()
        .map_err(|_| bad("it is not an address"))?;
    let scheme = uri.scheme_str().unwrap_or_default().to_lowercase();
    let host = uri.host().unwrap_or_default().to_lowercase();
    if host.is_empty() || !["https", "http"].contains(&scheme.as_str()) {
        return Err(bad("write it as https://example.com"));
    }
    if !uri.path().trim_end_matches('/').is_empty()
        || uri.authority().is_some_and(|a| a.as_str().contains('@'))
    {
        return Err(bad("write only the server, without a path or a user"));
    }
    // Without TLS only on this machine: the token would travel in the open.
    if scheme == "http" && !["localhost", "127.0.0.1", "[::1]"].contains(&host.as_str()) {
        return Err(bad("it must start with https://"));
    }
    let usual = if scheme == "https" { 443 } else { 80 };
    let signed = match uri.port_u16() {
        Some(port) if port != usual => format!("{host}:{port}"),
        _ => host,
    };
    Ok((format!("{scheme}://{signed}"), signed))
}

fn agent(send: Duration, receive: Duration) -> Agent {
    Agent::config_builder()
        .timeout_connect(Some(CONNECT))
        .timeout_send_body(Some(send))
        .timeout_recv_response(Some(TIMEOUT))
        .timeout_recv_body(Some(receive))
        .http_status_as_error(false)
        // A redirect could take the token to another server.
        .max_redirects(0)
        .build()
        .into()
}

impl HttpTransport {
    /// Sync through the server at `url`, as this person on this device.
    pub fn new(
        url: &str,
        person: Person,
        device: &str,
        device_name: &str,
    ) -> TransportResult<HttpTransport> {
        let (url, host) = server_address(url)?;
        Ok(HttpTransport {
            url,
            host,
            person,
            device: device.to_owned(),
            device_name: device_name.to_owned(),
            agent: agent(TIMEOUT * 5, TIMEOUT * 5),
            tokens: Mutex::default(),
            events: Mutex::default(),
            paused: AtomicBool::new(false),
            meter: Meter::default(),
        })
    }

    /// While it is paused nothing is asked, and a file on its way stops: whoever syncs is told that
    /// the server cannot be reached, and lets go of the space. For a phone that is about to sleep.
    pub fn pause(&self, paused: bool) {
        self.paused.store(paused, Ordering::Relaxed);
    }

    /// Counts from nothing again, before a round.
    pub fn start_counting(&self) {
        self.meter.received.store(0, Ordering::Relaxed);
        self.meter.expected.store(0, Ordering::Relaxed);
    }

    /// How many bytes came since [`start_counting`](Self::start_counting), and about how many there
    /// are in all as far as the server said. For a progress bar: ask at any time.
    pub fn counted(&self) -> (u64, u64) {
        let received = self.meter.received.load(Ordering::Relaxed);
        let expected = self.meter.expected.load(Ordering::Relaxed);
        (received, expected.max(received))
    }

    fn check_pause(&self) -> TransportResult<()> {
        match self.paused.load(Ordering::Relaxed) {
            true => Err(unreachable(PAUSED)),
            false => Ok(()),
        }
    }

    /// Opens the account of the person on the server. One that is there already stays as it is.
    /// `invite` is a code from whoever runs the server, or of an invitation to a space.
    pub fn register(&self, name: &str, invite: Option<&str>) -> TransportResult<()> {
        let mut body = json!({
            "sign_key": BASE64.encode(self.person.sign_key()),
            "box_key": BASE64.encode(self.person.box_key()),
            "name": name,
            "signature": BASE64.encode(self.person.sign_account(name, &self.host)),
        });
        if let Some(invite) = invite {
            body["invite"] = invite.into();
        }
        self.send(Method::POST, "/v1/accounts", &Sent::Json(body), None)
            .map_err(|e| match e {
                TransportError::Refused { code, .. } if code == "bad_signature" => {
                    TransportError::refused(
                        "wrong_host",
                        "the server goes by another address than the one you wrote: ask whoever \
                         runs it",
                    )
                }
                other => other,
            })?;
        Ok(())
    }

    /// What the server says about itself: its name, its version and who may open an account.
    pub fn server(&self) -> TransportResult<Value> {
        self.json(Method::GET, "/v1/server", &Sent::Nothing, None)
    }

    /// The host the person signs, as in the address.
    pub fn host(&self) -> &str {
        &self.host
    }

    /// The name the others see the person with.
    pub fn my_name(&self) -> TransportResult<String> {
        text(&self.get("/v1/me")?["name"], "a name")
    }

    /// Changes the name the others see the person with.
    pub fn rename_me(&self, name: &str) -> TransportResult<()> {
        self.ask(Method::PATCH, "/v1/me", json!({ "name": name }))?;
        Ok(())
    }

    /// The devices that signed in to the account.
    pub fn devices(&self) -> TransportResult<Vec<SignedDevice>> {
        let answer = self.get("/v1/devices")?;
        let (mut devices, mut spaces) = (Vec::new(), Vec::new());
        for device in list(&answer, "the devices")? {
            let id = text(&device["device_id"], "a device")?;
            let name = text(&device["name"], "a name")?;
            let device = SignedDevice {
                current: id == self.device,
                id,
                created_at: time(&device["created_at"], "a time")?,
                last_seen_at: time(&device["last_seen_at"], "a time")?,
                name,
                others: Vec::new(),
            };
            match device.name.rsplit_once(" #") {
                Some((_, owner)) if NodeId::parse(owner).is_ok() => {
                    spaces.push((owner.to_owned(), device));
                }
                _ => devices.push(device),
            }
        }
        for (owner, space) in spaces {
            let found = devices.iter_mut().find(|d| d.id == owner);
            match found {
                Some(device) => {
                    device.last_seen_at = device.last_seen_at.max(space.last_seen_at);
                    device.others.push(space.id);
                }
                // Its device is gone from the list: it can still be signed out.
                None => devices.push(space),
            }
        }
        Ok(devices)
    }

    /// Gives a device another name. The names of the ids its spaces sync under say the id of the
    /// device, so they stay.
    pub fn rename_device(&self, device: &str, name: &str) -> TransportResult<()> {
        // It goes in an address.
        NodeId::parse(device).map_err(|_| TransportError::NotFound)?;
        let body = json!({ "name": name });
        self.ask(Method::PATCH, &format!("/v1/devices/{device}"), body)
            .map_err(|e| match e {
                TransportError::Refused { code, .. } if code == "method_not_allowed" => {
                    TransportError::refused(
                        "old_server",
                        "the server is too old to change the name of a device",
                    )
                }
                other => other,
            })?;
        Ok(())
    }

    /// Signs a device out, at once and for good, with the ids its spaces sync under. It does not
    /// keep out someone who has the recovery phrase: they come in as another device.
    pub fn sign_out(&self, device: &str) -> TransportResult<()> {
        let found = self.devices()?.into_iter().find(|d| d.id == device);
        let found = found.ok_or(TransportError::NotFound)?;
        let mut ids: Vec<_> = std::iter::once(&found.id).chain(&found.others).collect();
        // The id of the device first, which is the one that signs the rest in; but this one last,
        // because it is who asks.
        if found.current {
            ids.rotate_left(1);
        }
        for id in ids {
            self.ask(Method::DELETE, &format!("/v1/devices/{id}"), Value::Null)?;
        }
        Ok(())
    }

    /// The name a device goes by. That of a space says which device it is on.
    fn name_of(&self, device: &str) -> String {
        if device == self.device {
            return self.device_name.clone();
        }
        let short: String = self.device_name.chars().take(60).collect();
        format!("{short} #{}", self.device)
    }

    pub(crate) fn url(&self) -> &str {
        &self.url
    }

    pub(crate) fn person(&self) -> &Person {
        &self.person
    }

    /// Opens a pairing and says how many seconds it lasts. See [`crate::pairing`].
    pub(crate) fn open_pairing(&self, id: &str) -> TransportResult<i64> {
        let body = json!({ "pairing_id": id });
        lasts(&self.ask(Method::POST, "/v1/pairings", body)?)
    }

    /// How a pairing of this person is, once it changes or after `wait`.
    pub(crate) fn pairing(&self, id: &str, wait: Duration) -> TransportResult<PairingPhase> {
        let answer = self.get(&format!("/v1/pairings/{id}?wait={}", wait.as_secs()))?;
        Ok(
            match text(&answer["state"], "how the pairing is")?.as_str() {
                "waiting" => PairingPhase::Waiting,
                "asking" => {
                    let request = &answer["request"];
                    PairingPhase::Asking {
                        box_key: hash(&request["box_key"], "a key")?,
                        name_ct: bytes(&request["name_ct"], "a name")?,
                        proof: bytes(&request["proof"], "a proof")?,
                    }
                }
                "answered" => PairingPhase::Answered,
                "taken" => PairingPhase::Taken,
                "contested" => PairingPhase::Contested,
                _ => return Err(odd("how the pairing is")),
            },
        )
    }

    pub(crate) fn answer_pairing(&self, id: &str, ct: &[u8]) -> TransportResult<()> {
        let body = json!({ "ct": BASE64.encode(ct) });
        self.ask(Method::POST, &format!("/v1/pairings/{id}/answer"), body)?;
        Ok(())
    }

    pub(crate) fn close_pairing(&self, id: &str) -> TransportResult<()> {
        self.ask(Method::DELETE, &format!("/v1/pairings/{id}"), Value::Null)?;
        Ok(())
    }

    /// Asks to come in, without an account, and says how many seconds there are left.
    pub(crate) fn ask_pairing(
        &self,
        id: &str,
        box_key: &[u8; 32],
        name_ct: &[u8],
        proof: &[u8],
    ) -> TransportResult<i64> {
        let body = json!({
            "box_key": BASE64.encode(box_key),
            "name_ct": BASE64.encode(name_ct),
            "proof": BASE64.encode(proof),
        });
        let path = format!("/v1/pairings/{id}/request");
        lasts(&self.json(Method::POST, &path, &Sent::Json(body), None)?)
    }

    /// The answer for the device that asked with this key, without an account, once.
    pub(crate) fn take_pairing(
        &self,
        id: &str,
        box_key: &[u8; 32],
        wait: Duration,
    ) -> TransportResult<Option<Vec<u8>>> {
        let body = json!({ "box_key": BASE64.encode(box_key), "wait": wait.as_secs() });
        let path = format!("/v1/pairings/{id}/take");
        let answer = self.json(Method::POST, &path, &Sent::Json(body), None)?;
        match answer.get("ct") {
            Some(ct) => bytes(ct, "an answer").map(Some),
            None => Ok(None),
        }
    }

    /// The new device has the answer.
    pub(crate) fn end_pairing(&self, id: &str, box_key: &[u8; 32]) -> TransportResult<()> {
        let body = json!({ "box_key": BASE64.encode(box_key) });
        let path = format!("/v1/pairings/{id}/done");
        self.json(Method::POST, &path, &Sent::Json(body), None)?;
        Ok(())
    }

    /// Whether the server can connect devices with a QR, asked without an account and with
    /// little patience.
    pub fn knows_pairings(&self) -> TransportResult<bool> {
        let agent: Agent = Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(4)))
            .http_status_as_error(false)
            .max_redirects(0)
            .build()
            .into();
        let answer = self.request(&agent, Method::GET, "/v1/pairings", &Sent::Nothing, None)?;
        match Self::good(answer) {
            // Something answered, and not that it has no such address.
            Ok(_) | Err(TransportError::Refused { .. }) => Ok(true),
            Err(TransportError::NotFound) => Ok(false),
            Err(e) => Err(e),
        }
    }

    fn request(
        &self,
        agent: &Agent,
        method: Method,
        path: &str,
        body: &Sent<'_>,
        token: Option<&str>,
    ) -> TransportResult<Response<Body>> {
        self.check_pause()?;
        let mut request = Request::builder()
            .method(method)
            .uri(format!("{}{path}", self.url));
        if let Some(token) = token {
            request = request.header("Authorization", format!("Bearer {token}"));
        }
        let answer = match body {
            Sent::Nothing => agent.run(request.body(()).map_err(unreachable)?),
            Sent::Packs => agent.run(
                request
                    .header("Accept-Encoding", "gzip")
                    .body(())
                    .map_err(unreachable)?,
            ),
            Sent::Json(value) => agent.run(
                request
                    .header("Content-Type", "application/json")
                    .body(value.to_string())
                    .map_err(unreachable)?,
            ),
            Sent::Bytes(bytes, headers) => {
                for (name, value) in headers {
                    request = request.header(*name, value);
                }
                agent.run(
                    request
                        .header("Content-Type", "application/octet-stream")
                        .header("Content-Length", bytes.len())
                        .body(SendBody::from_reader(&mut Pausing {
                            inner: *bytes,
                            paused: &self.paused,
                            meter: None,
                        }))
                        .map_err(unreachable)?,
                )
            }
        };
        answer.map_err(unreachable)
    }

    /// Turns an answer that is not a success into an error.
    fn good(mut answer: Response<Body>) -> TransportResult<Response<Body>> {
        let status = answer.status();
        if status.is_success() {
            return Ok(answer);
        }
        let wait = answer.headers().get("retry-after");
        let wait = wait.and_then(|v| v.to_str().ok()?.trim().parse().ok());
        let is_packed = is_packed(&answer);
        let said: Value = answer
            .body_mut()
            .with_config()
            .limit(64 * 1024)
            .read_to_vec()
            .ok()
            .and_then(|b| {
                if is_packed {
                    unpacked(&b).ok()
                } else {
                    Some(b)
                }
            })
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        Err(failure(status, wait, &said))
    }

    fn send(
        &self,
        method: Method,
        path: &str,
        body: &Sent<'_>,
        token: Option<&str>,
    ) -> TransportResult<Response<Body>> {
        Self::good(self.request(&self.agent, method, path, body, token)?)
    }

    fn json(
        &self,
        method: Method,
        path: &str,
        body: &Sent<'_>,
        token: Option<&str>,
    ) -> TransportResult<Value> {
        let mut answer = self.send(method, path, body, token)?;
        if answer.status() == StatusCode::NO_CONTENT {
            return Ok(Value::Null);
        }
        let is_packed = is_packed(&answer);
        let meter = matches!(body, Sent::Packs).then_some(&self.meter);
        if let Some(meter) = meter {
            let left = length(&answer, "knode-left").unwrap_or(0);
            meter.expects(
                length(&answer, "content-length")
                    .unwrap_or(0)
                    .saturating_add(left),
            );
        }
        let mut said = Vec::new();
        Pausing {
            inner: answer.body_mut().with_config().limit(MAX_ANSWER).reader(),
            paused: &self.paused,
            meter,
        }
        .read_to_end(&mut said)
        .map_err(unreachable)?;
        if is_packed {
            said = unpacked(&said)?;
        }
        serde_json::from_slice(&said).map_err(|_| odd("valid JSON"))
    }

    fn sign_in(&self, device: &str) -> TransportResult<Token> {
        let account = self.person.account_id();
        let challenge = self.json(
            Method::POST,
            "/v1/sessions/challenge",
            &Sent::Json(json!({ "account_id": account })),
            None,
        )?;
        let nonce = bytes(&challenge["nonce"], "a nonce")?;
        let signature = self.person.sign_session(&nonce, device, &self.host);
        let answer = self.json(
            Method::POST,
            "/v1/sessions",
            &Sent::Json(json!({
                "account_id": account,
                "device_id": device,
                "device_name": self.name_of(device),
                "nonce": BASE64.encode(&nonce),
                "signature": BASE64.encode(signature),
            })),
            None,
        )?;
        Ok(Token {
            text: text(&answer["token"], "a token")?,
            since: SystemTime::now(),
        })
    }

    /// A token for a device, signing in when there is none. `over` is one that does not work.
    fn token(&self, device: &str, over: Option<&str>) -> TransportResult<String> {
        let mut tokens = lock(&self.tokens);
        if tokens
            .get(device)
            .is_some_and(|t| Some(t.text.as_str()) == over)
        {
            tokens.remove(device);
        }
        if let Some(token) = tokens.get(device).cloned() {
            if token.since.elapsed().unwrap_or_default() < RENEW_AFTER {
                return Ok(token.text);
            }
            let path = "/v1/sessions/renew";
            let renewed = self
                .json(Method::POST, path, &Sent::Nothing, Some(&token.text))
                .and_then(|answer| text(&answer["token"], "a token"));
            if let Ok(text) = renewed {
                let since = SystemTime::now();
                tokens.insert(
                    device.to_owned(),
                    Token {
                        text: text.clone(),
                        since,
                    },
                );
                return Ok(text);
            }
            // The old one may still be good; else whoever uses it signs in again.
            return Ok(token.text);
        }
        let token = self.sign_in(device)?;
        tokens.insert(device.to_owned(), token.clone());
        Ok(token.text)
    }

    /// Runs something signed in as a device, signing in again once if the token is over.
    fn signed_in<T>(
        &self,
        device: &str,
        work: impl Fn(&str) -> TransportResult<T>,
    ) -> TransportResult<T> {
        let token = self.token(device, None)?;
        match work(&token) {
            Err(TransportError::Refused { code, .. }) if code == "unauthorized" => {
                work(&self.token(device, Some(&token))?)
            }
            done => done,
        }
    }

    fn get(&self, path: &str) -> TransportResult<Value> {
        self.ask(Method::GET, path, Value::Null)
    }

    fn ask(&self, method: Method, path: &str, body: Value) -> TransportResult<Value> {
        self.ask_as(&self.device, method, path, body)
    }

    fn ask_as(
        &self,
        device: &str,
        method: Method,
        path: &str,
        body: Value,
    ) -> TransportResult<Value> {
        let body = match body {
            Value::Null => Sent::Nothing,
            body => Sent::Json(body),
        };
        self.signed_in(device, |token| {
            self.json(method.clone(), path, &body, Some(token))
        })
    }

    /// The first answer for a file, and all of it: a download that stops goes on from there.
    fn file(&self, path: &str) -> TransportResult<Option<(Response<Body>, Vec<u8>)>> {
        let from = |at: usize| {
            self.signed_in(&self.device, |token| {
                self.check_pause()?;
                let range = match at {
                    0 => Vec::new(),
                    at => vec![("Range", format!("bytes={at}-"))],
                };
                let mut request = Request::get(format!("{}{path}", self.url))
                    .header("Authorization", format!("Bearer {token}"));
                for (name, value) in range {
                    request = request.header(name, value);
                }
                let answer = self.agent.run(request.body(()).map_err(unreachable)?);
                Self::good(answer.map_err(unreachable)?)
            })
        };
        let mut first = match from(0) {
            Ok(answer) if answer.status() == StatusCode::NO_CONTENT => return Ok(None),
            Ok(answer) => answer,
            Err(TransportError::NotFound) => return Ok(None),
            Err(e) => return Err(e),
        };
        let total = length(&first, "content-length");
        if total.is_some_and(|total| total > MAX_FILE) {
            return Err(TransportError::refused(
                "too_large",
                "the file is too large",
            ));
        }
        self.meter.expects(total.unwrap_or(0));
        let tag = |answer: &Response<Body>| answer.headers().get("knode-cursor").cloned();
        let mut out = Vec::new();
        let mut stuck = 0;
        let mut done = fill(&mut first, &mut out, &self.paused, &self.meter);
        while done.is_err() || total.is_some_and(|total| (out.len() as u64) < total) {
            let before = out.len();
            match from(before) {
                Ok(mut more) => {
                    // All of it again, or another file by now.
                    if more.status() != StatusCode::PARTIAL_CONTENT || tag(&more) != tag(&first) {
                        return Err(unreachable(
                            "the download was cut and another took its place",
                        ));
                    }
                    done = fill(&mut more, &mut out, &self.paused, &self.meter);
                }
                Err(e @ TransportError::Unreachable(_)) => done = Err(e),
                Err(e) => return Err(e),
            }
            stuck = if out.len() > before { 0 } else { stuck + 1 };
            if stuck >= RESUMES {
                return Err(done
                    .err()
                    .unwrap_or_else(|| unreachable("the download stops")));
            }
        }
        Ok(Some((first, out)))
    }

    /// Sends a file, however long it takes at a speed the server accepts.
    fn put_file(
        &self,
        path: &str,
        bytes: &[u8],
        headers: &[(&'static str, String)],
    ) -> TransportResult<()> {
        let slowest = TIMEOUT + Duration::from_secs(bytes.len() as u64 / SLOWEST);
        let agent = agent(slowest, TIMEOUT);
        self.signed_in(&self.device, |token| {
            let body = Sent::Bytes(bytes, headers.to_vec());
            Self::good(self.request(&agent, Method::PUT, path, &body, Some(token))?)
        })?;
        Ok(())
    }

    fn make_space(
        &self,
        id: &str,
        name_ct: &[u8],
        wrapped_key: &[u8],
        entry: &[u8],
        again: bool,
    ) -> TransportResult<()> {
        let mut body = json!({
            "space_id": id,
            "name_ct": BASE64.encode(name_ct),
            "wrapped_key": BASE64.encode(wrapped_key),
            "entry": BASE64.encode(entry),
        });
        if again {
            body["again"] = json!(true);
        }
        self.ask(Method::POST, "/v1/spaces", body)?;
        Ok(())
    }

    fn add_to_log(
        &self,
        space: &str,
        after: u64,
        entries: &[Vec<u8>],
        keys: &[SealedKey],
        again: bool,
    ) -> TransportResult<()> {
        let path = format!("/v1/spaces/{space}/log");
        let mut parts = entries.chunks(LOG_PAGE);
        let mut n = after;
        // The keys go with the last part, when everyone they are for is in.
        let last = parts.next_back().unwrap_or_default();
        for (part, keys) in parts.map(|p| (p, &[][..])).chain([(last, keys)]) {
            let mut body = json!({
                "expected_n": n,
                "entries": part.iter().map(|e| BASE64.encode(e)).collect::<Vec<_>>(),
                "wrapped_keys": sealed_keys(keys),
            });
            if again {
                body["again"] = json!(true);
            }
            self.ask(Method::POST, &path, body)?;
            n += part.len() as u64;
        }
        Ok(())
    }

    fn entries(&self, path: &str, after: u64) -> TransportResult<Vec<Vec<u8>>> {
        let mut out: Vec<Vec<u8>> = Vec::new();
        loop {
            let from = after + out.len() as u64;
            let answer = self.get(&format!("{path}?after={from}"))?;
            let page = list(&answer["entries"], "the log")?;
            for entry in page {
                out.push(bytes(entry, "an entry")?);
            }
            let more = answer["more"].as_bool().unwrap_or(false);
            if !more || page.is_empty() {
                return Ok(out);
            }
            if out.len() > MAX_LOG || out.iter().map(Vec::len).sum::<usize>() > MAX_LOG_BYTES {
                return Err(odd("an end of the log"));
            }
        }
    }

    fn connect_events(&self) -> TransportResult<Events> {
        // As long as a connection may last; the server ends it when the token does.
        let agent = agent(TIMEOUT, Duration::from_secs(24 * 60 * 60));
        let answer = self.signed_in(&self.device, |token| {
            let events = "/v1/events";
            Self::good(self.request(&agent, Method::GET, events, &Sent::Nothing, Some(token))?)
        })?;
        let (said, lines) = sync_channel(64);
        let reader = answer.into_body().into_reader();
        std::thread::Builder::new()
            .name("knode-sync-events".into())
            .spawn(move || {
                let mut reader = BufReader::new(reader);
                loop {
                    let mut line = String::new();
                    // One that does not end is not news: connect again.
                    match reader.by_ref().take(MAX_LINE).read_line(&mut line) {
                        Ok(_) if line.ends_with('\n') => {}
                        _ => return,
                    }
                    // `ready` too: something may have changed while nobody listened.
                    let news = line
                        .strip_prefix("event:")
                        .is_some_and(|e| ["update", "space", "ready"].contains(&e.trim()));
                    // It ends when nobody listens any more.
                    if (news || line.starts_with(':')) && said.send(news).is_err() {
                        return;
                    }
                }
            })
            .map_err(unreachable)?;
        Ok(Events {
            lines,
            heard: Instant::now(),
        })
    }
}

/// Reads what is left of an answer into `out`, as far as it goes.
fn fill(
    answer: &mut Response<Body>,
    out: &mut Vec<u8>,
    paused: &AtomicBool,
    meter: &Meter,
) -> TransportResult<()> {
    let left = MAX_FILE.saturating_sub(out.len() as u64);
    let inner = answer.body_mut().as_reader();
    let meter = Some(meter);
    let mut reader = Pausing {
        inner,
        paused,
        meter,
    }
    .take(left);
    reader.read_to_end(out).map(|_| ()).map_err(unreachable)
}

/// Percent-encodes what goes in a query.
fn query(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn sealed_keys(keys: &[SealedKey]) -> Value {
    let mut out = serde_json::Map::new();
    for key in keys {
        let list = out.entry(key.account.clone()).or_insert_with(|| json!([]));
        if let Some(list) = list.as_array_mut() {
            list.push(json!({ "epoch": key.epoch, "key": BASE64.encode(&key.key) }));
        }
    }
    Value::Object(out)
}

impl Transport for HttpTransport {
    fn describe(&self) -> String {
        self.url.clone()
    }

    fn spaces(&self) -> TransportResult<Vec<RemoteSpace>> {
        let answer = self.get("/v1/spaces")?;
        let mut out = Vec::new();
        for space in list(&answer, "the spaces")? {
            let mut keys = Vec::new();
            for key in space["wrapped_keys"].as_array().into_iter().flatten() {
                keys.push((epoch(&key["epoch"])?, bytes(&key["key"], "a key")?));
            }
            out.push(RemoteSpace {
                id: space_id(&space["space_id"])?,
                name_ct: bytes(&space["name_ct"], "a name")?,
                keys,
                waiting: space["status"] == "waiting",
            });
        }
        Ok(out)
    }

    fn create_space(
        &self,
        id: &str,
        name_ct: &[u8],
        wrapped_key: &[u8],
        entry: &[u8],
    ) -> TransportResult<()> {
        self.make_space(id, name_ct, wrapped_key, entry, false)
    }

    fn make_space_again(
        &self,
        id: &str,
        name_ct: &[u8],
        wrapped_key: &[u8],
        entry: &[u8],
    ) -> TransportResult<()> {
        self.make_space(id, name_ct, wrapped_key, entry, true)
    }

    fn log(&self, space: &str, after: u64) -> TransportResult<Vec<Vec<u8>>> {
        self.entries(&format!("/v1/spaces/{space}/log"), after)
    }

    fn append_log(
        &self,
        space: &str,
        after: u64,
        entries: &[Vec<u8>],
        keys: &[SealedKey],
    ) -> TransportResult<()> {
        self.add_to_log(space, after, entries, keys, false)
    }

    fn give_log_back(
        &self,
        space: &str,
        after: u64,
        entries: &[Vec<u8>],
        keys: &[SealedKey],
    ) -> TransportResult<()> {
        self.add_to_log(space, after, entries, keys, true)
    }

    fn state(&self, space: &str, device: &str) -> TransportResult<Option<SpaceState>> {
        let answer = self.ask_as(device, Method::GET, "/v1/spaces", Value::Null)?;
        let found = list(&answer, "the spaces")?
            .iter()
            .find(|s| s["space_id"] == space)
            .ok_or(TransportError::NotFound)?;
        let snapshot = &found["snapshot"];
        Ok(Some(SpaceState {
            last_seq: found["device_seq"].as_u64().unwrap_or(0),
            restored_at: found["restored_at"].as_i64(),
            snapshot: (!snapshot.is_null()).then(|| snapshot.to_string()),
        }))
    }

    fn teams(&self) -> Option<&dyn Teams> {
        Some(self)
    }

    fn push(&self, space: &str, updates: &[SealedUpdate]) -> TransportResult<()> {
        let Some(first) = updates.first() else {
            return Ok(());
        };
        let list: Vec<Value> = updates
            .iter()
            .map(|u| {
                json!({
                    "device_id": u.device,
                    "seq": u.seq,
                    "epoch": u.epoch,
                    "ct": BASE64.encode(&u.ct),
                    "signature": BASE64.encode(&u.signature),
                })
            })
            .collect();
        // The server takes updates of devices that signed in: a space put back from an old copy
        // goes on under a new one.
        let path = format!("/v1/spaces/{space}/updates");
        self.ask_as(
            &first.device,
            Method::POST,
            &path,
            json!({ "updates": list }),
        )?;
        Ok(())
    }

    fn pull(&self, space: &str, cursor: &str, limit: usize) -> TransportResult<Page> {
        let path = format!(
            "/v1/spaces/{space}/updates?after={}&limit={}&bytes={PULL_BYTES}",
            query(cursor),
            limit.clamp(1, 1000)
        );
        let answer = self.signed_in(&self.device, |token| {
            self.json(Method::GET, &path, &Sent::Packs, Some(token))
        })?;
        let mut updates = Vec::new();
        for update in list(&answer["updates"], "updates")? {
            updates.push(SealedUpdate {
                account: text(&update["account_id"], "an account")?,
                device: text(&update["device_id"], "a device")?,
                seq: number(&update["seq"], "a number")?,
                epoch: epoch(&update["epoch"])?,
                ct: bytes(&update["ct"], "bytes")?,
                signature: bytes(&update["signature"], "a signature")?,
            });
        }
        let next = text(&answer["cursor"], "a cursor")?;
        // One that says there is more and does not move would be asked for ever.
        let more = answer["more"].as_bool().unwrap_or(false) && next != cursor;
        Ok(Page {
            updates,
            cursor: next,
            more,
            ..Page::default()
        })
    }

    fn has_blob(&self, space: &str, id: &str) -> TransportResult<bool> {
        let path = format!("/v1/spaces/{space}/blobs/{id}");
        let found = self.signed_in(&self.device, |token| {
            let answer = self.request(
                &self.agent,
                Method::HEAD,
                &path,
                &Sent::Nothing,
                Some(token),
            )?;
            // It has no body that says more.
            if answer.status() == StatusCode::UNAUTHORIZED {
                return Err(TransportError::refused("unauthorized", "signed out"));
            }
            // Taken for missing by mistake, a file is only sent again.
            if answer.status() == StatusCode::NOT_FOUND {
                return Err(TransportError::NotFound);
            }
            Self::good(answer)
        });
        match found {
            Ok(_) => Ok(true),
            Err(TransportError::NotFound) => Ok(false),
            Err(e) => Err(e),
        }
    }

    fn put_blob(&self, space: &str, id: &str, bytes: &[u8]) -> TransportResult<()> {
        self.put_file(&format!("/v1/spaces/{space}/blobs/{id}"), bytes, &[])
    }

    fn get_blob(&self, space: &str, id: &str) -> TransportResult<Option<Vec<u8>>> {
        let found = self.file(&format!("/v1/spaces/{space}/blobs/{id}"))?;
        Ok(found.map(|(_, bytes)| bytes))
    }

    fn put_snapshot(
        &self,
        space: &str,
        _device: &str,
        epoch: u32,
        snapshot: &SealedSnapshot,
    ) -> TransportResult<()> {
        let headers = [
            ("Knode-Cursor", snapshot.cursor.clone()),
            ("Knode-Epoch", epoch.to_string()),
        ];
        self.put_file(
            &format!("/v1/spaces/{space}/snapshot"),
            &snapshot.bytes,
            &headers,
        )
    }

    fn snapshots(&self, space: &str) -> TransportResult<Vec<SealedSnapshot>> {
        let Some((answer, bytes)) = self.file(&format!("/v1/spaces/{space}/snapshot"))? else {
            return Ok(Vec::new());
        };
        let header = |name: &str| {
            let value = answer.headers().get(name)?.to_str().ok()?;
            Some(value.to_owned())
        };
        let account = header("knode-account").ok_or_else(|| odd("who made the snapshot"))?;
        let cursor = header("knode-cursor").ok_or_else(|| odd("the cursor of the snapshot"))?;
        Ok(vec![SealedSnapshot {
            account,
            cursor,
            bytes,
        }])
    }

    /// The line to the server stays open between calls, so nothing is missed. The first time, and
    /// after it was cut, everything may have changed.
    fn listen(&self, at_most: Duration) -> TransportResult<bool> {
        let end = Instant::now() + at_most;
        let mut held = lock(&self.events);
        let mut events = match held.take() {
            Some(events) => events,
            None => self.connect_events()?,
        };
        let mut news = false;
        loop {
            let left = match news {
                // What came together is one piece of news.
                true => Duration::ZERO,
                false => end.saturating_duration_since(Instant::now()),
            };
            match events.lines.recv_timeout(left) {
                Ok(said) => {
                    events.heard = Instant::now();
                    news |= said;
                }
                Err(RecvTimeoutError::Timeout) if news || events.heard.elapsed() < QUIET => {
                    *held = Some(events);
                    return Ok(news);
                }
                Err(_) if news => return Ok(true),
                Err(_) => return Err(unreachable("the server closed the line")),
            }
        }
    }
}

impl Teams for HttpTransport {
    fn address(&self) -> &str {
        &self.url
    }

    fn invite(
        &self,
        space: &str,
        id: &[u8; 32],
        role: Role,
        expires_in: i64,
        record: &[u8],
    ) -> TransportResult<()> {
        let body = json!({
            "invite_id": BASE64.encode(id),
            "role": role.as_str(),
            "expires_in": expires_in,
            "record": BASE64.encode(record),
        });
        self.ask(Method::POST, &format!("/v1/spaces/{space}/invites"), body)?;
        Ok(())
    }

    fn invites(&self, space: &str) -> TransportResult<Vec<Invite>> {
        let answer = self.get(&format!("/v1/spaces/{space}/invites"))?;
        let list = list(&answer, "the invitations")?.iter();
        list.map(|invite| {
            Ok(Invite {
                id: hash(&invite["invite_id"], "an invitation")?,
                role: role(&invite["role"])?,
                created_by: text(&invite["created_by"], "an account")?,
                expires_at: time(&invite["expires_at"], "a time")?,
            })
        })
        .collect()
    }

    fn cancel_invite(&self, space: &str, id: &[u8; 32]) -> TransportResult<()> {
        let path = format!("/v1/spaces/{space}/invites/{}", BASE64.encode(id));
        self.ask(Method::DELETE, &path, Value::Null)?;
        Ok(())
    }

    fn invitation(&self, code: &str) -> TransportResult<Invitation> {
        if !code_is_safe(code) {
            return Err(no_invitation());
        }
        let found = self
            .get(&format!("/v1/invites/{code}"))
            .map_err(|e| match e {
                TransportError::NotFound => no_invitation(),
                other => other,
            })?;
        let by = &found["invited_by"];
        Ok(Invitation {
            space: space_id(&found["space_id"])?,
            role: role(&found["role"])?,
            account: text(&by["account_id"], "an account")?,
            name: plain_text(&text(&by["name"], "a name")?),
            expires_at: time(&found["expires_at"], "a time")?,
        })
    }

    fn invitation_log(&self, code: &str) -> TransportResult<Vec<Vec<u8>>> {
        self.entries(&format!("/v1/invites/{code}/log"), 0)
    }

    fn accept(&self, code: &str, entry: &[u8]) -> TransportResult<()> {
        let body = json!({ "entry": BASE64.encode(entry) });
        let path = format!("/v1/invites/{code}/accept");
        let done = self.ask(Method::POST, &path, body);
        done.map(|_| ()).map_err(|e| match e {
            TransportError::NotFound => no_invitation(),
            other => other,
        })
    }

    fn members(&self, space: &str) -> TransportResult<Vec<RemoteMember>> {
        let answer = self.get(&format!("/v1/spaces/{space}/members"))?;
        let list = list(&answer, "the members")?.iter();
        list.map(|member| {
            let waiting = member["status"] == "waiting";
            let epochs = member["epochs"].as_array().into_iter().flatten();
            Ok(RemoteMember {
                account: text(&member["account_id"], "an account")?,
                name: plain_text(&text(&member["name"], "a name")?),
                role: waiting.then(|| role(&member["role"]).ok()).flatten(),
                epochs: epochs.map(epoch).collect::<TransportResult<_>>()?,
                record: bytes(&member["record"], "a record").ok(),
            })
        })
        .collect()
    }

    fn refusals(&self) -> TransportResult<Vec<String>> {
        let answer = self.get("/v1/refusals")?;
        let list = list(&answer, "the refusals")?.iter();
        list.map(|refusal| space_id(&refusal["space_id"])).collect()
    }

    fn delete_space(&self, space: &str) -> TransportResult<()> {
        self.ask(Method::DELETE, &format!("/v1/spaces/{space}"), Value::Null)?;
        Ok(())
    }

    fn delete_account(&self) -> TransportResult<()> {
        self.ask(Method::DELETE, "/v1/me", Value::Null)?;
        Ok(())
    }

    fn drop_key(&self, space: &str, epoch: u32) -> TransportResult<()> {
        let path = format!("/v1/spaces/{space}/keys/{epoch}");
        self.ask(Method::DELETE, &path, Value::Null)?;
        Ok(())
    }

    fn usage(&self, space: &str) -> TransportResult<Option<Usage>> {
        let answer = match self.get(&format!("/v1/spaces/{space}/usage")) {
            Err(TransportError::NotFound) => return Ok(None),
            answer => answer?,
        };
        let size = |key: &str| answer[key].as_u64().ok_or_else(|| odd("a size"));
        Ok(Some(Usage {
            space: size("storage_bytes")?,
            yours: size("your_bytes")?,
            counts_for_you: answer["yours_to_count"] == true,
            used: size("used_bytes")?,
            limit: answer["limit_bytes"].as_u64(),
        }))
    }

    fn share(&self, ct: &[u8], expires_at: Option<i64>) -> TransportResult<String> {
        let mut body = json!({ "ct": BASE64.encode(ct) });
        if let Some(at) = expires_at {
            body["expires_at"] = at.into();
        }
        let id = text(&self.ask(Method::POST, "/v1/links", body)?["id"], "a link")?;
        if !code_is_safe(&id) {
            return Err(odd("a link"));
        }
        Ok(id)
    }

    fn shared(&self) -> TransportResult<Vec<SharedLink>> {
        let answer = self.get("/v1/links")?;
        let list = list(&answer, "the links")?.iter();
        list.map(|link| {
            Ok(SharedLink {
                id: text(&link["id"], "a link")?,
                created_at: time(&link["created_at"], "a time")?,
                expires_at: link["expires_at"].as_i64(),
            })
        })
        .collect()
    }

    fn unshare(&self, id: &str) -> TransportResult<()> {
        if !code_is_safe(id) {
            return Err(TransportError::NotFound);
        }
        self.ask(Method::DELETE, &format!("/v1/links/{id}"), Value::Null)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_compressed_answer_is_read_up_to_the_same_size() {
        let packed = |bytes: &[u8]| {
            let mut to = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
            std::io::Write::write_all(&mut to, bytes).unwrap();
            to.finish().unwrap()
        };
        assert_eq!(unpacked(&packed(b"{}")).unwrap(), b"{}");
        assert!(unpacked(b"{}").is_err());
        assert!(unpacked(&packed(&vec![b' '; MAX_ANSWER as usize + 1])).is_err());
    }

    #[test]
    fn only_the_server_says_that_something_is_not_there() {
        let says = |said: Value| failure(StatusCode::NOT_FOUND, None, &said);
        let server = says(json!({ "error": { "code": "not_found", "message": "no" } }));
        assert!(matches!(server, TransportError::NotFound));
        for other in [Value::Null, json!({ "message": "no route" })] {
            assert!(matches!(says(other), TransportError::Unreachable(_)));
        }
    }

    #[test]
    fn a_paused_server_is_asked_nothing_and_a_body_stops() {
        let server = HttpTransport::new("http://127.0.0.1:9", Person::generate(), "d", "Phone");
        let server = server.unwrap();
        server.pause(true);
        let why = server.get("/v1/me").unwrap_err().to_string();
        assert!(why.contains(PAUSED), "{why}");
        let mut body = Pausing {
            inner: &b"plums"[..],
            paused: &server.paused,
            meter: None,
        };
        let mut read = [0; 2];
        assert!(body.read(&mut read).is_err());
        server.pause(false);
        assert_eq!(body.read(&mut read).unwrap(), 2);
        server.pause(true);
        assert!(body.read(&mut read).is_err());
    }

    #[test]
    fn hosts_are_signed_as_the_protocol_says() {
        let vectors: Value =
            serde_json::from_str(include_str!("../tests/knode-cloud-v1.json")).unwrap();
        for case in vectors["hosts"].as_array().unwrap() {
            let (_, host) = server_address(case["url"].as_str().unwrap()).unwrap();
            assert_eq!(host, case["host"].as_str().unwrap());
        }
    }

    #[test]
    fn an_address_is_a_server_over_tls() {
        let signed = |url| server_address(url).map(|a| a.1);
        assert_eq!(
            signed("https://Cloud.Example.com/").unwrap(),
            "cloud.example.com"
        );
        assert_eq!(signed("https://example.com:443").unwrap(), "example.com");
        assert_eq!(
            signed("https://example.com:8443").unwrap(),
            "example.com:8443"
        );
        assert_eq!(signed("http://127.0.0.1:4747").unwrap(), "127.0.0.1:4747");
        for bad in [
            "http://example.com",
            "example.com",
            "ftp://example.com",
            "https://ada@example.com",
            "https://example.com/path",
        ] {
            assert!(signed(bad).is_err(), "{bad}");
        }
    }
}
