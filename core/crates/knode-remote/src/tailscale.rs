//! Tailscale Funnel: makes one local port reachable at an `https` address of the person's own
//! tailnet. TLS ends in Tailscale on this computer, so nobody on the way reads anything.
//!
//! Knode never signs in to Tailscale or changes anything else in it. It adds one public port
//! that nothing used, and takes away only that one.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The environment variable that names the `tailscale` program to use, for tests.
pub const TAILSCALE_VAR: &str = "KNODE_TAILSCALE";
/// The public ports Funnel allows, in the order they are tried.
pub const PORTS: [u16; 3] = [443, 8443, 10000];
/// The first version without TS-2026-008: before it, anyone could keep a processor busy with
/// one request to a Funnel.
const OLDEST: (u32, u32, u32) = (1, 98, 9);
/// How long the program may take to answer.
const WAIT: Duration = Duration::from_secs(20);

/// Whether Tailscale can publish Knode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Readiness {
    /// It is not on this computer.
    NotInstalled,
    /// It is, but it is signed out or off.
    NotRunning,
    /// It is too old to publish anything safely.
    TooOld,
    /// Every public port is taken by something else.
    NoFreePort,
    /// It can.
    Ready,
}

/// What Knode found, and what it would do. Nothing has been done yet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Plan {
    /// Whether it can be done.
    pub readiness: Readiness,
    /// What to do about it when it cannot, for people.
    pub advice: Option<String>,
    /// The `tailscale` program.
    pub program: Option<PathBuf>,
    /// The address Knode would be reachable at.
    pub public_url: Option<String>,
    /// The public port.
    pub https_port: Option<u16>,
    /// The command Knode would run, as a person would type it.
    pub command: Option<String>,
}

impl Plan {
    fn stop(readiness: Readiness, program: Option<PathBuf>, advice: impl Into<String>) -> Self {
        Plan {
            readiness,
            advice: Some(advice.into()),
            program,
            public_url: None,
            https_port: None,
            command: None,
        }
    }
}

/// Finds the `tailscale` program: `given`, the one on `PATH`, or the one inside the Mac app.
pub fn find(given: Option<&Path>) -> Option<PathBuf> {
    if let Some(given) = given {
        return given.is_file().then(|| given.to_path_buf());
    }
    let on_path = std::env::var_os("PATH")
        .map(|path| std::env::split_paths(&path).collect::<Vec<_>>())
        .unwrap_or_default();
    on_path
        .into_iter()
        .filter(|dir| dir.is_absolute())
        .chain(["/usr/local/bin", "/opt/homebrew/bin", "/usr/bin"].map(PathBuf::from))
        .map(|dir| dir.join("tailscale"))
        .chain([PathBuf::from(
            "/Applications/Tailscale.app/Contents/MacOS/Tailscale",
        )])
        .find(|file| file.is_file())
}

struct Output {
    ok: bool,
    out: String,
    err: String,
}

fn run(program: &Path, args: &[&str], wait: Duration) -> Result<Output, String> {
    let mut child = Command::new(program)
        .args(args)
        // The program inside the Mac app is the app itself unless told otherwise.
        .env("TAILSCALE_BE_CLI", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cannot run {}: {e}", program.display()))?;
    fn collect(pipe: Option<impl Read + Send + 'static>) -> std::sync::mpsc::Receiver<String> {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut text = Vec::new();
            if let Some(pipe) = pipe {
                let _ = pipe.take(1024 * 1024).read_to_end(&mut text);
            }
            let _ = tx.send(String::from_utf8_lossy(&text).into_owned());
        });
        rx
    }
    let (out, err) = (collect(child.stdout.take()), collect(child.stderr.take()));
    let started = Instant::now();
    let ok = loop {
        match child.try_wait().map_err(|e| e.to_string())? {
            Some(status) => break status.success(),
            // Funnel waits for the person to allow it on a web page: do not wait with it.
            None if started.elapsed() >= wait => {
                let _ = child.kill();
                let _ = child.wait();
                break false;
            }
            None => std::thread::sleep(Duration::from_millis(30)),
        }
    };
    let text = |rx: std::sync::mpsc::Receiver<String>| {
        rx.recv_timeout(Duration::from_secs(1)).unwrap_or_default()
    };
    Ok(Output {
        ok,
        out: text(out),
        err: text(err),
    })
}

fn json(program: &Path, args: &[&str]) -> Result<Value, String> {
    let output = run(program, args, WAIT)?;
    if !output.ok {
        return Err(said(&output));
    }
    // With nothing published, some versions print nothing.
    if output.out.trim().is_empty() {
        return Ok(Value::Null);
    }
    serde_json::from_str(&output.out)
        .map_err(|_| "Tailscale gave an answer Knode does not understand".into())
}

/// What the program said, short.
fn said(output: &Output) -> String {
    let text = format!("{}\n{}", output.err.trim(), output.out.trim());
    let text = text.trim();
    if text.is_empty() {
        "Tailscale did not answer".into()
    } else {
        text.chars().take(600).collect()
    }
}

fn version(text: &str) -> Option<(u32, u32, u32)> {
    let mut parts = text.split(['.', '-']).map(|p| p.parse().ok());
    Some((parts.next()??, parts.next()??, parts.next()??))
}

fn target(port: u16) -> String {
    format!("http://127.0.0.1:{port}")
}

/// What a public port serves now.
#[derive(Debug, PartialEq, Eq)]
enum Use {
    Free,
    /// Only the local port of Knode.
    Knode,
    Other,
}

/// Reads what `https_port` serves from `funnel status --json`.
fn used_for(status: &Value, https_port: u16, port: u16) -> Use {
    let ending = format!(":{https_port}");
    let mut configs = vec![status];
    if let Some(foreground) = status.get("Foreground").and_then(Value::as_object) {
        configs.extend(foreground.values());
    }
    let mut found = Use::Free;
    for config in configs {
        let tcp = config
            .get("TCP")
            .and_then(|tcp| tcp.get(https_port.to_string()));
        let handlers: Vec<&Value> = config
            .get("Web")
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
            .filter(|(host, _)| host.ends_with(&ending))
            .filter_map(|(_, web)| web.get("Handlers"))
            .collect();
        if tcp.is_none() && handlers.is_empty() {
            continue;
        }
        let ours = handlers.len() == 1
            && handlers[0].as_object().is_some_and(|h| {
                h.len() == 1
                    && h.get("/")
                        .and_then(|root| root.get("Proxy"))
                        .and_then(Value::as_str)
                        == Some(target(port).as_str())
            });
        if !ours {
            return Use::Other;
        }
        found = Use::Knode;
    }
    found
}

/// Finds out whether Tailscale can publish the local port `port`, and how. Changes nothing.
pub fn plan(given: Option<&Path>, port: u16) -> Plan {
    let Some(program) = find(given) else {
        return Plan::stop(
            Readiness::NotInstalled,
            None,
            "Install Tailscale from https://tailscale.com/download, open it and sign in. It is \
             free for personal use. Then run this again.",
        );
    };
    let status = match json(&program, &["status", "--json", "--peers=false"]) {
        Ok(status) => status,
        Err(e) => {
            return Plan::stop(
                Readiness::NotRunning,
                Some(program),
                format!("Open Tailscale, sign in and turn it on. It said: {e}"),
            );
        }
    };
    let name = status
        .pointer("/Self/DNSName")
        .and_then(Value::as_str)
        .map(|name| name.trim_end_matches('.').to_ascii_lowercase())
        .filter(|name| name.contains('.'));
    let running = status.get("BackendState").and_then(Value::as_str) == Some("Running");
    let (true, Some(name)) = (running, name) else {
        return Plan::stop(
            Readiness::NotRunning,
            Some(program),
            "Open Tailscale, sign in and turn it on, with MagicDNS on for your tailnet.",
        );
    };
    let found = status.get("Version").and_then(Value::as_str).unwrap_or("");
    if version(found).is_none_or(|v| v < OLDEST) {
        let (a, b, c) = OLDEST;
        return Plan::stop(
            Readiness::TooOld,
            Some(program),
            format!(
                "Update Tailscale to {a}.{b}.{c} or later. Older versions let anyone on the \
                 internet keep this computer busy once something is published."
            ),
        );
    }
    let published = match json(&program, &["funnel", "status", "--json"]) {
        Ok(published) => published,
        Err(e) => return Plan::stop(Readiness::NotRunning, Some(program), e),
    };
    let free = PORTS
        .into_iter()
        .find(|p| used_for(&published, *p, port) == Use::Knode)
        .or_else(|| {
            PORTS
                .into_iter()
                .find(|p| used_for(&published, *p, port) == Use::Free)
        });
    let Some(https_port) = free else {
        return Plan::stop(
            Readiness::NoFreePort,
            Some(program),
            "Tailscale already uses its public ports 443, 8443 and 10000 for other things. \
             Free one of them, then run this again.",
        );
    };
    let public_url = if https_port == 443 {
        format!("https://{name}")
    } else {
        format!("https://{name}:{https_port}")
    };
    Plan {
        readiness: Readiness::Ready,
        advice: None,
        command: Some(format!(
            "tailscale funnel --bg --https={https_port} {}",
            target(port)
        )),
        program: Some(program),
        public_url: Some(public_url),
        https_port: Some(https_port),
    }
}

/// Publishes the local port `port` at the public port `https_port`, which must be free or
/// already serve it. Returns whether Knode turned it on, and not somebody before.
pub fn publish(program: &Path, https_port: u16, port: u16) -> Result<bool, String> {
    let status = ["funnel", "status", "--json"];
    let before = json(program, &status)?;
    match used_for(&before, https_port, port) {
        Use::Other => {
            return Err(format!(
                "Tailscale uses its public port {https_port} for something else"
            ));
        }
        Use::Knode if is_public(&before, https_port) => return Ok(false),
        Use::Knode | Use::Free => {}
    }
    let output = run(
        program,
        &[
            "funnel",
            "--bg",
            &format!("--https={https_port}"),
            &target(port),
        ],
        WAIT,
    )?;
    let after = json(program, &status)?;
    if used_for(&after, https_port, port) == Use::Knode && is_public(&after, https_port) {
        return Ok(true);
    }
    let text = said(&output);
    // The address of the page where the person allows Funnel in their tailnet, the first time.
    let page = text
        .split_whitespace()
        .find(|word| word.starts_with("https://login.tailscale.com/"));
    Err(match page {
        Some(page) => format!(
            "Your tailnet does not allow Funnel yet. Open {page} to allow it, then run this again."
        ),
        None => format!("Tailscale did not publish Knode. It said: {text}"),
    })
}

fn is_public(status: &Value, https_port: u16) -> bool {
    let ending = format!(":{https_port}");
    status
        .get("AllowFunnel")
        .and_then(Value::as_object)
        .is_some_and(|allowed| {
            allowed
                .iter()
                .any(|(host, on)| host.ends_with(&ending) && on.as_bool() == Some(true))
        })
}

/// Takes away the public port `https_port`, if it still serves only the local port `port`.
pub fn unpublish(program: &Path, https_port: u16, port: u16) -> Result<(), String> {
    let status = ["funnel", "status", "--json"];
    match used_for(&json(program, &status)?, https_port, port) {
        // Somebody changed it since: not Knode's to take away.
        Use::Free | Use::Other => return Ok(()),
        Use::Knode => {}
    }
    let output = run(
        program,
        &["funnel", &format!("--https={https_port}"), "off"],
        WAIT,
    )?;
    if used_for(&json(program, &status)?, https_port, port) == Use::Knode {
        return Err(said(&output));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn versions_are_compared_as_numbers() {
        assert!(version("1.98.9-t1234-g5678").unwrap() >= OLDEST);
        assert!(version("1.98.10").unwrap() >= OLDEST);
        assert!(version("1.104.4").unwrap() >= OLDEST);
        assert!(version("1.98.8").unwrap() < OLDEST);
        assert_eq!(version("dev"), None);
    }

    #[test]
    fn a_public_port_is_ours_only_when_it_serves_nothing_else() {
        let serve = |handlers: Value| {
            json!({ "TCP": { "443": { "HTTPS": true } },
                "Web": { "mac.example.ts.net:443": { "Handlers": handlers } } })
        };
        let ours = json!({ "/": { "Proxy": "http://127.0.0.1:47821" } });
        assert_eq!(used_for(&Value::Null, 443, 47821), Use::Free);
        assert_eq!(used_for(&serve(ours.clone()), 443, 47821), Use::Knode);
        assert_eq!(used_for(&serve(ours.clone()), 8443, 47821), Use::Free);
        assert_eq!(used_for(&serve(ours.clone()), 443, 9999), Use::Other);
        assert_eq!(
            used_for(
                &serve(json!({ "/": { "Proxy": "http://127.0.0.1:47821" },
                    "/blog": { "Path": "/srv" } })),
                443,
                47821
            ),
            Use::Other
        );
        assert_eq!(
            used_for(
                &json!({ "TCP": { "443": { "TCPForward": "x:1" } } }),
                443,
                47821
            ),
            Use::Other
        );
        assert_eq!(
            used_for(
                &json!({ "Foreground": { "s1": serve(json!({ "/": {} })) } }),
                443,
                47821
            ),
            Use::Other
        );
    }
}
