//! A real Knode Cloud server, and a proxy that changes what it answers.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The server's program, or `None` with a word about it: whoever has only this repository can
/// still run its tests.
pub fn program() -> Option<PathBuf> {
    let found = std::env::var_os("KNODE_CLOUD_BIN").map(PathBuf::from);
    if found.is_none() {
        eprintln!(
            "SKIPPED: set KNODE_CLOUD_BIN to the knode-cloud program (knodemd/cloud, `cargo \
             build`) to test against a real server"
        );
    }
    found
}

pub struct Server {
    program: PathBuf,
    pub data: PathBuf,
    pub port: u16,
    settings: Vec<(&'static str, String)>,
    child: Option<Child>,
}

impl Drop for Server {
    fn drop(&mut self) {
        self.kill();
    }
}

/// Below the ports the system gives out by itself, so nothing takes it before the server does or
/// while the server is down.
fn free_port() -> u16 {
    static NEXT: AtomicU16 = AtomicU16::new(0);
    let base = 20_000 + (std::process::id() % 1_000) as u16 * 10;
    loop {
        let port = base + NEXT.fetch_add(1, Ordering::Relaxed);
        if TcpListener::bind(("127.0.0.1", port)).is_ok() {
            return port;
        }
    }
}

fn answers(port: u16) -> bool {
    let ask = || {
        let mut server = TcpStream::connect(("127.0.0.1", port)).ok()?;
        server
            .write_all(b"GET /healthz HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n")
            .ok()?;
        head(&mut BufReader::new(server))
    };
    ask().is_some()
}

impl Server {
    pub fn start(program: &Path, data: &Path) -> Server {
        Self::with(program, data, &[])
    }

    pub fn with(program: &Path, data: &Path, settings: &[(&'static str, &str)]) -> Server {
        Self::on(free_port(), program, data, settings)
    }

    fn on(port: u16, program: &Path, data: &Path, settings: &[(&'static str, &str)]) -> Server {
        let mut server = Server {
            program: program.to_owned(),
            data: data.to_owned(),
            port,
            settings: settings
                .iter()
                .map(|(k, v)| (*k, (*v).to_owned()))
                .collect(),
            child: None,
        };
        server.run();
        server
    }

    /// The server with a proxy in front, whose address is the one the server knows as its own.
    pub fn behind(
        program: &Path,
        data: &Path,
        settings: &[(&'static str, &str)],
    ) -> (Server, Proxy) {
        let port = free_port();
        let proxy = Proxy::to(port);
        let url = proxy.url();
        let mut settings = settings.to_vec();
        settings.push(("KNODE_CLOUD_PUBLIC_URL", &url));
        (Self::on(port, program, data, &settings), proxy)
    }

    fn command(&self) -> Command {
        let mut command = Command::new(&self.program);
        command
            .env("KNODE_CLOUD_DATA", &self.data)
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        command
    }

    pub fn run(&mut self) {
        let mut command = self.command();
        command
            .arg("serve")
            .env("KNODE_CLOUD_LISTEN", format!("127.0.0.1:{}", self.port))
            .env("KNODE_CLOUD_REGISTRATION", "open")
            .env("KNODE_CLOUD_RATE_PER_ADDRESS", "0")
            .env("KNODE_CLOUD_RATE_PER_ACCOUNT", "0")
            .envs(self.settings.iter().map(|(k, v)| (k, v)));
        self.child = Some(command.spawn().unwrap());
        let start = Instant::now();
        // An answer, not only a connection: a test that starts another program holds, for a moment,
        // the socket that looked for a free port, and the server may find it taken.
        while !answers(self.port) {
            if matches!(self.child.as_mut().unwrap().try_wait(), Ok(Some(_))) {
                self.child = Some(command.spawn().unwrap());
            }
            assert!(
                start.elapsed() < Duration::from_secs(20),
                "it did not start"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// As if the power went.
    pub fn kill(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    pub fn backup(&self, to: &Path) {
        let done = self.command().arg("backup").arg(to).status().unwrap();
        assert!(done.success(), "backup");
    }

    /// Puts the server back as a backup has it, or with nothing. A server dates it in whole seconds,
    /// and that is how devices tell one restore from another: two never share a second here, as they
    /// would not outside a test.
    pub fn restore(&mut self, from: Option<&Path>) {
        self.kill();
        std::thread::sleep(Duration::from_millis(1100));
        std::fs::remove_dir_all(&self.data).unwrap();
        if let Some(from) = from {
            let done = self.command().arg("restore").arg(from).status().unwrap();
            assert!(done.success(), "restore");
        }
        self.run();
    }

    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }
}

/// What a proxy does with an answer: it gets `METHOD /path`, the status and the body.
pub type Lie = Box<dyn Fn(&str, &mut u16, &mut Vec<u8>) + Send>;

/// Stands between a device and the server and changes the answers.
pub struct Proxy {
    pub port: u16,
    lie: Arc<Mutex<Option<Lie>>>,
    /// Every request that went through.
    pub asked: Arc<Mutex<Vec<String>>>,
    /// Whether a lie gets the answers compressed, as they travel.
    pub packs: Arc<AtomicBool>,
}

fn head(reader: &mut impl BufRead) -> Option<(String, Vec<String>, usize)> {
    let mut first = String::new();
    reader.read_line(&mut first).ok().filter(|n| *n > 0)?;
    let (mut headers, mut length) = (Vec::new(), 0);
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).ok()?;
        let line = line.trim_end().to_owned();
        if line.is_empty() {
            return Some((first.trim_end().to_owned(), headers, length));
        }
        let lower = line.to_lowercase();
        if let Some(n) = lower.strip_prefix("content-length:") {
            length = n.trim().parse().ok()?;
        } else if !lower.starts_with("connection:") {
            headers.push(line);
        }
    }
}

impl Proxy {
    pub fn to(server: u16) -> Proxy {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let proxy = Proxy {
            port: listener.local_addr().unwrap().port(),
            lie: Arc::default(),
            asked: Arc::default(),
            packs: Arc::default(),
        };
        let (lie, asked) = (proxy.lie.clone(), proxy.asked.clone());
        let packs = proxy.packs.clone();
        std::thread::spawn(move || {
            for client in listener.incoming().flatten() {
                let (lie, asked, packs) = (lie.clone(), asked.clone(), packs.clone());
                std::thread::spawn(move || pass(client, server, &lie, &asked, &packs));
            }
        });
        proxy
    }

    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    pub fn lies(&self, lie: impl Fn(&str, &mut u16, &mut Vec<u8>) + Send + 'static) {
        *self.lie.lock().unwrap() = Some(Box::new(lie));
    }

    pub fn is_honest(&self) {
        *self.lie.lock().unwrap() = None;
    }
}

/// One request on each connection.
fn pass(
    client: TcpStream,
    server: u16,
    lie: &Mutex<Option<Lie>>,
    asked: &Mutex<Vec<String>>,
    packs: &AtomicBool,
) -> Option<()> {
    let mut from = BufReader::new(client.try_clone().ok()?);
    let (first, headers, length) = head(&mut from)?;
    let mut body = vec![0; length];
    from.read_exact(&mut body).ok()?;
    // A lie is about the text of an answer, unless it asked for what really travels.
    let changes = lie.lock().unwrap().is_some() && !packs.load(Ordering::Relaxed);
    let is_accept = |h: &String| h.to_lowercase().starts_with("accept-encoding:");
    let headers: Vec<_> = headers
        .into_iter()
        .filter(|h| !(changes && is_accept(h)))
        .collect();
    let mut upstream = TcpStream::connect(("127.0.0.1", server)).ok()?;
    let mut ask = format!(
        "{first}\r\n{}\r\nConnection: close\r\n",
        headers.join("\r\n")
    );
    ask.push_str(&format!("Content-Length: {length}\r\n\r\n"));
    upstream.write_all(ask.as_bytes()).ok()?;
    upstream.write_all(&body).ok()?;
    let mut answer = BufReader::new(upstream);
    let (status_line, headers, length) = head(&mut answer)?;
    let method = first.split(' ').next()?.to_owned();
    let mut said = vec![0; if method == "HEAD" { 0 } else { length }];
    answer.read_exact(&mut said).ok()?;
    let mut status: u16 = status_line.split(' ').nth(1)?.parse().ok()?;
    let what = first.rsplit_once(' ')?.0.to_owned();
    asked.lock().unwrap().push(what.clone());
    let honest = said.clone();
    if let Some(lie) = &*lie.lock().unwrap() {
        lie(&what, &mut status, &mut said);
    }
    // One that lost its end breaks off, as a connection that is cut.
    let length = match honest.starts_with(&said) && status < 400 {
        true => honest.len(),
        false => said.len(),
    };
    let mut to = client;
    let text = format!(
        "HTTP/1.1 {status} X\r\n{}\r\nConnection: close\r\nContent-Length: {length}\r\n\r\n",
        headers.join("\r\n")
    );
    to.write_all(text.as_bytes()).ok()?;
    to.write_all(&said).ok()
}
