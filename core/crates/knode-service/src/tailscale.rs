//! Tailscale: makes one local port reachable at an `https` address of the person's own tailnet,
//! from the whole internet with Funnel (remote access) or only from the devices of the tailnet
//! with Serve (Knode Cloud on this computer). TLS ends in Tailscale on this computer, so nobody on
//! the way reads anything.
//!
//! Knode never signs in to Tailscale or changes anything else in it. It adds one public port
//! that nothing used, and takes away only what leads to its own local port. It does so while it
//! listens there and no longer: `funnel --bg` outlives the program that ran it, and what comes
//! in carries the tokens of the agents.
//!
//! A Unix socket would leave no port for another program to take, but Tailscale only leads to
//! one when root sets it. A secret in the path would tell
//! Knode that a request came through Tailscale, not Tailscale that Knode is the one listening.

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
/// The ports for what only the tailnet sees, in the order they are tried. Remote access takes 443.
const PRIVATE_PORTS: [u16; 3] = [8443, 10000, 443];
/// The first version that writes `serve` as Knode does.
const OLDEST_PRIVATE: (u32, u32, u32) = (1, 52, 0);
/// How long the program may take in all, when a person waits for it.
pub const PATIENT: Duration = Duration::from_secs(30);
/// The same when the service is stopping, or trying again by itself.
pub const BRIEF: Duration = Duration::from_secs(4);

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
    /// The tailnet gives no `https` certificates: they are off, or something other than Tailscale
    /// runs it, such as Headscale.
    NoCertificates,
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

fn run(program: &Path, args: &[&str], until: Instant) -> Result<Output, String> {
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
    let ok = loop {
        match child.try_wait().map_err(|e| e.to_string())? {
            Some(status) => break status.success(),
            // Funnel waits for the person to allow it on a web page: do not wait with it.
            None if Instant::now() >= until => {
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

fn json(program: &Path, args: &[&str], until: Instant) -> Result<Value, String> {
    let output = run(program, args, until)?;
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

/// Asks what is published. Changes nothing.
const STATUS: [&str; 3] = ["funnel", "status", "--json"];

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

/// The public ports that lead to the local port `port`, whatever else they serve.
fn lead_to(status: &Value, port: u16) -> Vec<String> {
    let here = |target: &str| {
        let target = target.split_once("://").map_or(target, |(_, rest)| rest);
        let host = target.split('/').next().unwrap_or("");
        host.rsplit_once(':')
            .is_some_and(|(_, p)| p == port.to_string())
    };
    let mut configs = vec![status];
    if let Some(foreground) = status.get("Foreground").and_then(Value::as_object) {
        configs.extend(foreground.values());
    }
    let mut found = Vec::new();
    for config in configs {
        let web = config.get("Web").and_then(Value::as_object);
        for (host, served) in web.into_iter().flatten() {
            let https_port = host.rsplit(':').next().unwrap_or("");
            let handlers = served.get("Handlers").and_then(Value::as_object);
            let ours = handlers.into_iter().flatten().any(|(_, handler)| {
                handler
                    .get("Proxy")
                    .and_then(Value::as_str)
                    .is_some_and(here)
            });
            if ours && is_public(config, https_port) {
                found.push(https_port.to_string());
            }
        }
        let tcp = config.get("TCP").and_then(Value::as_object);
        for (https_port, served) in tcp.into_iter().flatten() {
            let to = served.get("TCPForward").and_then(Value::as_str);
            if to.is_some_and(here) && is_public(config, https_port) {
                found.push(https_port.clone());
            }
        }
    }
    found.sort();
    found.dedup();
    found
}

/// Finds out whether Tailscale can publish the local port `port`, and how. Changes nothing.
/// `ours` is the local port Knode published before, which is given up for this one.
pub fn plan(given: Option<&Path>, port: u16, ours: Option<u16>) -> Plan {
    let Some(program) = find(given) else {
        return Plan::stop(
            Readiness::NotInstalled,
            None,
            "Install Tailscale from https://tailscale.com/download, open it and sign in. It is \
             free for personal use. Then try again.",
        );
    };
    let until = Instant::now() + PATIENT;
    let status = match json(&program, &["status", "--json", "--peers=false"], until) {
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
    let published = match json(&program, &STATUS, until) {
        Ok(published) => published,
        Err(e) => return Plan::stop(Readiness::NotRunning, Some(program), e),
    };
    let free = PORTS
        .into_iter()
        .find(|p| {
            [Some(port), ours]
                .into_iter()
                .flatten()
                .any(|port| used_for(&published, *p, port) == Use::Knode)
        })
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
             Free one of them, then try again.",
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
/// already serve it. On an error it may be public or not: [`unpublish`] finds out.
pub fn publish(program: &Path, https_port: u16, port: u16, wait: Duration) -> Result<(), String> {
    let until = Instant::now() + wait;
    let public = https_port.to_string();
    let before = json(program, &STATUS, until)?;
    match used_for(&before, https_port, port) {
        Use::Other => {
            return Err(format!(
                "Tailscale uses its public port {https_port} for something else"
            ));
        }
        Use::Knode if is_public(&before, &public) => return Ok(()),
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
        until,
    )?;
    // The first time it waits for the person, so it may have used all the time there was.
    let after = json(program, &STATUS, until.max(Instant::now() + BRIEF))?;
    if used_for(&after, https_port, port) == Use::Knode && is_public(&after, &public) {
        return Ok(());
    }
    let text = said(&output);
    // The address of the page where the person allows Funnel in their tailnet, the first time.
    let page = text
        .split_whitespace()
        .find(|word| word.starts_with("https://login.tailscale.com/"));
    Err(match page {
        Some(page) => format!(
            "Your tailnet does not allow Funnel yet. Open {page} to allow it, then try again."
        ),
        None => format!("Tailscale did not publish Knode. It said: {text}"),
    })
}

fn is_public(status: &Value, https_port: &str) -> bool {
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

/// Asks what the tailnet sees of this computer. Changes nothing.
const PRIVATE_STATUS: [&str; 3] = ["serve", "status", "--json"];

/// Where the tailnet can reach a local port.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrivatePlace {
    /// The `tailscale` program.
    pub program: PathBuf,
    /// The address, with `https`.
    pub url: String,
    /// The port of the address.
    pub https_port: u16,
}

/// The address of a port on this computer, or what is missing. `choose`
/// takes the port, from what Tailscale serves now. Changes nothing.
fn place(
    given: Option<&Path>,
    choose: impl FnOnce(&Value) -> Option<u16>,
) -> Result<PrivatePlace, (Readiness, String)> {
    let stop = |readiness, advice: &str| (readiness, advice.to_owned());
    let program = find(given).ok_or_else(|| {
        stop(
            Readiness::NotInstalled,
            "Install Tailscale from https://tailscale.com/download on this computer and on your \
             other devices, and sign in with the same account. It is free for personal use.",
        )
    })?;
    let until = Instant::now() + PATIENT;
    let status = json(&program, &["status", "--json", "--peers=false"], until);
    let status = status.unwrap_or(Value::Null);
    let name = status
        .pointer("/Self/DNSName")
        .and_then(Value::as_str)
        .map(|name| name.trim_end_matches('.').to_ascii_lowercase())
        .filter(|name| name.contains('.'));
    let running = status.get("BackendState").and_then(Value::as_str) == Some("Running");
    let (true, Some(name)) = (running, name) else {
        return Err(stop(
            Readiness::NotRunning,
            "Open Tailscale, sign in and turn it on, with MagicDNS on for your tailnet.",
        ));
    };
    let found = status.get("Version").and_then(Value::as_str).unwrap_or("");
    if version(found).is_none_or(|v| v < OLDEST_PRIVATE) {
        return Err(stop(
            Readiness::TooOld,
            "Update Tailscale on this computer.",
        ));
    }
    let certificates = status.get("CertDomains").and_then(Value::as_array);
    let has_one = certificates.into_iter().flatten().any(|domain| {
        domain
            .as_str()
            .is_some_and(|domain| domain.eq_ignore_ascii_case(&name))
    });
    if !has_one {
        return Err(stop(
            Readiness::NoCertificates,
            "Your tailnet gives no HTTPS certificates: turn them on in the DNS page of \
             https://login.tailscale.com/admin/dns. If Headscale or another server runs your \
             tailnet it cannot, and you need a Knode Cloud with an address of its own.",
        ));
    }
    let served = json(&program, &PRIVATE_STATUS, until).map_err(|e| (Readiness::NotRunning, e))?;
    let https_port = choose(&served).ok_or_else(|| {
        stop(
            Readiness::NoFreePort,
            "Tailscale already uses its ports 8443, 10000 and 443 for other things. Free one of \
             them, then try again.",
        )
    })?;
    let url = match https_port {
        443 => format!("https://{name}"),
        port => format!("https://{name}:{port}"),
    };
    Ok(PrivatePlace {
        program,
        url,
        https_port,
    })
}

/// Finds the address at which the tailnet, and nobody else, can reach the local port `port`.
pub fn plan_private(given: Option<&Path>, port: u16) -> Result<PrivatePlace, (Readiness, String)> {
    place(given, |served| {
        let uses = |wanted: Use| {
            PRIVATE_PORTS
                .into_iter()
                // One that Funnel was left on would be public the moment something is there.
                .filter(|p| !is_public(served, &p.to_string()))
                .find(|p| used_for(served, *p, port) == wanted)
        };
        uses(Use::Knode).or_else(|| uses(Use::Free))
    })
}

/// Lets the tailnet, and nobody else, reach the local port `port` at the port `https_port` of
/// `url`, which has to be the address this computer has now: devices keep it and sign it.
pub fn publish_private(
    program: &Path,
    url: Option<&str>,
    https_port: u16,
    port: u16,
    wait: Duration,
) -> Result<(), String> {
    let public = https_port.to_string();
    let open_to_all = || {
        format!(
            "the port {https_port} of Tailscale is open to the whole internet: turn that off with \
             `tailscale funnel --https={https_port} off`"
        )
    };
    let mut before = Value::Null;
    let now = place(Some(program), |served| {
        before = served.clone();
        Some(https_port)
    })
    .map_err(|(_, advice)| advice)?;
    if let Some(url) = url.filter(|url| now.url != *url) {
        return Err(format!(
            "this computer is {} in Tailscale now, and your devices know it as {url}: give it its \
             name back in Tailscale",
            now.url
        ));
    }
    if is_public(&before, &public) {
        // Someone opened the one of Knode to the internet: better nowhere than there.
        if used_for(&before, https_port, port) == Use::Knode {
            unpublish_private(program, port, BRIEF)
                .map_err(|e| format!("{}. It is still there: {e}", open_to_all()))?;
        }
        return Err(open_to_all());
    }
    match used_for(&before, https_port, port) {
        Use::Other => {
            return Err(format!(
                "Tailscale uses its port {https_port} for something else"
            ));
        }
        Use::Knode => return Ok(()),
        Use::Free => {}
    }
    let until = Instant::now() + wait;
    let output = run(
        program,
        &[
            "serve",
            "--bg",
            &format!("--https={https_port}"),
            &target(port),
        ],
        until,
    )?;
    let after = json(program, &PRIVATE_STATUS, until.max(Instant::now() + BRIEF))?;
    if used_for(&after, https_port, port) == Use::Knode {
        if is_public(&after, &public) {
            let _ = unpublish_private(program, port, BRIEF);
            return Err(open_to_all());
        }
        return Ok(());
    }
    let text = said(&output);
    let page = text
        .split_whitespace()
        .find(|word| word.starts_with("https://login.tailscale.com/"));
    Err(match page {
        Some(page) => format!(
            "Your tailnet does not allow Serve yet. Open {page} to allow it, then try again."
        ),
        None => format!("Tailscale did not make Knode Cloud reachable. It said: {text}"),
    })
}

/// Takes away every port of the tailnet that serves only the local port `port`, and returns `Ok`
/// only after Tailscale said that none is left. What others published is left alone.
pub fn unpublish_private(program: &Path, port: u16, wait: Duration) -> Result<(), String> {
    let until = Instant::now() + wait;
    let ours = |status: &Value| {
        let mut ports = PRIVATE_PORTS.into_iter();
        ports.find(|p| used_for(status, *p, port) == Use::Knode)
    };
    let mut status = json(program, &PRIVATE_STATUS, until)?;
    for _ in PRIVATE_PORTS {
        let Some(https_port) = ours(&status) else {
            break;
        };
        let off = format!("--https={https_port}");
        run(program, &["serve", &off, "off"], until)?;
        status = json(program, &PRIVATE_STATUS, until)?;
    }
    match ours(&status) {
        None => Ok(()),
        Some(https_port) => Err(format!(
            "the port {https_port} of Tailscale still leads to Knode Cloud: take it away with \
             `tailscale serve --https={https_port} off`"
        )),
    }
}

/// Takes away every public port that serves only the local port `port`, and returns `Ok` only
/// after Tailscale said that none leads there any more. What others published is left alone.
pub fn unpublish(program: &Path, port: u16, wait: Duration) -> Result<(), String> {
    let until = Instant::now() + wait;
    let mut status = json(program, &STATUS, until)?;
    let ours = |status: &Value| {
        PORTS
            .into_iter()
            .filter(|p| used_for(status, *p, port) == Use::Knode)
            .collect::<Vec<_>>()
    };
    let mut said_last = None;
    let found = ours(&status);
    if !found.is_empty() {
        for https_port in found {
            let output = run(
                program,
                &["funnel", &format!("--https={https_port}"), "off"],
                until,
            )?;
            said_last = (!output.ok).then(|| said(&output)).or(said_last);
        }
        status = json(program, &STATUS, until)?;
    }
    let mut left = lead_to(&status, port);
    left.extend(ours(&status).iter().map(u16::to_string));
    left.sort();
    left.dedup();
    let Some(https_port) = left.first() else {
        return Ok(());
    };
    Err(match said_last {
        Some(text) => {
            format!("the public port {https_port} is still there. Tailscale said: {text}")
        }
        None => format!(
            "the public port {https_port} still leads to Knode, set up by something else or next \
             to other things. See it with `tailscale funnel status` and take it away with \
             `tailscale funnel --https={https_port} off`"
        ),
    })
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

    #[test]
    fn any_public_way_to_the_port_is_found() {
        let web = |to: &str| {
            json!({ "Web": { "mac.example.ts.net:443": { "Handlers": {
                "/blog": { "Path": "/srv" }, "/x": { "Proxy": to } } } },
                "AllowFunnel": { "mac.example.ts.net:443": true } })
        };
        for to in ["http://127.0.0.1:47821", "http://localhost:47821/a"] {
            assert_eq!(lead_to(&web(to), 47821), ["443"], "{to}");
        }
        assert!(lead_to(&web("http://127.0.0.1:478"), 47821).is_empty());
        assert!(lead_to(&Value::Null, 47821).is_empty());
        let tcp = json!({ "TCP": { "8443": { "TCPForward": "127.0.0.1:47821" } },
            "AllowFunnel": { "mac.example.ts.net:8443": true } });
        assert_eq!(lead_to(&tcp, 47821), ["8443"]);
        assert_eq!(
            lead_to(&json!({ "Foreground": { "s": tcp } }), 47821),
            ["8443"]
        );
        // In the tailnet only: not public.
        let mut private = web("http://127.0.0.1:47821");
        private["AllowFunnel"] = json!({});
        assert!(lead_to(&private, 47821).is_empty());
    }
}
