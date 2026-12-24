//! A real service with remote access, a fake `tailscale`, and a client that speaks plain HTTP
//! so it can say anything.

#![allow(dead_code)]

use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, AtomicU16, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use knode_format::{NewNode, Provenance};
use knode_remote::clients::Fetcher;
use knode_remote::{Options, Remote};
use knode_service::keys::FileKeyStore;
use knode_service::{Client, Config, Error, ServiceHandle, start_with};
use serde_json::{Value, json};
use tempfile::TempDir;

pub const HOST: &str = "mac.example.ts.net";
pub const ISSUER: &str = "https://mac.example.ts.net";
pub const RESOURCE: &str = "https://mac.example.ts.net/mcp";
pub const APP: &str = "https://claude.example/oauth/client";
pub const BACK: &str = "https://claude.example/api/mcp/auth_callback";
pub const VERIFIER: &str = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
pub const CHALLENGE: &str = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM";

pub fn me() -> Provenance {
    Provenance::person("Ada")
}

/// Documents by address, and how many were read.
#[derive(Default)]
pub struct Documents {
    pub list: Mutex<HashMap<String, String>>,
    pub reads: AtomicUsize,
}

impl Fetcher for Documents {
    fn fetch(&self, url: &str) -> io::Result<(Vec<u8>, Option<u64>)> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        let found = self.list.lock().unwrap().get(url).cloned();
        found
            .map(|text| (text.into_bytes(), None))
            .ok_or_else(|| io::Error::other("not found"))
    }
}

pub struct Fixture {
    pub dir: TempDir,
    service: Option<ServiceHandle>,
    pub person: Client,
    pub documents: Arc<Documents>,
    pub now: Arc<AtomicI64>,
    pub port: u16,
    _claim: TcpListener,
}

/// A port nobody listens on, and what keeps it from every other test, in this process or another,
/// for as long as it is held.
fn free_port() -> (u16, TcpListener) {
    // Below the ports a system hands out by itself: one of those may go to any program. The odd
    // one next to it is the claim.
    static NEXT: AtomicU16 = AtomicU16::new(0);
    let first = (std::process::id() % 5_000) as u16;
    loop {
        let port = 21_000 + first.wrapping_add(NEXT.fetch_add(1, Ordering::SeqCst)) % 5_000 * 2;
        if let Ok(claim) = TcpListener::bind(("127.0.0.1", port + 1))
            && TcpListener::bind(("127.0.0.1", port)).is_ok()
        {
            return (port, claim);
        }
    }
}

/// A stand-in for `tailscale` that keeps what it was told in files next to it.
pub fn fake_tailscale(dir: &Path) -> PathBuf {
    let program = dir.join("tailscale");
    std::fs::write(
        &program,
        r#"#!/bin/sh
here=$(dirname "$0")
echo "$*" >> "$here/calls.log"
if [ -f "$here/down" ]; then echo "Tailscale is not running" >&2; exit 1; fi
case "$*" in
  "status --json --peers=false")
    version=$(cat "$here/version" 2>/dev/null || echo 1.104.4)
    state=$(cat "$here/state" 2>/dev/null || echo Running)
    echo "{\"BackendState\":\"$state\",\"Version\":\"$version\",\"Self\":{\"DNSName\":\"mac.example.ts.net.\"}}" ;;
  "funnel status --json")
    cat "$here/serve.json" 2>/dev/null || echo "{}" ;;
  "funnel --bg --https="*)
    if [ -f "$here/not-allowed" ]; then
      echo "Funnel is not enabled on your tailnet. To enable, visit: https://login.tailscale.com/f/funnel?node=x" >&2
      exit 1
    fi
    # What was written down before anything was public.
    cp "$here/home/remote.json" "$here/recorded.json"
    port=${3#--https=}
    echo "{\"TCP\":{\"$port\":{\"HTTPS\":true}},\"Web\":{\"mac.example.ts.net:$port\":{\"Handlers\":{\"/\":{\"Proxy\":\"$4\"}}}},\"AllowFunnel\":{\"mac.example.ts.net:$port\":true}}" > "$here/serve.new"
    # In one step: a test may be waiting for it.
    mv "$here/serve.new" "$here/serve.json" ;;
  "funnel --https="*" off")
    rm -f "$here/serve.json" ;;
  *) echo "unexpected: $*" >&2; exit 2 ;;
esac
"#,
    )
    .unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    program
}

impl Fixture {
    /// A service with two spaces, and remote access not set up.
    pub fn off() -> Self {
        let dir = tempfile::tempdir().unwrap();
        fake_tailscale(dir.path());
        let documents = Arc::new(Documents::default());
        documents.list.lock().unwrap().insert(
            APP.into(),
            json!({ "client_id": APP, "client_name": "Claude", "redirect_uris": [BACK,
                "http://localhost/callback"], "token_endpoint_auth_method": "none" })
            .to_string(),
        );
        let now = Arc::new(AtomicI64::new(1_800_000_000_000));
        let service = Self::serve(dir.path(), &documents, &now);
        let person = Client::connect(service.socket_path()).unwrap();
        let (port, claim) = free_port();
        let fixture = Fixture {
            dir,
            service: Some(service),
            person,
            documents,
            now,
            port,
            _claim: claim,
        };
        for name in ["Work", "Personal"] {
            let space = fixture.space(name);
            fixture.person.create_space(&space, name).unwrap();
            let note = NewNode::note(format!("{name} plan"), format!("The {name} secret."));
            fixture.person.create_node(&space, note, &me()).unwrap();
        }
        fixture
    }

    fn serve(dir: &Path, documents: &Arc<Documents>, now: &Arc<AtomicI64>) -> ServiceHandle {
        let home = dir.join("home");
        let clock = now.clone();
        let remote = Remote::new(Options {
            tailscale: Some(dir.join("tailscale")),
            fetcher: documents.clone(),
            keys: Some(Arc::new(FileKeyStore::new(home.join("agent-keys")))),
            clock: Arc::new(move || clock.load(Ordering::SeqCst)),
        });
        start_with(Config::new(home), Some(Arc::new(remote))).unwrap()
    }

    /// The same, on at [`ISSUER`] through a proxy of the person.
    pub fn on() -> Self {
        let fixture = Fixture::off();
        fixture.turn_on(ISSUER);
        fixture
    }

    pub fn turn_on(&self, url: &str) {
        self.call(
            "remote.turn_on",
            json!({ "public_url": url, "port": self.port }),
        )
        .unwrap();
    }

    pub fn restart(&mut self) {
        if let Some(service) = self.service.take() {
            service.stop().unwrap();
        }
        let service = Self::serve(self.dir.path(), &self.documents, &self.now);
        self.person = Client::connect(service.socket_path()).unwrap();
        self.service = Some(service);
    }

    /// Stops the service and leaves it so.
    pub fn stop(&mut self) {
        self.service.take().unwrap().stop().unwrap();
    }

    pub fn space(&self, name: &str) -> PathBuf {
        std::fs::canonicalize(self.dir.path())
            .unwrap()
            .join(format!("{name}.knode"))
    }

    pub fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        self.person.call(method, params).map_err(|e| match e {
            Error::Rpc(e) => e.message,
            e => panic!("{e}"),
        })
    }

    pub fn pass(&self, ms: i64) {
        self.now.fetch_add(ms, Ordering::SeqCst);
    }

    pub fn calls(&self) -> Vec<String> {
        std::fs::read_to_string(self.dir.path().join("calls.log"))
            .unwrap_or_default()
            .lines()
            .filter(|l| !l.contains("status"))
            .map(str::to_string)
            .collect()
    }

    /// Sends a request as written, adding the length of the body.
    pub fn send(&self, method: &str, path: &str, headers: &[(&str, &str)], body: &str) -> Answer {
        send(self.port, method, path, headers, body)
    }

    pub fn get(&self, path: &str, headers: &[(&str, &str)]) -> Answer {
        let mut all = vec![("Host", HOST)];
        all.extend(headers);
        self.send("GET", path, &all, "")
    }

    pub fn post_form(&self, path: &str, fields: &[(&str, &str)]) -> Answer {
        let headers = [
            ("Host", HOST),
            ("Content-Type", "application/x-www-form-urlencoded"),
        ];
        self.send("POST", path, &headers, &query(fields))
    }

    pub fn authorize_path(&self, change: &[(&str, &str)]) -> String {
        let mut fields = vec![
            ("response_type", "code"),
            ("client_id", APP),
            ("redirect_uri", BACK),
            ("code_challenge", CHALLENGE),
            ("code_challenge_method", "S256"),
            ("state", "a b&c"),
            ("resource", RESOURCE),
            ("scope", "knode"),
        ];
        for (name, value) in change {
            fields.retain(|(n, _)| n != name);
            if !value.is_empty() {
                fields.push((name, value));
            }
        }
        format!("/authorize?{}", query(&fields))
    }

    /// A browser opens `/authorize` and shows the code.
    pub fn ask(&self, change: &[(&str, &str)]) -> Browser {
        let started = self.get(&self.authorize_path(change), &[]);
        assert_eq!(started.status, 302, "{}", started.body);
        let wait = started.header("location").unwrap().to_string();
        let cookie = started.header("set-cookie").unwrap();
        let cookie = cookie.split(';').next().unwrap().to_string();
        let page = self.get(&wait, &[("Cookie", &cookie)]);
        assert_eq!(page.status, 200, "{}", page.body);
        let code = page.body.split("class=\"code\">").nth(1).unwrap()[..7].to_string();
        Browser { wait, cookie, code }
    }

    pub fn approve(&self, code: &str, spaces: &[(&str, &str)]) -> Result<Value, String> {
        let spaces: Vec<Value> = spaces
            .iter()
            .map(|(name, level)| json!({ "space": self.space(name), "level": level }))
            .collect();
        self.call(
            "remote.approve",
            json!({ "code": code, "spaces": spaces, "by": me() }),
        )
    }

    /// Where the browser is sent after the answer, as fields.
    pub fn come_back(&self, browser: &Browser) -> HashMap<String, String> {
        let back = self.get(&browser.wait, &[("Cookie", &browser.cookie)]);
        assert_eq!(back.status, 302, "{}", back.body);
        read_query(back.header("location").unwrap())
    }

    /// The whole sign-in, up to the authorization code.
    pub fn code(&self, spaces: &[(&str, &str)]) -> String {
        let browser = self.ask(&[]);
        self.approve(&browser.code, spaces).unwrap();
        self.come_back(&browser)["code"].clone()
    }

    pub fn exchange(&self, code: &str, change: &[(&str, &str)]) -> Answer {
        let mut fields = vec![
            ("grant_type", "authorization_code"),
            ("code", code),
            ("client_id", APP),
            ("redirect_uri", BACK),
            ("code_verifier", VERIFIER),
            ("resource", RESOURCE),
        ];
        for (name, value) in change {
            fields.retain(|(n, _)| n != name);
            if !value.is_empty() {
                fields.push((name, value));
            }
        }
        self.post_form("/token", &fields)
    }

    pub fn refresh(&self, token: &str) -> Answer {
        self.post_form(
            "/token",
            &[
                ("grant_type", "refresh_token"),
                ("refresh_token", token),
                ("client_id", APP),
                ("resource", RESOURCE),
            ],
        )
    }

    /// The whole sign-in: the access token and the refresh token.
    pub fn sign_in(&self, spaces: &[(&str, &str)]) -> (String, String) {
        tokens(&self.exchange(&self.code(spaces), &[]))
    }

    /// One MCP request of the current protocol with a token.
    pub fn mcp(&self, token: &str, method: &str, params: Value) -> Answer {
        let mut params = params;
        params["_meta"] = json!({
            "io.modelcontextprotocol/protocolVersion": "2026-07-28",
            "io.modelcontextprotocol/clientInfo": { "name": "test", "version": "1" },
            "io.modelcontextprotocol/clientCapabilities": {},
        });
        let name = params["name"].as_str().unwrap_or("").to_string();
        let bearer = format!("Bearer {token}");
        let mut headers = vec![
            ("Host", HOST),
            ("Authorization", bearer.as_str()),
            ("Content-Type", "application/json"),
            ("Accept", "application/json, text/event-stream"),
            ("MCP-Protocol-Version", "2026-07-28"),
            ("Mcp-Method", method),
        ];
        if !name.is_empty() {
            headers.push(("Mcp-Name", &name));
        }
        let body = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
        self.send("POST", "/mcp", &headers, &body.to_string())
    }

    pub fn tool(&self, token: &str, name: &str, arguments: Value) -> Value {
        let answer = self.mcp(
            token,
            "tools/call",
            json!({ "name": name, "arguments": arguments }),
        );
        assert_eq!(answer.status, 200, "{}", answer.body);
        answer.json()["result"].clone()
    }
}

pub fn tokens(answer: &Answer) -> (String, String) {
    assert_eq!(answer.status, 200, "{}", answer.body);
    let json = answer.json();
    (
        json["access_token"].as_str().unwrap().to_string(),
        json["refresh_token"].as_str().unwrap().to_string(),
    )
}

#[derive(Debug, Clone)]
pub struct Browser {
    pub wait: String,
    pub cookie: String,
    pub code: String,
}

#[derive(Debug)]
pub struct Answer {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

impl Answer {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    pub fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or_else(|e| panic!("{e}: {}", self.body))
    }
}

pub fn query(fields: &[(&str, &str)]) -> String {
    let encode = |text: &str| {
        percent_encoding::utf8_percent_encode(text, percent_encoding::NON_ALPHANUMERIC).to_string()
    };
    fields
        .iter()
        .map(|(n, v)| format!("{}={}", encode(n), encode(v)))
        .collect::<Vec<_>>()
        .join("&")
}

pub fn read_query(address: &str) -> HashMap<String, String> {
    let (_, query) = address.split_once('?').unwrap();
    query
        .split('&')
        .map(|pair| {
            let (n, v) = pair.split_once('=').unwrap();
            let v = percent_encoding::percent_decode_str(v)
                .decode_utf8()
                .unwrap();
            (n.to_string(), v.into_owned())
        })
        .collect()
}

pub fn send(port: u16, method: &str, path: &str, headers: &[(&str, &str)], body: &str) -> Answer {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(30)))
        .unwrap();
    let mut text = format!("{method} {path} HTTP/1.1\r\nConnection: close\r\n");
    for (name, value) in headers {
        text.push_str(&format!("{name}: {value}\r\n"));
    }
    if !body.is_empty() || method == "POST" {
        text.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    text.push_str("\r\n");
    // The server may answer and close before it reads a body it refuses.
    let _ = stream.write_all(text.as_bytes());
    let _ = stream.write_all(body.as_bytes());
    let mut raw = Vec::new();
    let _ = stream.read_to_end(&mut raw);
    let raw = String::from_utf8_lossy(&raw).into_owned();
    let (head, rest) = raw.split_once("\r\n\r\n").expect("an answer");
    let mut lines = head.lines();
    let status = lines.next().unwrap().split(' ').nth(1).unwrap();
    let headers: Vec<(String, String)> = lines
        .filter_map(|l| l.split_once(": "))
        .map(|(n, v)| (n.to_string(), v.to_string()))
        .collect();
    let chunked = headers
        .iter()
        .any(|(n, v)| n.eq_ignore_ascii_case("transfer-encoding") && v == "chunked");
    let body = if chunked { unchunk(rest) } else { rest.into() };
    Answer {
        status: status.parse().unwrap(),
        headers,
        body,
    }
}

fn unchunk(mut text: &str) -> String {
    let mut out = String::new();
    while let Some((size, rest)) = text.split_once("\r\n") {
        let size = usize::from_str_radix(size.trim(), 16).unwrap();
        if size == 0 {
            break;
        }
        out.push_str(&rest[..size]);
        text = &rest[size + 2..];
    }
    out
}

/// A random-looking token of the right shape that nobody gave.
pub fn invented(prefix: &str) -> String {
    format!("{prefix}{}", URL_SAFE_NO_PAD.encode([7; 32]))
}
