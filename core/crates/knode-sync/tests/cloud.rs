//! Sync through the real Knode Cloud server, honest and not:
//! `KNODE_CLOUD_BIN=.../knode-cloud cargo test -p knode-sync --test cloud`.

use std::collections::{BTreeSet, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as BASE64;
use knode_format::{NewNode, NodeId, NodeUpdate, Provenance, Space};
use knode_sync::keys::{Person, SpaceKey};
use knode_sync::links::{LinkScope, link_contents};
use knode_sync::log::{Entry, Log, LogError};
use knode_sync::teams::{InviteLink, Standing};
use knode_sync::{
    Engine, HttpTransport, Report, Role, SyncError, Teams, Transport, TransportError,
};
use serde_json::{Value, json};
use ulid::Ulid;

mod common;
#[path = "common/cloud.rs"]
mod server;
use common::{Dice, act, dump};
use server::{Server, program};

struct Device {
    name: &'static str,
    who: Provenance,
    engine: Engine,
    carrier: HttpTransport,
    space: Option<Space>,
    kept: BTreeSet<NodeId>,
}

struct Somebody(String);

impl Somebody {
    fn new() -> Somebody {
        Somebody(Person::generate().phrase().to_string())
    }

    fn person(&self) -> Person {
        Person::from_phrase(&self.0).unwrap()
    }

    fn account(&self) -> String {
        self.person().account_id()
    }

    fn device(&self, dir: &Path, url: &str, who: &str, name: &'static str) -> Device {
        let id = Ulid::generate().to_string();
        Device {
            name,
            who: Provenance::person(who),
            engine: Engine::new(self.person()).noting_in(dir.join(format!("notes-{name}"))),
            carrier: HttpTransport::new(url, self.person(), &id, name).unwrap(),
            space: None,
            kept: BTreeSet::new(),
        }
    }
}

impl Device {
    fn make(&mut self, dir: &Path, name: &str) -> String {
        let path = dir.join(format!("{}.knode", self.name));
        let mut space = Space::create(path, name).unwrap();
        self.engine.set_up(&mut space, &self.carrier).unwrap();
        let id = space.manifest().id.clone();
        self.space = Some(space);
        id
    }

    fn bring(&mut self, dir: &Path, id: &str) {
        let remote = self.carrier.spaces().unwrap();
        let remote = remote.iter().find(|s| s.id == id).unwrap();
        let name = self.engine.look(remote, &self.carrier).unwrap().name;
        let path = dir.join(format!("{}.knode", self.name));
        let mut space = Space::create_with_id(path, &name, id).unwrap();
        self.engine.set_up(&mut space, &self.carrier).unwrap();
        self.space = Some(space);
    }

    fn space(&mut self) -> &mut Space {
        self.space.as_mut().unwrap()
    }

    fn try_sync(&mut self) -> Result<Report, SyncError> {
        self.engine
            .sync(self.space.as_mut().unwrap(), &self.carrier)
    }

    fn sync(&mut self) -> Report {
        let name = self.name;
        let report = self.try_sync().unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(report.refused, [], "{name}");
        report
    }

    fn act(&mut self, dice: &mut Dice) {
        let space = self.space.as_mut().unwrap();
        act(space, &self.who, &mut self.kept, dice);
    }

    fn write(&mut self, title: &str, body: &str) -> NodeId {
        let who = self.who.clone();
        let made = self.space().create_node(NewNode::note(title, body), &who);
        made.unwrap().id
    }

    fn body(&mut self, id: &NodeId) -> Option<String> {
        self.space().get_node(id).unwrap().map(|n| n.body)
    }

    fn invite(&mut self, role: Role) -> InviteLink {
        let space = self.space.as_mut().unwrap();
        let made = self.engine.invite(space, &self.carrier, role, None);
        InviteLink::parse(&made.unwrap().link).unwrap()
    }

    /// Runs one of the calls that change who is in the space.
    fn team<T>(
        &mut self,
        work: impl FnOnce(&mut Engine, &mut Space, &dyn Transport) -> Result<T, SyncError>,
    ) -> Result<T, SyncError> {
        work(
            &mut self.engine,
            self.space.as_mut().unwrap(),
            &self.carrier,
        )
    }
}

fn code<T: std::fmt::Debug>(done: Result<T, SyncError>) -> String {
    match done {
        Err(SyncError::Team { code, .. }) => code.into(),
        Err(SyncError::Transport(TransportError::Refused { code, .. })) => code,
        other => format!("{other:?}"),
    }
}

/// Rounds until nobody has anything to say, and then everyone has the same.
fn settle(devices: &mut [&mut Device]) {
    for _ in 0..12 {
        let mut quiet = true;
        for device in devices.iter_mut() {
            let report = device.sync();
            quiet &= report.sent + report.received == 0 && !report.team_changed;
            quiet &= report.waiting + report.missing == 0;
        }
        if quiet {
            break;
        }
    }
    let all: Vec<_> = devices
        .iter_mut()
        .map(|d| (d.name, dump(d.space())))
        .collect();
    for (name, other) in &all[1..] {
        for (part, rows) in &all[0].1 {
            assert_eq!(&other[part], rows, "{name}, {part}");
        }
    }
}

fn register(who: &str, device: &Device) {
    device.carrier.register(who, None).unwrap();
}

/// Ada and Grace, an editor, with two devices each.
fn two_people(dir: &Path, url: &str) -> (Somebody, Somebody, [Device; 4], String) {
    let (ada, grace) = (Somebody::new(), Somebody::new());
    let mut mac = ada.device(dir, url, "Ada", "ada-mac");
    let mut phone = ada.device(dir, url, "Ada", "ada-phone");
    let mut laptop = grace.device(dir, url, "Grace", "grace-laptop");
    let mut pad = grace.device(dir, url, "Grace", "grace-pad");
    register("Ada", &mac);
    let id = mac.make(dir, "Garden");
    mac.sync();
    let link = mac.invite(Role::Editor);
    // The code of an invitation opens an account too.
    laptop.carrier.register("Grace", Some(&link.code)).unwrap();
    let invited = laptop
        .engine
        .look_at_invite(&link, &laptop.carrier)
        .unwrap();
    assert_eq!((invited.name.as_str(), invited.role), ("Ada", Role::Editor));
    assert_eq!((&invited.account, &invited.space), (&ada.account(), &id));
    laptop.engine.accept_invite(&link, &laptop.carrier).unwrap();
    let waits = laptop.carrier.spaces().unwrap().remove(0);
    assert!(waits.waiting);
    let look = laptop.engine.look(&waits, &laptop.carrier);
    assert!(matches!(look, Err(SyncError::Log(LogError::Waiting))));
    // Ada does nothing: her link had the proof.
    phone.bring(dir, &id);
    assert!(phone.sync().team_changed);
    laptop.bring(dir, &id);
    pad.bring(dir, &id);
    settle(&mut [&mut mac, &mut phone, &mut laptop, &mut pad]);
    (ada, grace, [mac, phone, laptop, pad], id)
}

fn rounds(seed: u64) -> u64 {
    std::env::var("KNODE_SYNC_SEED").map_or(seed, |s| s.parse().unwrap())
}

#[test]
fn two_people_with_two_devices_each_end_the_same() {
    let Some(program) = program() else { return };
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let mut server = Server::start(&program, &dir.join("server"));
    let (_, grace, mut all, _) = two_people(dir, &server.url());
    let mut dice = Dice(rounds(7));
    for step in 0..60 {
        let who = dice.roll(4);
        // Several changes with no connection, then maybe a round.
        for _ in 0..=dice.roll(4) {
            all[who].act(&mut dice);
        }
        if dice.roll(2) == 0 {
            all[who].sync();
        }
        if step % 25 == 24 {
            server.kill();
            let offline = all[who].try_sync().unwrap_err();
            assert!(offline.is_temporary(), "{offline}");
            all[who].act(&mut dice);
            server.run();
        }
    }
    let [mac, phone, laptop, pad] = &mut all;
    settle(&mut [mac, phone, laptop, pad]);

    // Everything reached a new device too, from a snapshot, with the files.
    laptop
        .engine
        .compact(laptop.space.as_mut().unwrap(), &laptop.carrier)
        .unwrap();
    let note = laptop.write("Map", "North");
    let bytes: Vec<u8> = (0..3_000_000u32).map(|n| (n * 7 % 251) as u8).collect();
    let who = laptop.who.clone();
    let file = laptop
        .space()
        .attach(&note, "map.bin", &bytes[..], &who)
        .unwrap();
    assert_eq!(laptop.sync().blobs_sent, 1);
    let id = laptop.space().manifest().id.clone();
    let mut desk = grace.device(dir, &server.url(), "Grace", "grace-desk");
    desk.bring(dir, &id);
    settle(&mut [mac, phone, laptop, pad, &mut desk]);
    let space = desk.space.as_mut().unwrap();
    assert!(space.read_blob(&file.hash).unwrap().is_none());
    assert!(
        desk.engine
            .fetch_blob(space, &desk.carrier, &file.hash)
            .unwrap()
    );
    assert_eq!(space.read_blob(&file.hash).unwrap().unwrap(), bytes);

    // Who made it is known by the account that signed, with the name each one chose.
    let space = mac.space.as_ref().unwrap();
    let change = space
        .changes_of(&note.to_string(), 5)
        .unwrap()
        .last()
        .unwrap()
        .id;
    let authors = mac.engine.authors(space, &[change]).unwrap();
    assert_eq!(authors, [(change, grace.account(), "Grace".to_owned())]);
}

#[test]
fn roles_removal_leaving_and_passing_it_on() {
    let Some(program) = program() else { return };
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let server = Server::start(&program, &dir.join("server"));
    let (ada, grace, [mut mac, mut phone, mut laptop, mut pad], id) =
        two_people(dir, &server.url());
    let (ada, grace_id) = (ada.account(), grace.account());

    // An editor runs nothing.
    let denied = laptop.team(|e, s, t| e.invite(s, t, Role::Reader, None));
    assert_eq!(code(denied.map(|_| ())), "not_allowed");
    let denied = laptop.team(|e, s, t| e.set_role(s, t, &grace_id, Role::Admin));
    assert_eq!(code(denied), "not_allowed");
    assert_eq!(code(mac.team(|e, s, t| e.leave(s, t))), "last_owner");

    // A reader cannot write, whatever program tries, and gets what the others write.
    let before = laptop.write("Hers", "Before");
    laptop.sync();
    let late = pad.write("Late", "Written before she knew");
    mac.sync();
    mac.team(|e, s, t| e.set_role(s, t, &grace_id, Role::Reader))
        .unwrap();
    laptop.sync();
    assert_eq!(
        laptop
            .engine
            .my_role(laptop.space.as_ref().unwrap())
            .unwrap(),
        Role::Reader
    );
    let who = laptop.who.clone();
    let write = |space: &mut Space| space.create_node(NewNode::note("No", ""), &who);
    assert!(matches!(
        write(laptop.space()),
        Err(knode_format::Error::ReadOnly)
    ));
    let raw = common::raw(laptop.space());
    assert!(raw.execute("DELETE FROM nodes", []).is_err());
    assert!(laptop.space().rename("Mine").is_err());
    let news = mac.write("News", "For everyone");
    mac.sync();
    assert_eq!(laptop.sync().kept_here, 0);
    assert_eq!(laptop.body(&news).unwrap(), "For everyone");
    // What she wrote before she knew stays on her device, and is said.
    assert_eq!(pad.sync().kept_here, 1);
    assert_eq!(mac.body(&late), None);

    // An editor again, it goes out.
    mac.team(|e, s, t| e.set_role(s, t, &grace_id, Role::Editor))
        .unwrap();
    settle(&mut [&mut mac, &mut phone, &mut laptop, &mut pad]);
    assert_eq!(mac.body(&late).unwrap(), "Written before she knew");

    // An admin manages editors and readers, and no more.
    mac.team(|e, s, t| e.set_role(s, t, &grace_id, Role::Admin))
        .unwrap();
    laptop.sync();
    let denied = laptop.team(|e, s, t| e.invite(s, t, Role::Admin, None));
    assert_eq!(code(denied.map(|_| ())), "owners_only");
    let denied = laptop.team(|e, s, t| e.remove_person(s, t, &ada));
    assert_eq!(code(denied), "owners_only");

    // A link with another last part proves nothing: a person has to say yes.
    let hal = Somebody::new();
    let mut hals = hal.device(dir, &server.url(), "Hal", "hal");
    let made = laptop
        .team(|e, s, t| e.invite(s, t, Role::Editor, None))
        .unwrap();
    assert!(!format!("{made:?}").contains(&made.link));
    let open = laptop.team(|e, s, t| e.invites(s, t)).unwrap();
    // The server counts from its own clock, which may be in the next second.
    assert_eq!(open.len(), 1);
    assert_eq!(
        (open[0].id, open[0].role),
        (made.invite.id, made.invite.role)
    );
    assert!((open[0].expires_at - made.invite.expires_at).abs() <= 2);
    let (open, _) = made.link.rsplit_once('.').unwrap();
    assert!(InviteLink::parse(open).is_err());
    let bare = InviteLink::parse(&format!("{open}.{}", "A".repeat(43))).unwrap();
    register("Hal", &hals);
    hals.engine.accept_invite(&bare, &hals.carrier).unwrap();
    for device in [&mut mac, &mut laptop] {
        device.sync();
        let people = device
            .engine
            .people(device.space.as_ref().unwrap())
            .unwrap();
        let waits = people.last().unwrap();
        assert_eq!(
            (waits.standing, waits.name.as_str()),
            (Standing::Waiting, "Hal")
        );
        assert_eq!(
            (waits.role, &waits.account),
            (Some(Role::Editor), &hal.account())
        );
    }
    laptop
        .team(|e, s, t| e.let_in(s, t, &hal.account(), Role::Editor))
        .unwrap();
    hals.bring(dir, &id);
    hals.sync();
    assert_eq!(hals.body(&before).unwrap(), "Before");
    // The link works once.
    let again = pad.engine.look_at_invite(&bare, &pad.carrier);
    assert_eq!(code(again), "no_invitation");

    // Hal is taken out while everyone writes, he too.
    let his = hals.write("His", "In time");
    hals.sync();
    let lost = hals.write("Lost", "Too late");
    mac.write("One", "");
    mac.team(|e, s, t| e.remove_person(s, t, &hal.account()))
        .unwrap();
    let after = mac.write("After", "He cannot read this");
    pad.write("Two", "");
    pad.sync();
    mac.sync();
    assert!(matches!(hals.try_sync(), Err(SyncError::Gone)));
    assert_eq!(
        (hals.body(&after), hals.body(&lost).unwrap()),
        (None, "Too late".into())
    );
    settle(&mut [&mut mac, &mut phone, &mut laptop, &mut pad]);
    assert_eq!(phone.body(&his).unwrap(), "In time");
    assert_eq!(phone.body(&lost), None);

    // Ada passes the space on and leaves. Grace's devices change its key.
    mac.team(|e, s, t| e.pass_ownership(s, t, &grace_id))
        .unwrap();
    laptop.sync();
    assert_eq!(
        laptop
            .engine
            .my_role(laptop.space.as_ref().unwrap())
            .unwrap(),
        Role::Owner
    );
    mac.team(|e, s, t| e.leave(s, t)).unwrap();
    assert!(mac.try_sync().is_err());
    assert!(matches!(phone.try_sync(), Err(SyncError::Gone)));
    assert!(laptop.sync().team_changed);
    settle(&mut [&mut laptop, &mut pad]);
    let people = laptop
        .engine
        .people(laptop.space.as_ref().unwrap())
        .unwrap();
    assert_eq!(people.len(), 1);

    // Back in with another invitation.
    let link = laptop.invite(Role::Reader);
    mac.engine.accept_invite(&link, &mac.carrier).unwrap();
    laptop.sync();
    mac.space().disable_sync().unwrap();
    mac.engine
        .set_up(mac.space.as_mut().unwrap(), &mac.carrier)
        .unwrap();
    let new = laptop.write("New", "Welcome back");
    laptop.sync();
    mac.sync();
    assert_eq!(mac.body(&new).unwrap(), "Welcome back");
}

#[test]
fn a_server_put_back_from_a_backup_gets_everything_again() {
    let Some(program) = program() else { return };
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let mut server = Server::start(&program, &dir.join("server"));
    let (_, grace, [mut mac, mut phone, mut laptop, mut pad], id) = two_people(dir, &server.url());
    let mut dice = Dice(rounds(21));
    let mut some = |device: &mut Device| {
        for _ in 0..12 {
            device.act(&mut dice);
        }
        device.sync();
    };
    some(&mut mac);
    some(&mut laptop);
    let backup = dir.join("backup");
    server.backup(&backup);

    // Later: more content, a file, someone who came and went, and a new key.
    some(&mut laptop);
    let hal = Somebody::new();
    let mut hals = hal.device(dir, &server.url(), "Hal", "hal");
    let link = mac.invite(Role::Editor);
    register("Hal", &hals);
    hals.engine.accept_invite(&link, &hals.carrier).unwrap();
    mac.sync();
    hals.bring(dir, &id);
    let his = hals.write("His", "Only the server had it, and then the others");
    hals.sync();
    mac.sync();
    mac.team(|e, s, t| e.remove_person(s, t, &hal.account()))
        .unwrap();
    some(&mut mac);
    let note = laptop.write("Map", "");
    let who = laptop.who.clone();
    let file = laptop
        .space()
        .attach(&note, "map.txt", &b"North"[..], &who)
        .unwrap();
    laptop.sync();
    settle(&mut [&mut mac, &mut phone, &mut laptop, &mut pad]);

    server.restore(Some(&backup));
    // Someone who only reads the log gives it back as well as its owner.
    let report = pad.sync();
    assert!(report.log_restored);
    phone.write("Meanwhile", "");
    settle(&mut [&mut pad, &mut phone, &mut mac, &mut laptop]);
    let mut desk = grace.device(dir, &server.url(), "Grace", "grace-desk");
    desk.bring(dir, &id);
    settle(&mut [&mut desk, &mut pad, &mut phone, &mut mac, &mut laptop]);
    // Ada may have deleted or changed it by chance since.
    assert_eq!(desk.body(&his), mac.body(&his));
    let space = desk.space.as_mut().unwrap();
    assert!(
        desk.engine
            .fetch_blob(space, &desk.carrier, &file.hash)
            .unwrap()
    );

    // It lost everything. Who made the space brings it back once the accounts are there.
    server.restore(None);
    let unknown = laptop.try_sync().unwrap_err();
    assert!(matches!(
        unknown,
        SyncError::Transport(TransportError::UnknownAccount)
    ));
    register("Ada", &mac);
    register("Grace", &laptop);
    register("Hal", &hals);
    assert!(matches!(laptop.try_sync(), Err(SyncError::Gone)));
    assert!(mac.sync().log_restored);
    settle(&mut [&mut mac, &mut phone, &mut laptop, &mut pad, &mut desk]);
    let mut last = grace.device(dir, &server.url(), "Grace", "grace-last");
    last.bring(dir, &id);
    settle(&mut [&mut last, &mut mac, &mut laptop]);
    assert_eq!(last.body(&his), mac.body(&his));
}

fn on_json(body: &mut Vec<u8>, change: impl FnOnce(&mut Value)) {
    let mut value: Value = serde_json::from_slice(body).unwrap();
    change(&mut value);
    *body = value.to_string().into_bytes();
}

#[test]
fn a_server_that_lies_is_found_out() {
    let Some(program) = program() else { return };
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let (_server, proxy) = Server::behind(&program, &dir.join("server"), &[]);
    let (ada, _, [mut mac, mut phone, mut laptop, mut pad], id) = two_people(dir, &proxy.url());
    let (is_log, is_updates) = (
        format!("/v1/spaces/{id}/log"),
        format!("/v1/spaces/{id}/updates?"),
    );
    let entries = mac.carrier.log(&id, 0).unwrap();
    let eve = Somebody::new();

    // It plants someone, or says that someone waits with an invitation: nobody gets in.
    {
        let (eve, box_key, sign_key) = (
            eve.account(),
            eve.person().box_key(),
            eve.person().sign_key(),
        );
        proxy.lies(move |what, _, body| {
            if what.ends_with("/members") {
                on_json(body, |v| {
                    v.as_array_mut().unwrap().push(json!({
                        "account_id": eve, "name": "Eve", "role": "owner", "status": "active",
                        "sign_key": BASE64.encode(sign_key), "box_key": BASE64.encode(box_key),
                        "epochs": [], "record": BASE64.encode([1; 32]),
                    }));
                });
            }
        });
    }
    mac.team(|e, s, t| e.refresh_people(s, t)).unwrap();
    mac.sync();
    assert_eq!(
        mac.engine
            .people(mac.space.as_ref().unwrap())
            .unwrap()
            .len(),
        2
    );

    // It makes entries of its own, with a key it chose.
    {
        let mut forged = Log::read(&id, &entries[..1]).unwrap();
        let person = eve.person();
        let join = Entry::Join {
            sign_key: person.sign_key(),
            box_key: person.box_key(),
            root: forged.root(),
            invite: [2; 32],
            proof: [1; 32],
        };
        let planted = forged.add(&person, &join).unwrap();
        let (is_log, n) = (is_log.clone(), entries.len());
        proxy.lies(move |what, _, body| {
            if what.contains(&is_log) {
                let planted = BASE64.encode(&planted);
                on_json(body, |v| {
                    v["entries"].as_array_mut().unwrap().push(planted.into());
                    v["n"] = (n + 1).into();
                });
            }
        });
    }
    let found = mac.try_sync().unwrap_err();
    assert!(
        matches!(found, SyncError::Log(LogError::Broken(_))),
        "{found}"
    );
    proxy.is_honest();
    mac.sync();

    // Another space key: it does not match what the log promised.
    {
        let bad = SpaceKey::generate().wrap(&ada.person().box_key()).unwrap();
        proxy.lies(move |what, _, body| {
            if what == "GET /v1/spaces" {
                on_json(body, |v| {
                    v[0]["wrapped_keys"][0]["key"] = BASE64.encode(&bad).into()
                });
            }
        });
        let fresh = ada.device(dir, &proxy.url(), "Ada", "ada-new");
        let remote = fresh.carrier.spaces().unwrap().remove(0);
        let found = fresh.engine.look(&remote, &fresh.carrier).unwrap_err();
        assert!(matches!(found, SyncError::Log(LogError::Key)), "{found}");
    }
    proxy.is_honest();
    // The good one was dropped at the word of the lie, and an owner's device gives it again.
    phone.space().set_sync_value("tended", None).unwrap();
    phone.sync();
    let fresh = ada.device(dir, &proxy.url(), "Ada", "ada-new");
    let remote = fresh.carrier.spaces().unwrap().remove(0);
    fresh.engine.look(&remote, &fresh.carrier).unwrap();

    // It keeps entries of the log back: whoever wrote after them gives it away.
    let hal = Somebody::new();
    let hals = hal.device(dir, &proxy.url(), "Hal", "hal");
    let link = mac.invite(Role::Editor);
    register("Hal", &hals);
    hals.engine.accept_invite(&link, &hals.carrier).unwrap();
    let old = entries.len();
    let is_old = {
        let is_log = is_log.clone();
        move |what: &str, _: &mut u16, body: &mut Vec<u8>| {
            if let Some((_, after)) = what.split_once(&format!("{is_log}?after=")) {
                let after: usize = after.parse().unwrap();
                on_json(body, |v| {
                    let list = v["entries"].as_array_mut().unwrap();
                    list.truncate(old.saturating_sub(after));
                    v["n"] = old.into();
                    v["more"] = false.into();
                });
            }
        }
    };
    mac.sync();
    let secret = mac.write("After Hal", "He is in");
    mac.sync();
    proxy.lies(is_old);
    let report = laptop.try_sync().unwrap();
    assert!(report.refused[0].reason.contains("kept back"), "{report:?}");
    assert_eq!(laptop.body(&secret), None);
    // One that saw the end of it takes it for a server that lost it, and cannot be fooled either.
    assert!(mac.try_sync().is_err());
    proxy.is_honest();
    mac.sync();
    let carrier = &laptop.carrier;
    assert!(
        laptop
            .engine
            .start_over(laptop.space.as_mut().unwrap(), carrier)
            .unwrap()
    );
    laptop.sync();
    assert_eq!(laptop.body(&secret).unwrap(), "He is in");

    // It keeps back an update that a later one builds on.
    laptop.write("First", "");
    laptop.sync();
    laptop.write("Second", "");
    laptop.sync();
    {
        let is_updates = is_updates.clone();
        proxy.lies(move |what, _, body| {
            if what.contains(&is_updates) {
                on_json(body, |v| {
                    let list = v["updates"].as_array_mut().unwrap();
                    if list.len() > 1 {
                        list.remove(list.len() - 2);
                    }
                });
            }
        });
    }
    let report = pad.try_sync().unwrap();
    assert_eq!(report.waiting, 1, "it is not up to date, and says so");

    // It changes a byte, gives an update another author, or another number.
    let victim = mac.write("Whole", "As it was");
    mac.sync();
    for (field, value) in [
        ("ct", json!(BASE64.encode([7; 80]))),
        ("account_id", json!(eve.account())),
        ("seq", json!(999)),
        ("device_id", json!(Ulid::generate().to_string())),
        ("epoch", json!(9)),
    ] {
        let is_updates = is_updates.clone();
        proxy.lies(move |what, _, body| {
            if what.contains(&is_updates) {
                on_json(body, |v| {
                    for update in v["updates"].as_array_mut().unwrap() {
                        update[field] = value.clone();
                    }
                });
            }
        });
        let report = phone.try_sync().unwrap();
        assert!(!report.refused.is_empty(), "{field}");
        assert_eq!(phone.body(&victim), None, "{field}");
        let carrier = &phone.carrier;
        proxy.is_honest();
        phone
            .engine
            .start_over(phone.space.as_mut().unwrap(), carrier)
            .unwrap();
        phone.space().set_sync_value("recheck", Some("1")).unwrap();
        phone.space().set_sync_value("cursor", Some("")).unwrap();
    }
    phone.sync();
    assert_eq!(phone.body(&victim).unwrap(), "As it was");
}

#[test]
fn an_old_log_or_snapshot_and_a_fork_are_refused_or_harmless() {
    let Some(program) = program() else { return };
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let (_server, proxy) = Server::behind(&program, &dir.join("server"), &[]);
    let (_, grace, [mut mac, mut phone, mut laptop, mut pad], id) = two_people(dir, &proxy.url());
    let first = mac.write("First", "1");
    mac.engine
        .compact(mac.space.as_mut().unwrap(), &mac.carrier)
        .unwrap();
    let old = mac.carrier.snapshots(&id).unwrap().remove(0);
    let second = mac.write("Second", "2");
    mac.engine
        .compact(mac.space.as_mut().unwrap(), &mac.carrier)
        .unwrap();

    // An old snapshot only means more updates to read.
    let bytes = old.bytes.clone();
    proxy.lies(move |what, _, body| {
        if what.ends_with("/snapshot") && what.starts_with("GET") {
            body.clone_from(&bytes);
        }
    });
    let mut desk = grace.device(dir, &proxy.url(), "Grace", "grace-desk");
    desk.bring(dir, &id);
    desk.sync();
    assert_eq!(
        (desk.body(&first).unwrap(), desk.body(&second).unwrap()),
        ("1".into(), "2".into())
    );
    // One that nobody in the space signed is not read.
    proxy.lies(|what, _, body| {
        if what.ends_with("/snapshot") && what.starts_with("GET") {
            body[70] ^= 1;
        }
    });
    let mut other = grace.device(dir, &proxy.url(), "Grace", "grace-other");
    other.bring(dir, &id);
    assert!(
        other.try_sync().unwrap().refused[0]
            .reason
            .contains("snapshot")
    );
    assert_eq!(other.body(&second).unwrap(), "2");
    proxy.is_honest();

    // A server that shows each person another end of the log: whoever knows more stops.
    let base = mac.carrier.log(&id, 0).unwrap();
    let mut fork = Log::read(&id, &base).unwrap();
    let person = grace.person();
    let gone = Entry::Remove {
        account: grace.account(),
        last: Vec::new(),
    };
    let forked = fork.add(&person, &gone).unwrap();
    mac.team(|e, s, t| e.set_role(s, t, &grace.account(), Role::Admin))
        .unwrap();
    let n = base.len();
    proxy.lies(move |what, _, body| {
        if what.contains("/log?after=") {
            on_json(body, |v| {
                let after = what.rsplit_once('=').unwrap().1.parse::<usize>().unwrap();
                let list = v["entries"].as_array_mut().unwrap();
                if after <= n && list.len() > n - after {
                    list[n - after] = BASE64.encode(&forked).into();
                }
            });
        }
    });
    let found = mac.try_sync().unwrap_err();
    assert!(
        matches!(found, SyncError::Log(LogError::Changed)),
        "{found}"
    );
    proxy.is_honest();

    // The wrong space behind an invitation.
    let eve = Somebody::new();
    let mut eves = eve.device(dir, &proxy.url(), "Eve", "eve");
    register("Eve", &eves);
    let mut own = a_log_of(&eve, &id);
    let link = mac.invite(Role::Editor);
    let entry = BASE64.encode(own.remove(0));
    proxy.lies(move |what, _, body| {
        if what.contains("/v1/invites/") && what.contains("/log?") {
            on_json(body, |v| v["entries"] = json!([entry]));
        }
    });
    let found = eves.engine.accept_invite(&link, &eves.carrier);
    assert_eq!(code(found), "wrong_space");
    proxy.is_honest();
    eves.engine.accept_invite(&link, &eves.carrier).unwrap();
    settle(&mut [&mut mac, &mut phone, &mut laptop, &mut pad, &mut desk]);
    eves.bring(dir, &id);

    // Neither the root nor the secret of a link ever went to the server.
    let (_, hidden) = {
        let made = mac
            .team(|e, s, t| e.invite(s, t, Role::Reader, None))
            .unwrap();
        let (address, hidden) = made.link.split_once('#').unwrap();
        (address.to_owned(), hidden.to_owned())
    };
    let asked = proxy.asked.lock().unwrap().join("\n");
    assert!(hidden.split('.').all(|part| !asked.contains(part)));
}

fn a_log_of(person: &Somebody, id: &str) -> Vec<Vec<u8>> {
    vec![Log::create(id, &person.person(), &SpaceKey::generate())]
}

#[test]
fn errors_of_the_server_are_told_apart() {
    let Some(program) = program() else { return };
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let limits = [
        ("KNODE_CLOUD_REGISTRATION", "invite"),
        ("KNODE_CLOUD_LIMIT_SPACES", "1"),
        ("KNODE_CLOUD_MAX_BLOB_MB", "1"),
    ];
    let (server, proxy) = Server::behind(&program, &dir.join("server"), &limits);
    let ada = Somebody::new();
    let mut mac = ada.device(dir, &proxy.url(), "Ada", "ada-mac");
    let refused = |e: TransportError| code::<()>(Err(e.into()));
    assert_eq!(mac.carrier.server().unwrap()["registration"], "invite");
    assert_eq!(mac.carrier.spaces(), Err(TransportError::UnknownAccount));
    assert_eq!(
        refused(mac.carrier.register("Ada", None).unwrap_err()),
        "invite_required"
    );
    let made = std::process::Command::new(&program)
        .args(["--data", server.data.to_str().unwrap(), "invite"])
        .output()
        .unwrap();
    let invite = String::from_utf8(made.stdout).unwrap();
    mac.carrier.register("Ada", Some(invite.trim())).unwrap();
    // Coming back needs no invitation.
    mac.carrier.register("Ada", None).unwrap();

    let id = mac.make(dir, "Garden");
    let mut more = Space::create(dir.join("More.knode"), "More").unwrap();
    let limit = mac.engine.set_up(&mut more, &mac.carrier);
    assert_eq!(code(limit), "limit_reached");
    // A file it does not take does not stop the rest.
    let note = mac.write("Map", "");
    let who = mac.who.clone();
    let big = vec![1; 2 * 1024 * 1024];
    mac.space()
        .attach(&note, "big.bin", &big[..], &who)
        .unwrap();
    let small = mac
        .space()
        .attach(&note, "small.bin", &big[..700_000], &who)
        .unwrap();
    let report = mac.sync();
    assert_eq!((report.files_refused.len(), report.blobs_sent), (1, 1));

    // A download that is cut goes on from there.
    let cuts = Arc::new(Mutex::new(0));
    let count = cuts.clone();
    proxy.lies(move |what, _, body| {
        if what.contains("/blobs/") && body.len() > 250_000 {
            *count.lock().unwrap() += 1;
            body.truncate(250_000);
        }
    });
    let mut phone = ada.device(dir, &proxy.url(), "Ada", "ada-phone");
    phone.bring(dir, &id);
    phone.sync();
    let space = phone.space.as_mut().unwrap();
    assert!(
        phone
            .engine
            .fetch_blob(space, &phone.carrier, &small.hash)
            .unwrap()
    );
    assert!(*cuts.lock().unwrap() >= 2);

    // Busy, full, and sent elsewhere.
    for (status, said) in [
        (429, "wait"),
        (503, "wait"),
        (507, "disk_full"),
        (302, "redirected"),
    ] {
        proxy.lies(move |what, answer, body| {
            if what.contains("/updates") {
                *answer = status;
                *body = json!({ "error": { "code": "", "message": "No." } })
                    .to_string()
                    .into();
            }
        });
        let e = mac.try_sync().unwrap_err();
        match said {
            "wait" => {
                assert!(e.is_temporary() && e.wait().is_some(), "{status}: {e}");
            }
            said => assert_eq!(code::<()>(Err(e)), said),
        }
    }
    proxy.is_honest();
    mac.sync();

    // The host is signed: what is said to one server is of no use to another.
    let elsewhere = [("KNODE_CLOUD_PUBLIC_URL", "http://localhost:1")];
    let other = Server::with(&program, &dir.join("other"), &elsewhere);
    let fooled = ada.device(dir, &other.url(), "Ada", "fooled");
    assert_eq!(
        refused(fooled.carrier.register("Ada", None).unwrap_err()),
        "wrong_host"
    );

    // Devices: one for the person, whatever its spaces sync under.
    let devices = mac.carrier.devices().unwrap();
    assert_eq!(devices.len(), 2);
    let phones = devices.iter().find(|d| d.name == "ada-phone").unwrap();
    assert!(!phones.current && !phones.others.is_empty());
    mac.carrier.sign_out(&phones.id).unwrap();
    let out = phone.try_sync().unwrap_err();
    assert!(
        matches!(out, SyncError::Transport(TransportError::SignedOut)),
        "{out}"
    );
    assert_eq!(mac.carrier.devices().unwrap().len(), 1);
    mac.carrier.rename_me("Ada L.").unwrap();
    assert_eq!(mac.carrier.my_name().unwrap(), "Ada L.");
}

#[test]
fn live_events_come_back_after_a_cut() {
    let Some(program) = program() else { return };
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let mut server = Server::start(&program, &dir.join("server"));
    let ada = Somebody::new();
    let mut mac = ada.device(dir, &server.url(), "Ada", "ada-mac");
    let mut phone = ada.device(dir, &server.url(), "Ada", "ada-phone");
    register("Ada", &mac);
    let id = mac.make(dir, "Garden");
    phone.bring(dir, &id);
    let short = Duration::from_millis(300);
    let long = Duration::from_secs(10);
    // The first time, anything may have changed before.
    assert_eq!(phone.carrier.listen(long), Ok(true));
    while phone.carrier.listen(short) == Ok(true) {}
    let note = mac.write("Plan", "Water");
    mac.sync();
    // It came while nobody waited, and is not lost.
    std::thread::sleep(short);
    assert_eq!(phone.carrier.listen(long), Ok(true));
    phone.sync();
    assert_eq!(phone.body(&note).unwrap(), "Water");
    server.kill();
    let cut = phone.carrier.listen(long);
    assert!(
        matches!(cut, Err(TransportError::Unreachable(_))),
        "{cut:?}"
    );
    assert!(phone.carrier.listen(short).is_err());
    server.run();
    assert_eq!(phone.carrier.listen(long), Ok(true));
}

#[test]
fn a_link_shows_one_note_until_it_is_revoked() {
    use aes_gcm::aead::{Aead, KeyInit};
    let Some(program) = program() else { return };
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let (_server, proxy) = Server::behind(&program, &dir.join("server"), &[]);
    let ada = Somebody::new();
    let mut mac = ada.device(dir, &proxy.url(), "Ada", "ada-mac");
    register("Ada", &mac);
    mac.make(dir, "Garden");
    let note = mac.write("Plan", "Water at **noon**");
    let made = mac
        .team(|e, s, t| e.share_note(s, t, &note, Some(3600)))
        .unwrap();
    let (address, key) = made.link.split_once('#').unwrap();
    assert_eq!(address, format!("{}/s/{}", proxy.url(), made.id));
    let ct = fetch(&proxy.url(), &format!("/v1/links/{}", made.id)).unwrap();
    let key = BASE64.decode(key).unwrap();
    let cipher = aes_gcm::Aes256Gcm::new_from_slice(&key).unwrap();
    let plain = cipher.decrypt(ct[..12].into(), &ct[12..]).unwrap();
    let shown: Value = serde_json::from_slice(&plain).unwrap();
    let expected = json!({ "v": 1, "nodes": [{ "title": "Plan", "body": "Water at **noon**" }] });
    assert_eq!(shown, expected);

    let links = mac.carrier.shared().unwrap();
    let ids: HashSet<_> = links.iter().map(|l| l.id.clone()).collect();
    assert_eq!(ids, HashSet::from([made.id.clone()]));
    let lasts = links[0].expires_at.unwrap() - links[0].created_at;
    assert!((3590..=3600).contains(&lasts), "{lasts}");
    mac.carrier.unshare(&made.id).unwrap();
    assert!(fetch(&proxy.url(), &format!("/v1/links/{}", made.id)).is_none());
    assert_eq!(mac.carrier.shared().unwrap(), []);
    let body = NodeUpdate {
        body: Some("Later".into()),
        ..NodeUpdate::default()
    };
    let who = mac.who.clone();
    mac.space().update_node(&note, body, &who).unwrap();
}

fn shown(ct: &[u8], key: &str) -> Value {
    use aes_gcm::aead::{Aead, KeyInit};
    let cipher = aes_gcm::Aes256Gcm::new_from_slice(&BASE64.decode(key).unwrap()).unwrap();
    let plain = cipher.decrypt(ct[..12].into(), &ct[12..]).unwrap();
    serde_json::from_slice(&plain).unwrap()
}

/// What the server has of the link of a space, what the link shows, and what is left after.
#[test]
fn the_link_of_a_space_is_a_copy_the_server_cannot_read() {
    let Some(program) = program() else { return };
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let (server, proxy) = Server::behind(&program, &dir.join("server"), &[]);
    let ada = Somebody::new();
    let mut mac = ada.device(dir, &proxy.url(), "Ada", "ada-mac");
    register("Ada", &mac);
    let id = mac.make(dir, "Garden of plums");
    let scope = LinkScope::default();
    let agreed = |mac: &mut Device| link_contents(mac.space(), &scope).unwrap().digest;
    let none = agreed(&mut mac);
    let nothing = mac.team(|e, s, t| e.share_space(s, t, &scope, &none, None));
    assert_eq!(code(nothing), "nothing_to_share");
    let note = mac.write("Watering", "At **noon**. See [[Purged]]");
    let gone = mac.write("Purged", "a secret nobody should read");
    let who = mac.who.clone();
    mac.space().delete_node(&gone, &who).unwrap();
    // Nobody agreed to these notes.
    let changed = mac.team(|e, s, t| e.share_space(s, t, &scope, &none, None));
    assert_eq!(code(changed), "contents_changed");
    let now = agreed(&mut mac);
    let (made, contents) = mac
        .team(|e, s, t| e.share_space(s, t, &scope, &now, None))
        .unwrap();
    assert_eq!(made.shown, [note]);
    assert_eq!((contents.notes, contents.left_out), (1, 0));
    let (_, key) = made.link.split_once('#').unwrap();

    // The key and the text are nowhere on the server.
    let plain = |bytes: &[u8]| {
        let has = |word: &str| bytes.windows(word.len()).any(|w| w == word.as_bytes());
        [key, "Watering", "noon", "Garden of plums"]
            .into_iter()
            .find(|word| has(word))
            .map(str::to_owned)
    };
    let mut folders = vec![server.data.clone()];
    let mut read = 0;
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
            } else if let Ok(bytes) = std::fs::read(&path) {
                assert_eq!(plain(&bytes), None, "in {}", path.display());
                read += 1;
            }
        }
    }
    assert!(read > 1);

    // What changes later does not show.
    let path = format!("/v1/links/{}", made.id);
    let body = NodeUpdate {
        body: Some("Later".into()),
        ..NodeUpdate::default()
    };
    mac.space().update_node(&note, body, &who).unwrap();
    let ct = fetch(&proxy.url(), &path).unwrap();
    let expected = json!({ "v": 1, "space": "Garden of plums", "nodes": [
        { "title": "Watering", "body": "At **noon**. See [[Purged]]" }
    ] });
    assert_eq!(shown(&ct, key), expected);

    // Nobody but its maker ends it, and then it is gone for everyone.
    let eve = Somebody::new().device(dir, &proxy.url(), "Eve", "eve");
    register("Eve", &eve);
    assert!(eve.carrier.unshare(&made.id).is_err());
    assert_eq!(eve.carrier.shared().unwrap(), []);
    assert!(fetch(&proxy.url(), &path).is_some());
    mac.carrier.unshare(&made.id).unwrap();
    assert!(fetch(&proxy.url(), &path).is_none());

    // Files count for the size of the space on the server, and links for the account.
    let before = mac.carrier.usage(&id).unwrap().unwrap();
    let bytes = vec![7; 300_000];
    mac.space()
        .attach(&note, "map.bin", &bytes[..], &who)
        .unwrap();
    mac.team(|e, s, t| e.sync(s, t)).unwrap();
    let after = mac.carrier.usage(&id).unwrap().unwrap();
    assert!(after.counts_for_you && after.limit.is_none() && !after.is_almost_full());
    assert!(after.space >= before.space + 300_000, "{after:?}");
    assert_eq!((after.space, after.space), (after.yours, after.used));
    assert_eq!(eve.carrier.usage(&id).unwrap(), None);
}

/// What anyone gets, with no account.
fn fetch(url: &str, path: &str) -> Option<Vec<u8>> {
    let mut answer = ureq::get(format!("{url}{path}")).call().ok()?;
    answer.body_mut().read_to_vec().ok()
}

/// Each role says no to someone who waits, deletes the space and deletes their account.
#[test]
fn ways_out_by_each_role() {
    let Some(program) = program() else { return };
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let server = Server::start(&program, &dir.join("server"));
    let url = server.url();
    let (_ada, grace, [mut mac, mut phone, mut laptop, mut pad], id) = two_people(dir, &url);
    let hal = Somebody::new();
    let hals = hal.device(dir, &url, "Hal", "hal-pc");
    register("Hal", &hals);
    let ask_in = |mac: &mut Device| {
        let made = mac.team(|e, s, t| e.invite(s, t, Role::Reader, None));
        let link = made.unwrap().link;
        let (open, _) = link.rsplit_once('.').unwrap();
        let bare = InviteLink::parse(&format!("{open}.{}", "A".repeat(43))).unwrap();
        hals.engine.accept_invite(&bare, &hals.carrier).unwrap();
    };
    let refuse = |d: &mut Device| d.team(|e, s, t| e.refuse(s, t, &hal.account()));
    let set = |mac: &mut Device, role| {
        mac.team(|e, s, t| e.set_role(s, t, &grace.account(), role))
            .unwrap();
    };

    // An editor and a reader do not decide, and an admin and an owner do.
    assert_eq!(code(refuse(&mut mac)), "not_waiting");
    ask_in(&mut mac);
    assert_eq!(code(refuse(&mut laptop)), "not_allowed");
    set(&mut mac, Role::Reader);
    assert_eq!(code(refuse(&mut laptop)), "not_allowed");
    set(&mut mac, Role::Admin);
    let teams = hals.carrier.teams().unwrap();
    assert_eq!(teams.refusals().unwrap(), Vec::<String>::new());
    let epoch = |d: &mut Device| d.team(|e, s, _| e.missing_keys(s)).unwrap().len();
    refuse(&mut laptop).unwrap();
    assert_eq!(teams.refusals().unwrap(), std::slice::from_ref(&id));
    assert!(hals.carrier.spaces().unwrap().is_empty());
    assert_eq!(epoch(&mut laptop), 0);
    ask_in(&mut mac);
    assert_eq!(teams.refusals().unwrap(), Vec::<String>::new());
    refuse(&mut mac).unwrap();
    let grace_in = mac.team(|e, s, t| e.refuse(s, t, &grace.account()));
    assert_eq!(code(grace_in), "not_waiting", "that is for who waits");
    ask_in(&mut mac);
    settle(&mut [&mut mac, &mut phone, &mut laptop, &mut pad]);

    // Only an owner deletes the space, and only with its name.
    for role in [Role::Admin, Role::Editor, Role::Reader] {
        set(&mut mac, role);
        let done = laptop.team(|e, s, t| e.delete_space(s, t, "Garden", false));
        assert_eq!(code(done), "owners_only", "{role:?}");
    }
    let done = mac.team(|e, s, t| e.delete_space(s, t, "garden shed", false));
    assert_eq!(code(done), "wrong_name");

    // Nor does the owner of a space with other people delete their account.
    match mac.engine.delete_account(&mac.carrier, &mut [], false) {
        Err(SyncError::Team { code, message }) => {
            assert_eq!(code, "owns_shared");
            assert!(message.contains("Garden"), "{message}");
        }
        other => panic!("{other:?}"),
    }
    // Grace does: she leaves it, with all she sent, and her own spaces go.
    set(&mut mac, Role::Editor);
    laptop.sync();
    let hers = laptop.write("Hers", "Sent before leaving");
    laptop.sync();
    let path = dir.join("alone.knode");
    let mut alone = Space::create(path, "Alone").unwrap();
    laptop.engine.set_up(&mut alone, &laptop.carrier).unwrap();
    laptop.engine.sync(&mut alone, &laptop.carrier).unwrap();
    // Not while a space of hers is not among those of this device.
    let garden = laptop.space.as_mut().unwrap();
    let missing = laptop
        .engine
        .delete_account(&laptop.carrier, &mut [garden], false);
    match missing {
        Err(SyncError::Team { code, message }) => {
            assert_eq!(code, "spaces_missing");
            assert!(message.contains("Alone"), "{message}");
        }
        other => panic!("{other:?}"),
    }
    for _ in 0..2 {
        // Again, as if the answer had not arrived.
        let garden = laptop.space.as_mut().unwrap();
        laptop
            .engine
            .delete_account(&laptop.carrier, &mut [garden, &mut alone], false)
            .unwrap();
    }
    assert!(matches!(
        pad.try_sync(),
        Err(SyncError::Transport(TransportError::UnknownAccount))
    ));
    mac.sync();
    assert_eq!(mac.body(&hers).unwrap(), "Sent before leaving");
    let people = mac.engine.people(mac.space.as_ref().unwrap()).unwrap();
    assert!(people.iter().all(|p| p.account != grace.account()));

    // Hal still waits, which does not keep Ada from deleting the space.
    mac.team(|e, s, t| e.delete_space(s, t, "Garden", false))
        .unwrap();
    for device in [&mut mac, &mut phone] {
        assert!(matches!(device.try_sync(), Err(SyncError::Deleted)));
    }
    assert!(mac.body(&hers).is_some(), "the copy stays");
    mac.engine
        .delete_account(&mac.carrier, &mut [], false)
        .unwrap();
}

/// Someone invited after a note was erased for good gets nothing of it, and neither does a new
/// device.
#[test]
fn who_comes_in_never_gets_what_was_erased() {
    let Some(program) = program() else { return };
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(&program, &dir.path().join("data"));
    let (ada, eve) = (Somebody::new(), Somebody::new());
    let mut mac = ada.device(dir.path(), &server.url(), "Ada", "ada-mac");
    let mut phone = ada.device(dir.path(), &server.url(), "Ada", "ada-phone");
    let mut laptop = eve.device(dir.path(), &server.url(), "Eve", "eve-laptop");
    register("Ada", &mac);
    let id = mac.make(dir.path(), "Garden");
    let note = mac.write("Salaries", "password hunter2");
    mac.sync();
    mac.space()
        .purge(&note, &Provenance::person("Ada"))
        .unwrap();
    mac.sync();
    let link = mac.invite(Role::Reader);
    laptop.carrier.register("Eve", Some(&link.code)).unwrap();
    laptop.engine.accept_invite(&link, &laptop.carrier).unwrap();
    mac.sync();
    phone.bring(dir.path(), &id);
    laptop.bring(dir.path(), &id);
    for device in [&mut laptop, &mut phone] {
        device.sync();
        assert!(device.space().deleted_nodes(9).unwrap().is_empty());
        assert!(device.space().history(&note).unwrap().is_empty());
    }
    settle(&mut [&mut mac, &mut phone, &mut laptop]);
}

/// What a reader had of a note erased for good is theirs: they erase it, or its days end.
#[test]
fn a_reader_can_erase_their_copy() {
    let Some(program) = program() else { return };
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(&program, &dir.path().join("data"));
    let (_, grace, [mut mac, mut phone, mut laptop, mut pad], _) =
        two_people(dir.path(), &server.url());
    let ada = Provenance::person("Ada");
    let board = NewNode::note("Board", "TEXT");
    let view = mac.space().create_canvas(board, &ada).unwrap();
    let note = view.node_id.unwrap();
    let other = mac.write("Other", "x");
    let at = [knode_format::PositionSpec::at(other, 1.0, 2.0)];
    mac.space().set_positions(&view.id, &at, &ada).unwrap();
    mac.space()
        .attach(&note, "f.txt", &b"FILE"[..], &ada)
        .unwrap();
    settle(&mut [&mut mac, &mut phone, &mut laptop, &mut pad]);
    let who = grace.account();
    mac.team(|e, s, t| e.set_role(s, t, &who, Role::Reader))
        .unwrap();
    settle(&mut [&mut mac, &mut phone, &mut laptop, &mut pad]);
    mac.space().purge(&note, &ada).unwrap();
    settle(&mut [&mut mac, &mut phone, &mut laptop, &mut pad]);
    let copy = laptop.space().deleted_nodes(9).unwrap()[0].id;
    let person = Provenance::person("Grace");
    laptop.space().purge(&copy, &person).unwrap();
    let now = knode_format::Timestamp::now().0;
    for day in 1..=30 {
        let at = knode_format::Timestamp(now + day * 86_400_000);
        pad.space().free_expired(at, &Provenance::system()).unwrap();
    }
    for device in [&mut laptop, &mut pad] {
        assert!(device.space().deleted_nodes(9).unwrap().is_empty());
        // The rest is still only for reading.
        assert!(device.space().delete_node(&other, &person).is_err());
    }
    settle(&mut [&mut mac, &mut phone, &mut laptop, &mut pad]);
}

#[test]
fn a_new_device_asks_for_each_update_once() {
    let Some(program) = program() else { return };
    let dir = tempfile::tempdir().unwrap();
    let (_server, proxy) = Server::behind(&program, &dir.path().join("data"), &[]);
    let ada = Somebody::new();
    let mut mac = ada.device(dir.path(), &proxy.url(), "Ada", "mac");
    register("Ada", &mac);
    let id = mac.make(dir.path(), "Notes");
    let notes: Vec<_> = (0..20)
        .map(|n| mac.write(&format!("Note {n}"), "Some words. "))
        .collect();
    mac.sync();
    let gone = mac.write("Over", "SECRET");
    mac.sync();
    mac.space()
        .delete_node(&gone, &Provenance::person("Ada"))
        .unwrap();
    mac.sync();

    let mut phone = ada.device(dir.path(), &proxy.url(), "Ada", "phone");
    phone.bring(dir.path(), &id);
    proxy.asked.lock().unwrap().clear();
    phone.sync();
    let asked = proxy.asked.lock().unwrap().clone();
    let pulls: Vec<_> = asked.iter().filter(|a| a.contains("/updates?")).collect();
    let once: HashSet<_> = pulls.iter().collect();
    assert_eq!(pulls.len(), once.len(), "{asked:#?}");
    assert_eq!(phone.body(&notes[0]).as_deref(), Some("Some words. "));
    settle(&mut [&mut mac, &mut phone]);

    // What comes later is asked for, not taken from what was read before.
    let later = mac.write("Later", "More words. ");
    mac.sync();
    phone.sync();
    assert!(phone.body(&later).is_some());
    proxy.asked.lock().unwrap().clear();
    phone.sync();
    let idle = proxy.asked.lock().unwrap().clone();
    assert!(idle.len() <= 3, "{idle:#?}");
}

/// A phone that loses the line goes on where it was, and says how far it is.
#[test]
fn a_first_sync_that_is_cut_goes_on() {
    let Some(program) = program() else { return };
    let dir = tempfile::tempdir().unwrap();
    let (_server, proxy) = Server::behind(&program, &dir.path().join("data"), &[]);
    let ada = Somebody::new();
    let mut mac = ada.device(dir.path(), &proxy.url(), "Ada", "mac");
    register("Ada", &mac);
    let id = mac.make(dir.path(), "Notes");
    let mut last = None;
    for n in 0..4u64 {
        let words = (0..90_000u64).map(|i| {
            format!(
                "{:x} ",
                (i + n * 90_000).wrapping_mul(0x9E37_79B9_7F4A_7C15)
            )
        });
        last = Some(mac.write(&format!("Note {n}"), &words.collect::<String>()));
        mac.sync();
    }
    let mut phone = ada.device(dir.path(), &proxy.url(), "Ada", "phone");
    let first = mac.space.take();
    let mut other = Space::create(dir.path().join("other.knode"), "Other").unwrap();
    mac.engine.set_up(&mut other, &mac.carrier).unwrap();
    let other = other.manifest().id.clone();
    mac.space = first;
    phone.bring(dir.path(), &id);
    let pulls = Arc::new(Mutex::new(Vec::new()));
    let seen = pulls.clone();
    proxy
        .packs
        .store(true, std::sync::atomic::Ordering::Relaxed);
    proxy.lies(move |what, _, body| {
        if what.contains("/updates?") {
            let mut seen = seen.lock().unwrap();
            seen.push(what.to_owned());
            if seen.len() == 3 {
                body.truncate(1000);
            }
        }
    });
    phone.carrier.start_counting();
    assert!(phone.try_sync().unwrap_err().is_temporary());
    let (received, expected) = phone.carrier.counted();
    assert!(
        received > 1_000_000 && received < expected,
        "{received} of {expected}"
    );
    // A round of another space in between keeps what came of this one.
    let cut = phone.space.take();
    let path = dir.path().join("phone-other.knode");
    let mut empty = Space::create_with_id(path, "Other", &other).unwrap();
    phone.engine.set_up(&mut empty, &phone.carrier).unwrap();
    phone.engine.sync(&mut empty, &phone.carrier).unwrap();
    phone.space = cut;
    pulls.lock().unwrap().retain(|what| what.contains(&id));
    phone.carrier.start_counting();
    phone.sync();
    let (received, expected) = phone.carrier.counted();
    assert_eq!(received, expected);
    assert!(phone.body(&last.unwrap()).is_some());
    let pulls = pulls.lock().unwrap();
    assert!(pulls.len() > 4, "{pulls:#?}");
    let twice = pulls.len() - pulls.iter().collect::<HashSet<_>>().len();
    assert_eq!(twice, 1, "only the one that was cut: {pulls:#?}");
}

/// How long a new device takes to have the spaces of `KNODE_BENCH_SPACES`, a folder of copies,
/// over a slow line. Run with `cargo test --release -p knode-sync --test cloud first_sync -- \
/// --ignored --nocapture`.
#[test]
#[ignore]
fn how_long_a_first_sync_takes() {
    let Some(program) = program() else { return };
    let Some(from) = std::env::var_os("KNODE_BENCH_SPACES") else {
        println!("SKIPPED: set KNODE_BENCH_SPACES to a folder with copies of spaces");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let (_server, proxy) = Server::behind(&program, &dir.path().join("data"), &[]);
    let ada = Somebody::new();
    let mut mac = ada.device(dir.path(), &proxy.url(), "Ada", "mac");
    register("Ada", &mac);
    let mut all = Vec::new();
    for entry in std::fs::read_dir(from).unwrap() {
        let path = entry.unwrap().path();
        let to = dir.path().join(path.file_name().unwrap());
        common::copy(&path, &to);
        let mut space = Space::open(&to).unwrap();
        space.disable_sync().unwrap();
        mac.engine.set_up(&mut space, &mac.carrier).unwrap();
        mac.space = Some(space);
        let start = std::time::Instant::now();
        let sent = mac.sync().sent;
        println!("sent {sent} updates in {:.2?}", start.elapsed());
        all.push(mac.space().manifest().id.clone());
    }
    let kbits: u64 = std::env::var("KNODE_BENCH_KBITS").map_or(4000, |v| v.parse().unwrap());
    let bytes = Arc::new(Mutex::new((0u64, Duration::ZERO)));
    let seen = bytes.clone();
    proxy
        .packs
        .store(true, std::sync::atomic::Ordering::Relaxed);
    proxy.lies(move |_, _, body| {
        let line = Duration::from_millis(60 + body.len() as u64 * 8 / kbits);
        let mut seen = seen.lock().unwrap();
        *seen = (seen.0 + body.len() as u64, seen.1 + line);
        drop(seen);
        std::thread::sleep(line);
    });
    let mut phone = ada.device(dir.path(), &proxy.url(), "Ada", "phone");
    let start = std::time::Instant::now();
    for id in &all {
        phone.bring(dir.path(), id);
        phone.sync();
        phone.space = None;
        std::fs::remove_dir_all(dir.path().join("phone.knode")).unwrap();
        println!("one more space is here after {:.2?}", start.elapsed());
    }
    let (bytes, line) = *bytes.lock().unwrap();
    println!(
        "{} KB, {line:.2?} of it on the line at {kbits} kbit/s",
        bytes / 1024
    );
}
