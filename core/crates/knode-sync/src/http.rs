//! A Knode Cloud server as carrier. The server never gets anything it can read.

use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as BASE64;
use serde_json::{Value, json};
use ureq::http::{Method, Request, Response, StatusCode};
use ureq::{Agent, Body, SendBody};

use crate::keys::Person;
use crate::transport::{
    Member, Page, RemoteSpace, Role, SealedSnapshot, SealedUpdate, Transport, TransportError,
    TransportResult,
};

const TIMEOUT: Duration = Duration::from_secs(120);
const MAX_ANSWER: u64 = 64 * 1024 * 1024;
const MAX_FILE: u64 = 2 * 1024 * 1024 * 1024;

/// Sync through a Knode Cloud server.
pub struct HttpTransport {
    url: String,
    host: String,
    person: Person,
    device: String,
    device_name: String,
    agent: Agent,
    tokens: Mutex<HashMap<String, String>>,
}

enum Sent<'a> {
    Nothing,
    Json(Value),
    Bytes(&'a [u8], Vec<(&'static str, String)>),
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

fn text(value: &Value, what: &str) -> TransportResult<String> {
    value.as_str().map(str::to_owned).ok_or_else(|| odd(what))
}

fn number(value: &Value, what: &str) -> TransportResult<u64> {
    value.as_u64().ok_or_else(|| odd(what))
}

/// The address of a server as its scheme, host and port, and the host as it is signed.
fn address(url: &str) -> TransportResult<(String, String)> {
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

impl HttpTransport {
    /// Sync through the server at `url`, as this person on this device.
    pub fn new(
        url: &str,
        person: Person,
        device: &str,
        device_name: &str,
    ) -> TransportResult<HttpTransport> {
        let (url, host) = address(url)?;
        let agent = Agent::config_builder()
            .timeout_global(Some(TIMEOUT))
            .timeout_connect(Some(Duration::from_secs(15)))
            .http_status_as_error(false)
            // A redirect could take the token to another server.
            .max_redirects(0)
            .build();
        Ok(HttpTransport {
            url,
            host,
            person,
            device: device.to_owned(),
            device_name: device_name.to_owned(),
            agent: agent.into(),
            tokens: Mutex::default(),
        })
    }

    /// Opens the account of the person on the server. One that is there already stays as it is.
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
        self.send(Method::POST, "/v1/accounts", &Sent::Json(body), None)?;
        Ok(())
    }

    /// What the server says about itself: its name, its version and who may open an account.
    pub fn server(&self) -> TransportResult<Value> {
        self.json(Method::GET, "/v1/server", &Sent::Nothing, None)
    }

    fn request(
        &self,
        agent: &Agent,
        method: Method,
        path: &str,
        body: &Sent<'_>,
        token: Option<&str>,
    ) -> TransportResult<Response<Body>> {
        let mut request = Request::builder()
            .method(method)
            .uri(format!("{}{path}", self.url));
        if let Some(token) = token {
            request = request.header("Authorization", format!("Bearer {token}"));
        }
        let answer = match body {
            Sent::Nothing => agent.run(request.body(()).map_err(unreachable)?),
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
                        .body(SendBody::from_reader(&mut &bytes[..]))
                        .map_err(unreachable)?,
                )
            }
        };
        answer.map_err(unreachable)
    }

    /// Sends a request and turns an answer that is not a success into an error.
    fn send(
        &self,
        method: Method,
        path: &str,
        body: &Sent<'_>,
        token: Option<&str>,
    ) -> TransportResult<Response<Body>> {
        let mut answer = self.request(&self.agent, method, path, body, token)?;
        let status = answer.status();
        if status.is_success() {
            return Ok(answer);
        }
        let said: Value = answer
            .body_mut()
            .with_config()
            .limit(64 * 1024)
            .read_to_vec()
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        let code = said["error"]["code"].as_str().unwrap_or_default();
        let message = said["error"]["message"]
            .as_str()
            .map_or_else(|| format!("the server answered {status}"), str::to_owned);
        Err(match (status, code) {
            (_, "seq_conflict") => TransportError::Conflict,
            (_, "seq_gap") => TransportError::refused(code, message),
            (StatusCode::NOT_FOUND, _) => TransportError::NotFound,
            (StatusCode::TOO_MANY_REQUESTS | StatusCode::REQUEST_TIMEOUT, _) => {
                TransportError::Unreachable(message)
            }
            _ if status.is_server_error() => TransportError::Unreachable(message),
            _ => TransportError::refused(code, message),
        })
    }

    fn json(
        &self,
        method: Method,
        path: &str,
        body: &Sent<'_>,
        token: Option<&str>,
    ) -> TransportResult<Value> {
        let mut answer = self.send(method, path, body, token)?;
        let read = answer.body_mut().with_config().limit(MAX_ANSWER);
        serde_json::from_slice(&read.read_to_vec().map_err(unreachable)?)
            .map_err(|_| odd("valid JSON"))
    }

    /// A token for a device, signing in when there is none.
    fn token(&self, device: &str, again: bool) -> TransportResult<String> {
        let mut tokens = self
            .tokens
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if again {
            tokens.remove(device);
        }
        if let Some(token) = tokens.get(device) {
            return Ok(token.clone());
        }
        let account = self.person.account_id();
        let challenge = self.json(
            Method::POST,
            "/v1/sessions/challenge",
            &Sent::Json(json!({ "account_id": account })),
            None,
        )?;
        let nonce = bytes(&challenge["nonce"], "a nonce")?;
        let signature = self.person.sign_session(&nonce, device, &self.host);
        let answer = self
            .json(
                Method::POST,
                "/v1/sessions",
                &Sent::Json(json!({
                    "account_id": account,
                    "device_id": device,
                    "device_name": self.device_name,
                    "nonce": BASE64.encode(&nonce),
                    "signature": BASE64.encode(signature),
                })),
                None,
            )
            .map_err(|e| match e {
                TransportError::Refused { code, .. } if code == "sign_in_failed" => {
                    TransportError::UnknownAccount
                }
                other => other,
            })?;
        let token = text(&answer["token"], "a token")?;
        tokens.insert(device.to_owned(), token.clone());
        Ok(token)
    }

    /// Runs something signed in as a device, signing in again once if the token is over.
    fn signed_in<T>(
        &self,
        device: &str,
        work: impl Fn(&str) -> TransportResult<T>,
    ) -> TransportResult<T> {
        match work(&self.token(device, false)?) {
            Err(TransportError::Refused { code, .. }) if code == "unauthorized" => {
                work(&self.token(device, true)?)
            }
            done => done,
        }
    }

    fn get(&self, path: &str) -> TransportResult<Value> {
        self.signed_in(&self.device, |token| {
            self.json(Method::GET, path, &Sent::Nothing, Some(token))
        })
    }

    fn file(&self, path: &str) -> TransportResult<Option<Response<Body>>> {
        let answer = self.signed_in(&self.device, |token| {
            self.send(Method::GET, path, &Sent::Nothing, Some(token))
        });
        match answer {
            Ok(answer) if answer.status() == StatusCode::NO_CONTENT => Ok(None),
            Ok(answer) => Ok(Some(answer)),
            Err(TransportError::NotFound) => Ok(None),
            Err(e) => Err(e),
        }
    }
}

fn read_file(answer: &mut Response<Body>) -> TransportResult<Vec<u8>> {
    let read = answer.body_mut().with_config().limit(MAX_FILE);
    read.read_to_vec().map_err(unreachable)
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

impl Transport for HttpTransport {
    fn describe(&self) -> String {
        self.url.clone()
    }

    fn spaces(&self) -> TransportResult<Vec<RemoteSpace>> {
        let answer = self.get("/v1/spaces")?;
        let list = answer.as_array().ok_or_else(|| odd("the spaces"))?;
        let mut out = Vec::new();
        for space in list {
            let mut keys = Vec::new();
            for key in space["wrapped_keys"].as_array().into_iter().flatten() {
                let epoch = number(&key["epoch"], "an epoch")? as u32;
                keys.push((epoch, bytes(&key["key"], "a key")?));
            }
            let role = text(&space["role"], "a role")?;
            // A role made after this version can at least read.
            let role = Role::parse(&role).unwrap_or(Role::Reader);
            // Someone who waits for the key of the space has nothing to open yet.
            if !keys.is_empty() {
                out.push(RemoteSpace {
                    id: text(&space["space_id"], "an id")?,
                    name_ct: bytes(&space["name_ct"], "a name")?,
                    role,
                    keys,
                });
            }
        }
        Ok(out)
    }

    fn create_space(&self, id: &str, name_ct: &[u8], wrapped_key: &[u8]) -> TransportResult<()> {
        let body = json!({
            "space_id": id,
            "name_ct": BASE64.encode(name_ct),
            "wrapped_key": BASE64.encode(wrapped_key),
        });
        self.signed_in(&self.device, |token| {
            let body = Sent::Json(body.clone());
            self.send(Method::POST, "/v1/spaces", &body, Some(token))
        })?;
        Ok(())
    }

    fn members(&self, space: &str) -> TransportResult<Vec<Member>> {
        let answer = self.get(&format!("/v1/spaces/{space}/members"))?;
        let list = answer.as_array().ok_or_else(|| odd("the members"))?;
        let mut out = Vec::new();
        for member in list {
            let role = Role::parse(member["role"].as_str().unwrap_or_default());
            let key = bytes(&member["sign_key"], "a key")?;
            out.push(Member {
                account: text(&member["account_id"], "an account")?,
                sign_key: key.try_into().map_err(|_| odd("a signing key"))?,
                role: role.unwrap_or(Role::Reader),
            });
        }
        Ok(out)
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
        let body = Sent::Json(json!({ "updates": list }));
        let path = format!("/v1/spaces/{space}/updates");
        // The server takes updates of devices that signed in: a space put back from an old copy
        // goes on under a new one.
        self.signed_in(&first.device, |token| {
            self.send(Method::POST, &path, &body, Some(token))
        })?;
        Ok(())
    }

    fn pull(&self, space: &str, cursor: &str, limit: usize) -> TransportResult<Page> {
        let answer = self.get(&format!(
            "/v1/spaces/{space}/updates?after={}&limit={limit}",
            query(cursor)
        ))?;
        let list = answer["updates"].as_array().ok_or_else(|| odd("updates"))?;
        let mut updates = Vec::new();
        for update in list {
            updates.push(SealedUpdate {
                account: text(&update["account_id"], "an account")?,
                device: text(&update["device_id"], "a device")?,
                seq: number(&update["seq"], "a number")?,
                epoch: number(&update["epoch"], "an epoch")? as u32,
                ct: bytes(&update["ct"], "bytes")?,
                signature: bytes(&update["signature"], "a signature")?,
            });
        }
        Ok(Page {
            updates,
            cursor: text(&answer["cursor"], "a cursor")?,
            more: answer["more"].as_bool().unwrap_or(false),
            gap: false,
        })
    }

    fn has_blob(&self, space: &str, id: &str) -> TransportResult<bool> {
        let path = format!("/v1/spaces/{space}/blobs/{id}");
        let found = self.signed_in(&self.device, |token| {
            self.send(Method::HEAD, &path, &Sent::Nothing, Some(token))
        });
        match found {
            Ok(_) => Ok(true),
            Err(TransportError::NotFound) => Ok(false),
            Err(e) => Err(e),
        }
    }

    fn put_blob(&self, space: &str, id: &str, bytes: &[u8]) -> TransportResult<()> {
        let path = format!("/v1/spaces/{space}/blobs/{id}");
        self.signed_in(&self.device, |token| {
            let body = Sent::Bytes(bytes, Vec::new());
            self.send(Method::PUT, &path, &body, Some(token))
        })?;
        Ok(())
    }

    fn get_blob(&self, space: &str, id: &str) -> TransportResult<Option<Vec<u8>>> {
        match self.file(&format!("/v1/spaces/{space}/blobs/{id}"))? {
            Some(mut answer) => Ok(Some(read_file(&mut answer)?)),
            None => Ok(None),
        }
    }

    fn put_snapshot(
        &self,
        space: &str,
        _device: &str,
        epoch: u32,
        snapshot: &SealedSnapshot,
    ) -> TransportResult<()> {
        let path = format!("/v1/spaces/{space}/snapshot");
        self.signed_in(&self.device, |token| {
            let headers = vec![
                ("Knode-Cursor", snapshot.cursor.clone()),
                ("Knode-Epoch", epoch.to_string()),
            ];
            let body = Sent::Bytes(&snapshot.bytes, headers);
            self.send(Method::PUT, &path, &body, Some(token))
        })?;
        Ok(())
    }

    fn snapshots(&self, space: &str) -> TransportResult<Vec<SealedSnapshot>> {
        let Some(mut answer) = self.file(&format!("/v1/spaces/{space}/snapshot"))? else {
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
            bytes: read_file(&mut answer)?,
        }])
    }

    fn listen(&self, at_most: Duration) -> TransportResult<bool> {
        let agent: Agent = Agent::config_builder()
            .timeout_connect(Some(Duration::from_secs(15)))
            .timeout_recv_response(Some(Duration::from_secs(30)))
            .timeout_recv_body(Some(at_most.max(Duration::from_millis(100))))
            .http_status_as_error(false)
            .max_redirects(0)
            .build()
            .into();
        let start = Instant::now();
        let mut answer = self.signed_in(&self.device, |token| {
            let events = "/v1/events";
            let answer = self.request(&agent, Method::GET, events, &Sent::Nothing, Some(token))?;
            match answer.status() {
                StatusCode::OK => Ok(answer),
                StatusCode::UNAUTHORIZED => {
                    Err(TransportError::refused("unauthorized", "signed out"))
                }
                other => Err(TransportError::Unreachable(format!(
                    "the server answered {other}"
                ))),
            }
        })?;
        for line in BufReader::new(answer.body_mut().as_reader()).lines() {
            match line {
                Ok(line)
                    if line.starts_with("event: update") || line.starts_with("event: space") =>
                {
                    return Ok(true);
                }
                Ok(line) if line.starts_with("event:update") || line.starts_with("event:space") => {
                    return Ok(true);
                }
                Ok(_) => {}
                Err(_) => break,
            }
        }
        if start.elapsed() < at_most {
            // The server closed the line: wait before opening another.
            std::thread::sleep(Duration::from_secs(1).min(at_most));
        }
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosts_are_signed_as_the_protocol_says() {
        let vectors: Value =
            serde_json::from_str(include_str!("../tests/knode-cloud-v1.json")).unwrap();
        for case in vectors["hosts"].as_array().unwrap() {
            let (_, host) = address(case["url"].as_str().unwrap()).unwrap();
            assert_eq!(host, case["host"].as_str().unwrap());
        }
    }

    #[test]
    fn an_address_is_a_server_over_tls() {
        let signed = |url| address(url).map(|a| a.1);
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
