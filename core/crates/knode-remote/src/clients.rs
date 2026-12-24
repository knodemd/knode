//! The programs that ask to connect: read from the document at their `client_id` (a Client ID
//! Metadata Document), or registered by themselves (RFC 7591).
//!
//! Reading a document means that a stranger makes this machine open an address, so
//! [`WebFetcher`] only opens `https` on public addresses: the ones it checked are the ones it
//! connects to, it follows no redirect, and it reads little and not for long.

use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, ToSocketAddrs};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use ureq::unversioned::resolver::{ResolvedSocketAddrs, Resolver};
use ureq::unversioned::transport::{DefaultConnector, NextTimeout};

use crate::url::{WebUrl, check_redirect};

/// The most addresses a program may register.
const MAX_REDIRECTS: usize = 10;
/// The longest name shown.
const MAX_NAME: usize = 60;
/// The largest document read.
const MAX_DOCUMENT: u64 = 32 * 1024;
/// How long the whole read may take. Claude waits ten seconds for an answer.
const FETCH_TIMEOUT: Duration = Duration::from_secs(5);

/// A program that asks to connect.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct App {
    /// Its `client_id`.
    pub id: String,
    /// The name it gives itself.
    pub name: String,
    /// The site its document was read from, which it therefore controls. `None` for one that
    /// registered itself: nothing backs its name.
    pub site: Option<String>,
    /// Where it may be sent back to.
    pub redirects: Vec<String>,
}

/// Opens the document of a program.
pub trait Fetcher: Send + Sync {
    /// The bytes at `url`, and for how many seconds they may be kept, if it says so.
    fn fetch(&self, url: &str) -> io::Result<(Vec<u8>, Option<u64>)>;
}

/// Whether `client_id` is the address of a document, which must be `https`, by name, on the
/// usual port, with a path and no dot segments.
pub fn is_document(client_id: &str) -> bool {
    WebUrl::parse(client_id).is_ok_and(|url| {
        url.https
            && url.port.is_none()
            && url.path.len() > 1
            && url.path.starts_with('/')
            && !url.path.split(['/', '?']).any(|s| s == "." || s == "..")
            && !url.is_ip()
            && !url.is_loopback()
            && url.host.contains('.')
    })
}

/// Reads the document of the program `client_id`.
pub fn from_document(client_id: &str, bytes: &[u8]) -> Result<App, String> {
    let doc: Value =
        serde_json::from_slice(bytes).map_err(|_| "its document is not JSON".to_string())?;
    if doc.get("client_id").and_then(Value::as_str) != Some(client_id) {
        return Err("its document is for another program".into());
    }
    let name = doc.get("client_name").and_then(Value::as_str).unwrap_or("");
    if plain_name(name).is_empty() {
        return Err("its document has no client_name".into());
    }
    check_authentication(&doc)?;
    let site = WebUrl::parse(client_id)?.host.to_string();
    let mut app = from_metadata(client_id, &doc)?;
    app.site = Some(site);
    Ok(app)
}

/// Refuses a document with a shared secret, which anyone could read there, and a program that
/// does not take `none`, the only way Knode offers: PKCE ties the code to the program that
/// started, and there is no key to check. One that prefers another way and also takes `none`,
/// as ChatGPT does, says so in `token_endpoint_auth_methods_supported`.
fn check_authentication(doc: &Value) -> Result<(), String> {
    let has = |field: &str| doc.get(field).is_some_and(|v| !v.is_null());
    let methods: Vec<String> = if has("token_endpoint_auth_methods_supported") {
        serde_json::from_value(doc["token_endpoint_auth_methods_supported"].clone())
            .map_err(|_| "token_endpoint_auth_methods_supported must be a list of names")?
    } else if has("token_endpoint_auth_method") {
        let one = doc["token_endpoint_auth_method"].as_str();
        vec![
            one.ok_or("token_endpoint_auth_method must be a name")?
                .into(),
        ]
    } else {
        vec!["none".into()]
    };
    let shared = methods.iter().any(|m| m.starts_with("client_secret_"));
    if shared || has("client_secret") || has("client_secret_expires_at") {
        return Err("its document uses a shared secret, which a public document cannot".into());
    }
    if !methods.iter().any(|m| m == "none") {
        return Err(format!(
            "it only signs in with {}, and Knode takes programs that sign in with PKCE alone \
             (none)",
            shown_name(&methods.join(", "))
        ));
    }
    Ok(())
}

/// Reads the metadata a program registers with, or its document.
pub fn from_metadata(id: &str, doc: &Value) -> Result<App, String> {
    let redirects: Vec<String> = match doc.get("redirect_uris") {
        Some(uris) => serde_json::from_value(uris.clone())
            .map_err(|_| "redirect_uris must be a list of addresses")?,
        None => Vec::new(),
    };
    if redirects.is_empty() || redirects.len() > MAX_REDIRECTS {
        return Err(format!(
            "redirect_uris must have between 1 and {MAX_REDIRECTS} addresses"
        ));
    }
    for uri in &redirects {
        check_redirect(uri)?;
    }
    for (field, wanted) in [
        ("grant_types", "authorization_code"),
        ("response_types", "code"),
    ] {
        if let Some(list) = doc.get(field).and_then(Value::as_array)
            && !list.iter().any(|v| v.as_str() == Some(wanted))
        {
            return Err(format!("{field} must include {wanted}"));
        }
    }
    Ok(App {
        id: id.to_string(),
        name: shown_name(doc.get("client_name").and_then(Value::as_str).unwrap_or("")),
        site: None,
        redirects,
    })
}

/// A name as it is shown, or words for a program that has none.
fn shown_name(name: &str) -> String {
    let name = plain_name(name);
    if name.is_empty() {
        "An app without a name".into()
    } else {
        name
    }
}

/// A name on one line of plain, visible characters, not too long. Marks that
/// reorder or hide text are left out.
fn plain_name(name: &str) -> String {
    let plain: String = name
        .chars()
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        .filter(|c| {
            !c.is_control()
                && !matches!(*c,
                    '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}' | '\u{1160}' | '\u{17b4}'
                    | '\u{17b5}' | '\u{180b}'..='\u{180f}' | '\u{200b}'..='\u{200f}'
                    | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{3164}'
                    | '\u{fe00}'..='\u{fe0f}' | '\u{feff}' | '\u{ffa0}' | '\u{fff0}'..='\u{fffb}'
                    | '\u{e0000}'..='\u{e0fff}')
        })
        .collect();
    let plain = plain.split_whitespace().collect::<Vec<_>>().join(" ");
    plain.chars().take(MAX_NAME).collect()
}

/// Whether an address is on the public internet, and so not this machine, its network, its
/// tailnet or a cloud's own services.
pub fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => public_v4(ip),
        IpAddr::V6(ip) => public_v6(ip),
    }
}

fn public_v4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    !(a == 0
        || a == 10
        || a == 127
        || a >= 224
        || (a == 100 && (64..128).contains(&b))
        || (a == 169 && b == 254)
        || (a == 172 && (16..32).contains(&b))
        || (a == 192 && b == 168)
        || (a == 192 && b == 0 && (c == 0 || c == 2))
        || (a == 192 && b == 88 && c == 99)
        || (a == 198 && (b == 18 || b == 19))
        || (a == 198 && b == 51 && c == 100)
        || (a == 203 && b == 0 && c == 113))
}

fn public_v6(ip: Ipv6Addr) -> bool {
    let s = ip.segments();
    // Only the addresses given out to networks (2000::/3), without the ones inside it that
    // carry an IPv4 address or are not real networks: 2001::/23, 2001:db8::/32, 2002::/16
    // and 3fff::/20.
    (0x2000..0x4000).contains(&s[0])
        && !(s[0] == 0x2001 && (s[1] < 0x200 || s[1] == 0xdb8))
        && s[0] != 0x2002
        && !(s[0] == 0x3fff && s[1] < 0x1000)
}

/// Finds the addresses of a host and refuses it when any of them is not public.
#[derive(Debug)]
struct PublicOnly;

impl Resolver for PublicOnly {
    fn resolve(
        &self,
        uri: &ureq::http::Uri,
        _config: &ureq::config::Config,
        timeout: NextTimeout,
    ) -> Result<ResolvedSocketAddrs, ureq::Error> {
        let host = uri.host().ok_or(ureq::Error::HostNotFound)?.to_string();
        let port = uri.port_u16().unwrap_or(443);
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let found = (host.as_str(), port)
                .to_socket_addrs()
                .map(|found| found.collect::<Vec<_>>());
            let _ = tx.send(found);
        });
        let found = rx
            .recv_timeout((*timeout.after).min(FETCH_TIMEOUT))
            .map_err(|_| ureq::Error::Timeout(timeout.reason))??;
        if found.is_empty() || found.iter().any(|addr| !is_public(addr.ip())) {
            return Err(ureq::Error::HostNotFound);
        }
        let mut out = self.empty();
        for addr in found.into_iter().take(16) {
            out.push(addr);
        }
        Ok(out)
    }
}

/// Reads documents from the internet.
#[derive(Debug)]
pub struct WebFetcher {
    agent: ureq::Agent,
}

impl WebFetcher {
    /// A reader that only opens public addresses.
    pub fn new() -> Self {
        let config = ureq::Agent::config_builder()
            .https_only(true)
            .max_redirects(0)
            .max_redirects_will_error(true)
            .proxy(None)
            .timeout_global(Some(FETCH_TIMEOUT))
            .max_idle_connections(0)
            .user_agent("knode")
            .build();
        WebFetcher {
            agent: ureq::Agent::with_parts(config, DefaultConnector::default(), PublicOnly),
        }
    }
}

impl Default for WebFetcher {
    fn default() -> Self {
        WebFetcher::new()
    }
}

impl Fetcher for WebFetcher {
    fn fetch(&self, url: &str) -> io::Result<(Vec<u8>, Option<u64>)> {
        let mut response = self
            .agent
            .get(url)
            .header("accept", "application/json")
            .call()
            .map_err(io::Error::other)?;
        if response.status().as_u16() != 200 {
            return Err(io::Error::other("it did not answer with a document"));
        }
        let max_age = response
            .headers()
            .get("cache-control")
            .and_then(|v| v.to_str().ok())
            .and_then(max_age);
        let bytes = response
            .body_mut()
            .with_config()
            .limit(MAX_DOCUMENT)
            .read_to_vec()
            .map_err(io::Error::other)?;
        Ok((bytes, max_age))
    }
}

fn max_age(header: &str) -> Option<u64> {
    let mut found = None;
    for part in header.split(',') {
        let part = part.trim().to_ascii_lowercase();
        if part == "no-store" || part == "no-cache" {
            return Some(0);
        }
        if let Some(seconds) = part.strip_prefix("max-age=") {
            found = seconds.parse().ok();
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const ID: &str = "https://app.example.com/oauth/client.json";

    #[test]
    fn only_public_addresses_are_opened() {
        for ip in [
            "127.0.0.1",
            "10.1.2.3",
            "192.168.1.1",
            "172.16.0.1",
            "169.254.169.254",
            "100.100.100.100",
            "0.0.0.0",
            "224.0.0.1",
            "255.255.255.255",
            "198.18.0.1",
            "::1",
            "::",
            "::ffff:127.0.0.1",
            "::ffff:93.184.216.34",
            "64:ff9b::7f00:1",
            "2002:7f00:1::",
            "2001::1",
            "2001:db8::1",
            "fc00::1",
            "fe80::1",
            "ff02::1",
        ] {
            assert!(!is_public(ip.parse().unwrap()), "{ip}");
        }
        for ip in ["93.184.216.34", "1.1.1.1", "2606:4700::1111"] {
            assert!(is_public(ip.parse().unwrap()), "{ip}");
        }
    }

    #[test]
    fn a_name_for_this_machine_is_not_opened() {
        let error = WebFetcher::new()
            .fetch("https://localhost/client.json")
            .unwrap_err();
        assert!(error.to_string().contains("host not found"), "{error}");
        let plain = WebFetcher::new().fetch("http://example.com/client.json");
        assert!(plain.is_err());
    }

    #[test]
    fn a_document_is_an_https_address_with_a_path() {
        assert!(is_document(ID));
        for bad in [
            "http://app.example.com/client.json",
            "https://app.example.com",
            "https://app.example.com/",
            "https://app.example.com:8443/client.json",
            "https://app.example.com/a/../client.json",
            "https://127.0.0.1/client.json",
            "https://[::1]/client.json",
            "https://localhost/client.json",
            "https://intranet/client.json",
            "https://ada@app.example.com/client.json",
            "https://app.example.com/client.json#x",
            "knc_abc",
        ] {
            assert!(!is_document(bad), "{bad}");
        }
    }

    #[test]
    fn a_document_must_be_its_own() {
        let doc = |id: &str| {
            json!({ "client_id": id, "client_name": "Grace\u{202e} \n App", "redirect_uris":
                ["https://app.example.com/cb"], "token_endpoint_auth_method": "none" })
            .to_string()
        };
        let app = from_document(ID, doc(ID).as_bytes()).unwrap();
        assert_eq!(app.name, "Grace App");
        assert_eq!(app.site.as_deref(), Some("app.example.com"));
        assert!(from_document(ID, doc("https://other.example.com/x").as_bytes()).is_err());
        assert!(from_document(ID, b"<html>").is_err());
    }

    #[test]
    fn metadata_needs_safe_redirects() {
        for bad in [
            json!({}),
            json!({ "redirect_uris": [] }),
            json!({ "redirect_uris": [1] }),
            json!({ "redirect_uris": ["http://example.com/cb"] }),
            json!({ "redirect_uris": ["https://example.com/cb"], "response_types": ["token"] }),
            json!({ "redirect_uris": ["https://example.com/cb"],
                "grant_types": ["client_credentials"] }),
        ] {
            assert!(from_metadata("x", &bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn caching_follows_the_answer() {
        assert_eq!(max_age("public, max-age=300"), Some(300));
        assert_eq!(max_age("no-store"), Some(0));
        assert_eq!(max_age("public"), None);
    }
}
