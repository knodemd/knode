//! Spaces shared by several people through a real `knode-cloud` server, as the apps and the CLI
//! use them. Skipped, with a message, when `KNODE_CLOUD_BIN` does not say where the server is.

#[allow(dead_code)]
#[path = "../../knode-sync/tests/common/cloud.rs"]
mod cloud;

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use cloud::{Server, program};
use knode_format::{GrantLevel, NewNode, NodeId, NodeUpdate, Provenance};
use knode_service::keys::{MemoryKeyStore, fingerprint, generate_key};
use knode_service::protocol::codes;
use knode_service::{
    Carrier, Client, Config, Error, LinkOver, LinkShows, RpcError, ServiceHandle, StorageCheck,
    SyncOptions, SyncState, Team, start,
};

struct Device {
    service: Option<ServiceHandle>,
    client: Client,
    home: PathBuf,
    secrets: Arc<MemoryKeyStore>,
}

impl Device {
    fn new(dir: &Path, name: &str) -> Device {
        Device::with(&dir.join(name), Arc::new(MemoryKeyStore::new()))
    }

    fn with(home: &Path, secrets: Arc<MemoryKeyStore>) -> Device {
        let options = SyncOptions {
            every: Duration::from_millis(50),
            backoff: Duration::from_millis(100),
            max_backoff: Duration::from_millis(400),
            listen: Duration::from_secs(2),
            secrets: Some(secrets.clone()),
        };
        let service = start(Config::new(home).with_sync(options)).unwrap();
        let client = Client::connect(service.socket_path()).unwrap();
        Device {
            service: Some(service),
            client,
            home: fs::canonicalize(home).unwrap(),
            secrets,
        }
    }

    /// Stops the service, does something without it, and starts it again.
    fn restart(self, meanwhile: impl FnOnce(&Path)) -> Device {
        let (home, secrets) = (self.home.clone(), self.secrets.clone());
        drop(self);
        meanwhile(&home);
        Device::with(&home, secrets)
    }

    fn share(&self, note: &NodeId) -> String {
        let made = self.client.share_note(self.space(), note, None, None);
        made.unwrap().id
    }

    fn kept(&self) -> String {
        fs::read_to_string(self.home.join("sync.json")).unwrap()
    }

    /// The links as the list says them.
    fn over(&self) -> Vec<Option<LinkOver>> {
        let links = self.client.shared_notes(None).unwrap();
        links.iter().map(|link| link.over).collect()
    }

    fn space(&self) -> PathBuf {
        self.home.join("Garden.knode")
    }

    fn has(&self, title: &str) -> bool {
        let found = self.client.recent(self.space(), 100).unwrap();
        found.iter().any(|n| n.title == title)
    }

    fn write(&self, title: &str) -> Result<knode_format::Node, Error> {
        self.client
            .create_node(self.space(), NewNode::note(title, "Text"), &person())
    }

    fn bring(&self) {
        until("the space to be given", || {
            let there = self.client.sync_spaces(None).unwrap();
            there.iter().any(|s| !s.waiting && s.name == "Garden")
        });
        let id = self.client.sync_spaces(None).unwrap()[0].id.clone();
        self.client.sync_bring(&id, self.space(), None).unwrap();
        until("the first round", || self.state() == SyncState::UpToDate);
    }

    fn state(&self) -> SyncState {
        self.client.sync_status().unwrap().spaces[0].state
    }

    fn role(&self) -> Option<String> {
        self.client.sync_status().unwrap().spaces[0].role.clone()
    }

    fn problem(&self) -> Option<String> {
        self.client.sync_status().unwrap().spaces[0]
            .error_kind
            .clone()
    }

    fn account(&self) -> String {
        self.client.sync_status().unwrap().account.unwrap()
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        if let Some(service) = self.service.take() {
            let _ = service.stop();
        }
    }
}

fn person() -> Provenance {
    Provenance::person("user")
}

fn until(what: &str, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        let waited = start.elapsed();
        assert!(waited < Duration::from_secs(30), "waited for {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn refused<T: std::fmt::Debug>(result: Result<T, Error>) -> RpcError {
    match result {
        Err(Error::Rpc(e)) => e,
        other => panic!("expected an error from the service, got {other:?}"),
    }
}

fn kind<T: std::fmt::Debug>(result: Result<T, Error>) -> String {
    refused(result).kind().unwrap_or_default().to_owned()
}

fn role_of(team: &Team, account: &str) -> Option<String> {
    let found = team.people.iter().find(|p| p.account == account)?;
    found.role.clone()
}

#[test]
fn people_share_a_space_and_only_do_what_their_role_says() {
    let Some(program) = program() else { return };
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let server = Server::start(&program, &dir.join("server"));
    let url = server.url();
    let mac = Device::new(dir, "mac");
    let laptop = Device::new(dir, "laptop");

    mac.client.create_space(mac.space(), "Garden").unwrap();
    let plums = mac.write("Plums").unwrap();
    let carrier = Carrier::Cloud { url: url.clone() };
    mac.client.sync_set_up(&carrier, Some("Ada"), None).unwrap();
    mac.client.sync_add(mac.space(), None).unwrap();
    until("the first round", || mac.state() == SyncState::UpToDate);
    assert_eq!(mac.role().unwrap(), "owner");

    // Grace has never used sync: the link is all she needs.
    let made = mac.client.team_invite(mac.space(), "editor", None).unwrap();
    assert_eq!(mac.client.team_invites(mac.space()).unwrap().len(), 1);
    let look = laptop.client.team_look(&made.link).unwrap();
    assert_eq!((look.server, look.invited), (url.clone(), None));
    let without_a_name = refused(laptop.client.team_accept(&made.link, None));
    assert_eq!(without_a_name.code, codes::INVALID_PARAMS);
    let done = laptop
        .client
        .team_accept(&made.link, Some("Grace"))
        .unwrap();
    assert_eq!(done.phrase.unwrap().split(' ').count(), 24);
    assert_eq!(
        (done.invited.name.as_str(), done.invited.role.as_str()),
        ("Ada", "editor")
    );
    laptop.bring();
    let (ada, grace) = (mac.account(), laptop.account());
    let team = mac.client.team(mac.space()).unwrap();
    assert_eq!(role_of(&team, &grace).unwrap(), "editor");
    assert!(team.people.iter().any(|p| p.name == "Grace" && !p.you));
    assert!(team.people.iter().any(|p| p.name == "Ada" && p.you));
    assert!(mac.client.team_invites(mac.space()).unwrap().is_empty());

    // Who changed what, whatever the change says of itself.
    let update = NodeUpdate {
        body: Some("Ripe in August".into()),
        ..NodeUpdate::default()
    };
    laptop
        .client
        .update_node(laptop.space(), &plums.id, update, &person())
        .unwrap();
    let ripe = || {
        let node = mac.client.get_node(mac.space(), &plums.id).unwrap();
        node.unwrap().body == "Ripe in August"
    };
    until("her change", ripe);
    let changes = mac.client.changes(mac.space(), 1, None).unwrap();
    let by = mac
        .client
        .team_authors(mac.space(), &[changes[0].id])
        .unwrap();
    assert_eq!(
        (by[0].name.as_str(), &by[0].account, by[0].you),
        ("Grace", &grace, false)
    );

    // A reader reads, on every way in, and so do the agents of a reader.
    let key = generate_key().unwrap();
    let ada_there = person();
    laptop
        .client
        .add_agent("writer", "claude-code", &fingerprint(&key), &ada_there)
        .unwrap();
    laptop
        .client
        .set_grant("writer", laptop.space(), GrantLevel::Write, &ada_there)
        .unwrap();
    let socket = laptop.service.as_ref().unwrap().socket_path().to_owned();
    let agent = Client::connect_as_agent(&socket, &key).unwrap();
    let by_agent = Provenance::agent("writer");
    let note = |title| NewNode::note(title, "By an agent");
    agent
        .create_node(laptop.space(), note("One"), &by_agent)
        .unwrap();
    until("the note of the agent", || mac.has("One"));
    let team = mac
        .client
        .team_set_role(mac.space(), &grace, "reader")
        .unwrap();
    assert_eq!(role_of(&team, &grace).unwrap(), "reader");
    until("the role", || laptop.role().as_deref() == Some("reader"));
    assert_eq!(kind(laptop.write("No")), "read_only_space");
    let e = refused(agent.create_node(laptop.space(), note("No"), &by_agent));
    assert_eq!(e.code, codes::FORBIDDEN);
    assert_eq!(
        agent.my_spaces().unwrap()[0].level,
        GrantLevel::Read,
        "an agent never does more than its person"
    );
    assert_eq!(
        kind(laptop.client.team_invite(laptop.space(), "reader", None)),
        "team_not_allowed"
    );
    mac.write("Still read").unwrap();
    until("what others write", || laptop.has("Still read"));

    mac.client
        .team_set_role(mac.space(), &grace, "admin")
        .unwrap();
    until("the role", || laptop.role().as_deref() == Some("admin"));
    laptop.write("Welcome").unwrap();
    until("her note", || mac.has("Welcome"));
    assert_eq!(
        kind(laptop.client.team_invite(laptop.space(), "admin", None)),
        "team_owners_only"
    );

    // Passing it on, and then leaving: the copy stays and is hers alone.
    assert_eq!(kind(mac.client.team_leave(mac.space())), "team_last_owner");
    mac.client.team_pass_ownership(mac.space(), &grace).unwrap();
    until("the new owner", || {
        laptop.role().as_deref() == Some("owner")
    });
    until("the old one", || mac.role().as_deref() == Some("admin"));
    let left = mac.client.team_leave(mac.space()).unwrap();
    assert!(left.spaces.is_empty());
    mac.write("On my own").unwrap();
    until("the others to know", || {
        let team = laptop.client.team(laptop.space()).unwrap();
        role_of(&team, &ada).is_none()
    });
    assert!(!laptop.has("On my own"));

    // She comes back as a reader and is taken out.
    let made = laptop
        .client
        .team_invite(laptop.space(), "reader", Some(600))
        .unwrap();
    let look = mac.client.team_look(&made.link).unwrap();
    assert_eq!(look.invited.unwrap().name, "Grace");
    mac.client.team_accept(&made.link, None).unwrap();
    fs::remove_dir_all(mac.space()).unwrap();
    mac.bring();
    until("the role", || mac.role().as_deref() == Some("reader"));
    laptop.client.team_remove(laptop.space(), &ada).unwrap();
    until("the end", || mac.problem().as_deref() == Some("sync_gone"));
    assert_eq!(mac.state(), SyncState::Gone);
    assert!(mac.has("Plums"), "what she had stays");
    mac.client.sync_remove(mac.space()).unwrap();
    mac.write("Mine now").unwrap();
}

#[test]
fn links_devices_and_names() {
    let Some(program) = program() else { return };
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let server = Server::start(&program, &dir.join("server"));
    let carrier = Carrier::Cloud { url: server.url() };
    let mac = Device::new(dir, "mac");
    let phone = Device::new(dir, "phone");
    mac.client.create_space(mac.space(), "Garden").unwrap();
    let note = mac.write("Plums").unwrap();
    let made = mac.client.sync_set_up(&carrier, Some("Ada"), None).unwrap();
    let phrase = made.phrase.unwrap();
    mac.client.sync_add(mac.space(), None).unwrap();
    until("the first round", || mac.state() == SyncState::UpToDate);

    let link = mac
        .client
        .share_note(mac.space(), &note.id, Some(3600), None)
        .unwrap();
    assert!(
        link.link
            .starts_with(&format!("{}/s/{}#", server.url(), link.id))
    );
    let links = mac.client.shared_notes(None).unwrap();
    assert_eq!(links[0].title.as_deref(), Some("Plums"));
    assert_eq!(links[0].node, Some(note.id));
    assert!(links[0].expires_at.is_some());
    let kept = fs::read_to_string(mac.home.join("sync.json")).unwrap();
    let (_, key) = link.link.split_once('#').unwrap();
    assert!(!kept.contains(key), "the key of a link is not kept");
    assert!(mac.client.unshare_note(&link.id, None).unwrap().is_empty());

    phone.client.sync_join(&carrier, Some(&phrase)).unwrap();
    phone.bring();
    assert_eq!(
        mac.client.sync_name(Some("Ada L."), None).unwrap(),
        "Ada L."
    );
    assert_eq!(phone.client.sync_name(None, None).unwrap(), "Ada L.");
    let devices = mac.client.sync_devices(None).unwrap();
    assert_eq!(devices.len(), 2, "one for each device, whatever it syncs");
    let this = devices.iter().find(|d| d.current).unwrap();
    assert_eq!(
        refused(mac.client.sync_sign_out(&this.id, None)).code,
        codes::INVALID_PARAMS
    );
    let other = devices.iter().find(|d| !d.current).unwrap();
    assert_eq!(mac.client.sync_sign_out(&other.id, None).unwrap().len(), 1);
    phone.write("Not sent").unwrap();
    until("the phone to know", || {
        phone.problem().as_deref() == Some("sync_signed_out")
    });
    assert!(phone.has("Plums"));
    // It joins again, with the phrase, and nothing it wrote is lost.
    phone.client.sync_stop().unwrap();
    phone.client.sync_join(&carrier, Some(&phrase)).unwrap();
    phone.client.sync_add(phone.space(), None).unwrap();
    until("what it wrote", || mac.has("Not sent"));

    // Whoever stops sync is not in the list of devices any more.
    phone.client.sync_stop().unwrap();
    until("the list", || {
        mac.client.sync_devices(None).unwrap().len() == 1
    });
}

#[test]
fn a_folder_has_no_teams_and_a_server_must_be_safe() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let shared = dir.join("shared");
    fs::create_dir(&shared).unwrap();
    let mac = Device::new(dir, "mac");
    mac.client.create_space(mac.space(), "Garden").unwrap();
    let unsafe_one = Carrier::Cloud {
        url: "http://cloud.example.com".into(),
    };
    let e = refused(mac.client.sync_set_up(&unsafe_one, Some("Ada"), None));
    assert!(e.message.contains("https"), "{}", e.message);
    assert_eq!(mac.client.sync_status().unwrap().carriers, []);
    assert_eq!(
        kind(mac.client.team_look("https://example.com/i/x")),
        "team_bad_link"
    );

    let folder = Carrier::Folder { path: shared };
    mac.client.sync_set_up(&folder, None, None).unwrap();
    mac.client.sync_add(mac.space(), None).unwrap();
    until("the first round", || mac.state() == SyncState::UpToDate);
    let team = mac.client.team(mac.space()).unwrap();
    assert_eq!((team.role.as_str(), team.people.len()), ("owner", 1));
    let invite = mac.client.team_invite(mac.space(), "editor", None);
    assert_eq!(kind(invite), "team_no_teams");
    assert_eq!(kind(mac.client.sync_devices(None)), "team_no_teams");
    assert_eq!(kind(mac.client.shared_notes(None)), "team_no_teams");
}

#[test]
fn links_to_a_space_and_its_projects() {
    let Some(program) = program() else { return };
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let server = Server::start(&program, &dir.join("server"));
    let carrier = Carrier::Cloud { url: server.url() };
    let mac = Device::new(dir, "mac");
    mac.client.create_space(mac.space(), "Garden").unwrap();
    let plums = mac.write("Plums").unwrap();
    let make = |title: &str, kind: &str| {
        let node = NewNode::note(title, "Text").with_kind(kind);
        let made = mac.client.create_node(mac.space(), node, &person());
        made.unwrap()
    };
    let orchard = make("Orchard", "project");
    make("Chat with Grace", "chat");
    let part_of = knode_format::link_kinds::PART_OF;
    mac.client
        .link(mac.space(), &plums.id, &orchard.id, part_of, &person())
        .unwrap();
    // Seeing what it would show needs no server.
    let shows = mac.client.preview_space_link(mac.space(), None, false);
    let shows = shows.unwrap();
    assert_eq!(
        (shows.name.as_str(), shows.notes, shows.left_out),
        ("Garden", 2, 1)
    );
    let digest = |everything: bool, project| {
        let shows = mac
            .client
            .preview_space_link(mac.space(), project, everything);
        shows.unwrap().digest
    };
    // Nor does it sync: the link is a copy.
    mac.client.sync_set_up(&carrier, Some("Ada"), None).unwrap();

    let whole = mac
        .client
        .share_space(mac.space(), None, true, &digest(true, None), None, None);
    let whole = whole.unwrap();
    assert_eq!(whole.contents.notes, 3);
    let some = Some(&orchard.id);
    let part = mac
        .client
        .share_space(
            mac.space(),
            some,
            false,
            &digest(false, some),
            Some(3600),
            None,
        )
        .unwrap();
    assert_eq!(
        (part.contents.name.as_str(), part.contents.notes),
        ("Orchard", 2)
    );
    let one = mac.client.share_note(mac.space(), &plums.id, None, None);
    let one = one.unwrap();

    let links = mac.client.shared_notes(None).unwrap();
    let of = |id: &str| links.iter().find(|l| l.id == id).unwrap();
    assert_eq!(of(&whole.made.id).shows, Some(LinkShows::Space));
    assert_eq!(of(&whole.made.id).node, None);
    assert_eq!(of(&part.made.id).shows, Some(LinkShows::Project));
    assert_eq!(of(&part.made.id).title.as_deref(), Some("Orchard"));
    assert_eq!(of(&one.id).shows, Some(LinkShows::Note));
    for link in &links {
        assert_eq!(link.space.as_deref(), Some(mac.space().as_path()));
        assert!(!link.deleted);
    }
    let kept = fs::read_to_string(mac.home.join("sync.json")).unwrap();
    for link in [&whole.made.link, &part.made.link] {
        assert!(!kept.contains(link.split_once('#').unwrap().1));
    }

    let showing = |id: &NodeId| {
        let links = mac.client.links_showing(mac.space(), id).unwrap();
        links.into_iter().map(|l| l.id).collect::<BTreeSet<_>>()
    };
    let all = BTreeSet::from([&whole.made.id, &part.made.id, &one.id].map(String::clone));
    assert_eq!(showing(&plums.id), all);
    let two = BTreeSet::from([&whole.made.id, &part.made.id].map(String::clone));
    assert_eq!(showing(&orchard.id), two);

    // Deleting a note does not end the links that show it, and the list says so.
    mac.client
        .delete_node(mac.space(), &plums.id, &person())
        .unwrap();
    let links = mac.client.shared_notes(None).unwrap();
    let gone: Vec<_> = links.iter().filter(|l| l.deleted).collect();
    assert_eq!(gone.len(), 3);
    assert_eq!(showing(&plums.id), all);
    assert!(
        mac.client
            .share_note(mac.space(), &plums.id, None, None)
            .is_err()
    );

    let left = mac.client.unshare_note(&whole.made.id, None).unwrap();
    assert_eq!(left.len(), 2);
}

/// Erasing a note for good ends the links that show it, also when the server only answers later,
/// and no others. What ended is told until the person takes it off the list.
#[test]
fn erasing_a_note_ends_the_links_that_show_it() {
    let Some(program) = program() else { return };
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let mut server = Server::start(&program, &dir.join("server"));
    let carrier = Carrier::Cloud { url: server.url() };
    let mac = Device::new(dir, "mac");
    mac.client.create_space(mac.space(), "Garden").unwrap();
    let plums = mac.write("Plums").unwrap();
    let figs = mac.write("Figs").unwrap();
    mac.client.sync_set_up(&carrier, Some("Ada"), None).unwrap();
    let shows = mac.client.preview_space_link(mac.space(), None, false);
    let digest = shows.unwrap().digest;
    let whole = mac
        .client
        .share_space(mac.space(), None, false, &digest, None, None)
        .unwrap();
    let share = |id: &NodeId| {
        let made = mac.client.share_note(mac.space(), id, None, None);
        made.unwrap().id
    };
    let (of_plums, of_figs) = (share(&plums.id), share(&figs.id));
    // What the person agreed to is not what there is now.
    mac.write("Pears").unwrap();
    let changed = mac
        .client
        .share_space(mac.space(), None, false, &digest, None, None);
    let changed = changed.unwrap_err().to_string();
    assert!(changed.contains("has changed"), "{changed}");

    server.kill();
    mac.client
        .delete_node(mac.space(), &plums.id, &person())
        .unwrap();
    mac.client.purge(mac.space(), &plums.id, &person()).unwrap();
    assert!(
        mac.client
            .links_showing(mac.space(), &plums.id)
            .unwrap()
            .is_empty()
    );
    let kept = fs::read_to_string(mac.home.join("sync.json")).unwrap();
    assert_eq!(kept.matches("\"ended\": false").count(), 2, "{kept}");
    // The space does not sync, and the links end by themselves all the same.
    server.run();
    until("the links to end", || {
        let kept = fs::read_to_string(mac.home.join("sync.json")).unwrap();
        kept.matches("\"ended\": true").count() == 2
    });
    let links = mac.client.shared_notes(None).unwrap();
    let over = |id: &str| links.iter().find(|l| l.id == id).unwrap().over;
    assert_eq!(over(&whole.made.id), Some(LinkOver::Ended));
    assert_eq!(over(&of_plums), Some(LinkOver::Ended));
    assert_eq!(over(&of_figs), None);
    for id in [&whole.made.id, &of_plums] {
        mac.client.unshare_note(id, None).unwrap();
    }
    let links = mac.client.shared_notes(None).unwrap();
    assert_eq!(links.len(), 1);
    assert!(!links[0].deleted);

    // A space that is not where it was, or another in its place, ends nothing.
    fs::rename(mac.space(), dir.join("elsewhere")).unwrap();
    let links = mac.client.shared_notes(None).unwrap();
    assert!(links[0].deleted && links[0].over.is_none());
}

/// A server, and a Mac with one note that a link shows.
fn with_a_link(program: &Path, dir: &Path) -> (Server, Device, NodeId, String) {
    let server = Server::start(program, &dir.join("server"));
    let mac = Device::new(dir, "mac");
    mac.client.create_space(mac.space(), "Garden").unwrap();
    let note = mac.write("Plums").unwrap().id;
    let carrier = Carrier::Cloud { url: server.url() };
    mac.client.sync_set_up(&carrier, Some("Ada"), None).unwrap();
    let link = mac.share(&note);
    (server, mac, note, link)
}

fn address(server: &Server) -> String {
    let url = server.url().replace("http://", "");
    url.replace("localhost", "127.0.0.1")
}

/// Whether whoever has a link still opens it.
fn opens(server: &Server, link: &str) -> bool {
    use std::io::{Read, Write};
    let host = address(server);
    let mut stream = std::net::TcpStream::connect(&host).unwrap();
    let ask = format!("GET /v1/links/{link} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n");
    stream.write_all(ask.as_bytes()).unwrap();
    let mut answer = Vec::new();
    stream.read_to_end(&mut answer).unwrap();
    let answer = String::from_utf8_lossy(&answer);
    let status = answer.split(' ').nth(1).unwrap().to_owned();
    assert!(["200", "404"].contains(&status.as_str()), "{status}");
    status == "200"
}

/// Something in front of the server that knows no address, until it is dropped.
struct Proxy(
    Arc<std::sync::atomic::AtomicBool>,
    Option<std::thread::JoinHandle<()>>,
    Arc<std::sync::atomic::AtomicUsize>,
);

impl Proxy {
    fn start(server: &Server) -> Proxy {
        use std::io::{Read, Write};
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
        let listener = std::net::TcpListener::bind(address(server)).unwrap();
        listener.set_nonblocking(true).unwrap();
        let (stop, asked) = (
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicUsize::new(0)),
        );
        let (stopped, count) = (stop.clone(), asked.clone());
        let thread = std::thread::spawn(move || {
            while !stopped.load(Ordering::SeqCst) {
                let Ok((mut stream, _)) = listener.accept() else {
                    std::thread::sleep(Duration::from_millis(5));
                    continue;
                };
                stream.set_nonblocking(false).unwrap();
                let _ = stream.read(&mut [0; 8192]);
                let _ = stream.write_all(
                    b"HTTP/1.1 404 Not Found\r\nContent-Length: 18\r\nConnection: close\r\n\r\n\
                      404 page not found",
                );
                count.fetch_add(1, Ordering::SeqCst);
            }
        });
        Proxy(stop, Some(thread), asked)
    }

    fn asked(&self) -> usize {
        self.2.load(std::sync::atomic::Ordering::SeqCst)
    }
}

impl Drop for Proxy {
    fn drop(&mut self) {
        self.0.store(true, std::sync::atomic::Ordering::SeqCst);
        let _ = self.1.take().unwrap().join();
    }
}

#[test]
fn text_that_changed_since_it_was_seen_makes_no_link() {
    let Some(program) = program() else { return };
    let dir = tempfile::tempdir().unwrap();
    let (_server, mac, note, _) = with_a_link(&program, dir.path());
    let seen = mac.client.preview_space_link(mac.space(), None, false);
    let digest = seen.unwrap().digest;
    let secret = NodeUpdate {
        body: Some("What nobody agreed to show".into()),
        ..NodeUpdate::default()
    };
    mac.client
        .update_node(mac.space(), &note, secret, &person())
        .unwrap();
    let made = mac
        .client
        .share_space(mac.space(), None, false, &digest, None, None);
    let refused = made.unwrap_err().to_string();
    assert!(refused.contains("has changed"), "{refused}");
}

/// Only the server says that a link is gone: whatever else answers in its place does not.
#[test]
fn a_link_ends_when_its_server_says_so_and_not_before() {
    let Some(program) = program() else { return };
    let dir = tempfile::tempdir().unwrap();
    let (mut server, mac, note, link) = with_a_link(&program, dir.path());
    server.kill();
    let links = mac.client.shared_notes(None).unwrap();
    assert_eq!(links.len(), 1);
    assert_eq!(links[0].title.as_deref(), Some("Plums"));
    assert!(links[0].unchecked.is_some());

    let proxy = Proxy::start(&server);
    mac.client.purge(mac.space(), &note, &person()).unwrap();
    until("the proxy to be asked", || proxy.asked() > 1);
    let links = mac.client.shared_notes(None).unwrap();
    assert_eq!(links[0].over, Some(LinkOver::Ending));
    assert!(links[0].unchecked.is_some());
    assert!(mac.client.unshare_note(&link, None).is_err());
    assert!(mac.kept().contains("\"ended\": false"), "{}", mac.kept());
    drop(proxy);

    server.run();
    until("the link to end", || mac.kept().contains("\"ended\": true"));
    assert!(!opens(&server, &link));
    assert_eq!(mac.over(), [Some(LinkOver::Ended)]);
}

/// What an earlier version took for ended, and the server still has, is ended for real.
#[test]
fn a_link_written_down_as_ended_that_works_ends() {
    let Some(program) = program() else { return };
    let dir = tempfile::tempdir().unwrap();
    let (mut server, mac, note, link) = with_a_link(&program, dir.path());
    server.kill();
    mac.client.purge(mac.space(), &note, &person()).unwrap();
    let wrong = |home: &Path| {
        let file = home.join("sync.json");
        let text = fs::read_to_string(&file).unwrap();
        assert!(text.contains("\"ended\": false"), "{text}");
        fs::write(&file, text.replace("\"ended\": false", "\"ended\": true")).unwrap();
    };
    let mac = mac.restart(wrong);
    // It does not leave the list while nobody can say that it ended.
    assert!(mac.client.unshare_note(&link, None).is_err());
    assert!(mac.kept().contains(&link));
    server.run();
    assert!(opens(&server, &link));
    assert_eq!(mac.over(), [Some(LinkOver::Ended)]);
    assert!(!opens(&server, &link));
    assert!(mac.client.unshare_note(&link, None).unwrap().is_empty());
}

/// Moving a project keeps its notes, so their links go with them.
#[test]
fn links_follow_the_notes_to_another_space() {
    let Some(program) = program() else { return };
    let dir = tempfile::tempdir().unwrap();
    let (server, mac, figs, of_figs) = with_a_link(&program, dir.path());
    let other = mac.home.join("Work.knode");
    mac.client.create_space(&other, "Work").unwrap();
    let project = NewNode::note("Orchard", "").with_kind("project");
    let project = mac
        .client
        .create_node(mac.space(), project, &person())
        .unwrap()
        .id;
    let pears = mac.write("Pears").unwrap().id;
    let part_of = knode_format::link_kinds::PART_OF;
    for id in [&figs, &pears] {
        mac.client
            .link(mac.space(), id, &project, part_of, &person())
            .unwrap();
    }
    let of_pears = mac.share(&pears);
    mac.client
        .move_project(mac.space(), &project, &other, &person())
        .unwrap();

    let deleted = || {
        let links = mac.client.shared_notes(None).unwrap();
        links
            .into_iter()
            .filter(|l| l.deleted)
            .map(|l| l.id)
            .collect::<Vec<_>>()
    };
    assert!(deleted().is_empty());
    let showing = mac.client.links_showing(&other, &pears).unwrap();
    assert_eq!(showing.len(), 1);
    mac.client.delete_node(&other, &pears, &person()).unwrap();
    assert_eq!(deleted(), std::slice::from_ref(&of_pears));
    mac.client.purge(&other, &figs, &person()).unwrap();
    until("the link to end", || !opens(&server, &of_figs));
    assert!(opens(&server, &of_pears));
}

/// The service that stopped right after erasing a note goes on when it starts.
#[test]
fn a_note_erased_as_the_service_stopped_ends_its_links() {
    let Some(program) = program() else { return };
    let dir = tempfile::tempdir().unwrap();
    let (server, mac, note, link) = with_a_link(&program, dir.path());
    let _mac = mac.restart(|home| {
        let mut space = knode_format::Space::open(home.join("Garden.knode")).unwrap();
        space.purge(&note, &person()).unwrap();
    });
    until("the link to end", || !opens(&server, &link));
}

/// Turning sync off ends what waited to end, and says how many links go on.
#[test]
fn turning_sync_off_says_which_links_go_on() {
    let Some(program) = program() else { return };
    for all in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let (mut server, mac, note, link) = with_a_link(&program, dir.path());
        let other = mac.write("Figs").unwrap().id;
        let goes_on = mac.share(&other);
        let status = mac.client.sync_status().unwrap();
        assert_eq!(status.carriers[0].links, 2);
        server.kill();
        mac.client.purge(mac.space(), &note, &person()).unwrap();
        // One that waits to end works until the server answers.
        assert_eq!(mac.client.sync_status().unwrap().carriers[0].links, 2);
        server.run();
        let left = match all {
            true => mac.client.sync_stop(),
            false => mac.client.sync_remove_carrier(&status.carriers[0].id),
        };
        assert_eq!(left.unwrap().links_left, 1);
        assert!(!opens(&server, &link));
        assert!(opens(&server, &goes_on));
        assert_eq!(mac.client.sync_status().unwrap().links_left, 0);
    }
}

/// The limit of the server is said before anything is added, and a file that does not fit stays
/// on the device while the notes go on.
#[test]
fn the_room_left_on_the_server() {
    let Some(program) = program() else { return };
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let limits = [("KNODE_CLOUD_LIMIT_STORAGE_MB", "1")];
    let server = Server::with(&program, &dir.join("server"), &limits);
    let carrier = Carrier::Cloud { url: server.url() };
    let mac = Device::new(dir, "mac");
    mac.client.create_space(mac.space(), "Garden").unwrap();
    let plums = mac.write("Plums").unwrap();
    assert_eq!(mac.client.cloud_storage(mac.space()).unwrap(), None);
    mac.client.sync_set_up(&carrier, Some("Ada"), None).unwrap();
    mac.client.sync_add(mac.space(), None).unwrap();
    until("the first round", || mac.state() == SyncState::UpToDate);

    let check = |size: u64| -> StorageCheck {
        let params = serde_json::json!({ "space": mac.space(), "size": size });
        let answer = mac.client.call("storage.check", params).unwrap();
        serde_json::from_value(answer).unwrap()
    };
    until("what the server says", || check(1).cloud.is_some());
    assert!(!check(1000).past_cloud);
    let large = check(2_000_000);
    assert!(large.past_cloud && !large.here.warn);

    let attach = |name: &str, size: usize| {
        let mut space = knode_format::Space::open(mac.space()).unwrap();
        let bytes = vec![7u8; size];
        space
            .attach(&plums.id, name, &bytes[..], &person())
            .unwrap();
    };
    attach("small.jpg", 980_000);
    until("almost full", || {
        let cloud = mac.client.cloud_storage(mac.space()).unwrap().unwrap();
        assert_eq!(cloud.server, server.url());
        cloud.almost_full && cloud.counts_for_you && cloud.limit == Some(1024 * 1024)
    });
    assert!(check(200_000).past_cloud, "it knows what it asked last");
    attach("large.jpg", 200_000);
    mac.write("Pears").unwrap();
    until("the note, without the file", || {
        let status = mac.client.sync_status().unwrap();
        let space = &status.spaces[0];
        let says_why = space.refused.iter().any(|why| why.contains("full"));
        space.state == SyncState::Incomplete && space.to_send == 0 && says_why
    });
    let used = mac.client.cloud_storage(mac.space()).unwrap().unwrap().used;
    assert!(used <= 1024 * 1024, "{used}");
}
