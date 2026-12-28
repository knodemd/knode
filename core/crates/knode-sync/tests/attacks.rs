//! What a dishonest server, a dishonest member or both together try, against the real server:
//! `KNODE_CLOUD_BIN=.../knode-cloud cargo test -p knode-sync --test attacks`.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as BASE64;
use knode_format::replica::{Entity, Group, MAX_CLOCK, Op, Outgoing, Replica, Update, Who};
use knode_format::{NewNode, NodeId, NodeUpdate, Provenance, Space, Timestamp, setting_keys};
use knode_sync::keys::{
    Header, InviteRecord, Person, SpaceKey, SpaceKeys, account_code, invite_id, invite_proof,
};
use knode_sync::log::{Entry, Log, LogError, Position};
use knode_sync::teams::{InviteLink, Standing};
use knode_sync::{
    Engine, HttpTransport, Report, Role, SealedSnapshot, SyncError, Teams, Transport,
    TransportError,
};
use ulid::Ulid;

mod common;
#[allow(dead_code)]
#[path = "common/cloud.rs"]
mod server;
use common::dump;
use server::{Proxy, Server, program};

struct Device {
    name: &'static str,
    who: Provenance,
    engine: Engine,
    carrier: HttpTransport,
    space: Option<Space>,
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
        work: impl FnOnce(&Engine, &mut Space, &dyn Transport) -> Result<T, SyncError>,
    ) -> Result<T, SyncError> {
        work(&self.engine, self.space.as_mut().unwrap(), &self.carrier)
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

fn db(server: &Server) -> rusqlite::Connection {
    let conn = rusqlite::Connection::open(server.data.join("knode-cloud.db")).unwrap();
    conn.busy_timeout(Duration::from_secs(10)).unwrap();
    conn
}

const FAR: i64 = 4_102_444_800;

/// An invitation the server puts there, with any record.
fn plant(server: &Server, space: &str, code: &str, role: &str, by: &str, record: &[u8]) {
    db(server)
        .execute(
            "INSERT OR REPLACE INTO space_invites VALUES (?1, ?2, ?3, ?4, ?5, NULL, ?6)",
            rusqlite::params![invite_id(code), space, role, by, FAR, record],
        )
        .unwrap();
}

/// The record the server has for an invitation.
fn record_of(server: &Server, code: &str) -> Vec<u8> {
    let query = "SELECT record FROM space_invites WHERE invite_id = ?1";
    let id = invite_id(code);
    db(server).query_row(query, [id], |row| row.get(0)).unwrap()
}

/// Accepts an invitation with a secret of the guest's choice.
fn join(who: &Person, id: &str, code: &str, carrier: &HttpTransport, secret: [u8; 32]) {
    let mut log = Log::read(id, carrier.invitation_log(code).unwrap()).unwrap();
    let entry = Entry::Join {
        sign_key: who.sign_key(),
        box_key: who.box_key(),
        root: log.root(),
        invite: invite_id(code),
        proof: invite_proof(&secret, &who.account_id(), &who.box_key()),
    };
    let entry = log.add(who, &entry).unwrap();
    carrier.accept(code, &entry).unwrap();
}

impl Device {
    /// How this device sees someone: whether they are in, and as what.
    fn sees(&self, who: &Somebody) -> Option<(Standing, Option<Role>)> {
        let people = self.engine.people(self.space.as_ref().unwrap()).unwrap();
        let found = people.iter().find(|p| p.account == who.account())?;
        Some((found.standing, found.role))
    }

    fn waits(&self, who: &Somebody) -> bool {
        matches!(self.sees(who), Some((Standing::Waiting, _)))
    }

    fn new_invite(&mut self, role: Role, lasts: Option<i64>) -> InviteLink {
        let made = self.team(|e, s, t| e.invite(s, t, role, lasts)).unwrap();
        InviteLink::parse(&made.link).unwrap()
    }

    fn accept(&self, link: &InviteLink) {
        self.engine.accept_invite(link, &self.carrier).unwrap();
    }
}

/// Mallory, with an account and a device.
fn mallory(dir: &Path, url: &str, name: &'static str) -> (Somebody, Device) {
    let who = Somebody::new();
    let device = who.device(dir, url, "Mallory", name);
    register("Mallory", &device);
    (who, device)
}

/// The key of the space is no way to make an invitation: a reader who runs the server gets nobody
/// in, whatever they put in the place of the record.
#[test]
fn a_reader_with_the_server_makes_nobody_admin() {
    let Some(program) = program() else { return };
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let server = Server::start(&program, &dir.join("server"));
    let (ada, grace, [mut mac, ..], id) = two_people(dir, &server.url());
    let g = grace.account();
    mac.team(|e, s, t| e.set_role(s, t, &g, Role::Reader))
        .unwrap();
    // What another invitation of hers has does not serve for this one either.
    let other = mac.new_invite(Role::Admin, None);
    let hers = InviteRecord::new("admin", 0, FAR, 1);
    let secret = hers.secret;
    let records = [
        b"made up".to_vec(),
        record_of(&server, &other.code),
        grace.person().seal_invite(&id, &invite_id("three"), &hers),
    ];
    for (code, record) in ["one", "two", "three"].into_iter().zip(records) {
        plant(&server, &id, code, "admin", &ada.account(), &record);
        let (evil, device) = mallory(dir, &server.url(), code);
        join(&evil.person(), &id, code, &device.carrier, secret);
        mac.sync();
        assert!(mac.waits(&evil), "{code}: {:?}", mac.sees(&evil));
    }
}

/// A cancelled invitation, put back by the server, and one that is over.
#[test]
fn an_invitation_that_is_cancelled_or_over_lets_nobody_in() {
    let Some(program) = program() else { return };
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let server = Server::start(&program, &dir.join("server"));
    let (ada, _grace, [mut mac, mut phone, ..], id) = two_people(dir, &server.url());
    let link = mac.new_invite(Role::Admin, None);
    let record = record_of(&server, &link.code);
    mac.team(|e, s, t| e.cancel_invite(s, t, &link.id()))
        .unwrap();
    // Twice is fine: it is about never letting anyone in with it.
    mac.team(|e, s, t| e.cancel_invite(s, t, &link.id()))
        .unwrap();
    plant(&server, &id, &link.code, "admin", &ada.account(), &record);
    let (evil, device) = mallory(dir, &server.url(), "mallory");
    device.accept(&link);
    mac.sync();
    assert!(mac.waits(&evil));

    // The end is the one of the record, not of the server.
    let link = mac.new_invite(Role::Editor, Some(60));
    let old = InviteRecord::new("editor", 1, 2, 1);
    let secret = old.secret;
    let old = ada.person().seal_invite(&id, &invite_id("old"), &old);
    plant(&server, &id, "old", "editor", &ada.account(), &old);
    let (late, device) = mallory(dir, &server.url(), "late");
    join(&late.person(), &id, "old", &device.carrier, secret);
    // And one from a clock that is ahead of this one is not good yet.
    let soon = InviteRecord::new("editor", FAR - 9, FAR, 1);
    let secret = soon.secret;
    let soon = ada.person().seal_invite(&id, &invite_id("soon"), &soon);
    plant(&server, &id, "soon", "editor", &ada.account(), &soon);
    let (early, device) = mallory(dir, &server.url(), "early");
    join(&early.person(), &id, "soon", &device.carrier, secret);
    for device in [&mut phone, &mut mac] {
        device.sync();
        assert!(device.waits(&late) && device.waits(&early));
    }
    // A person still can, and never as owner.
    let account = late.account();
    let owner = mac.team(|e, s, t| e.let_in(s, t, &account, Role::Owner));
    assert_eq!(code(owner), "bad_role");
    mac.team(|e, s, t| e.let_in(s, t, &account, Role::Reader))
        .unwrap();
    assert_eq!(
        mac.sees(&late),
        Some((Standing::Active, Some(Role::Reader)))
    );
    // The one that is still open works.
    let (kay, device) = mallory(dir, &server.url(), "kay");
    device.accept(&link);
    phone.sync();
    assert_eq!(
        phone.sees(&kay),
        Some((Standing::Active, Some(Role::Editor)))
    );
}

/// The role is the one of the record. A link works for one person and once.
#[test]
fn an_invitation_is_for_one_person_once_and_for_its_role() {
    let Some(program) = program() else { return };
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let server = Server::start(&program, &dir.join("server"));
    let (ada, _grace, [mut mac, mut phone, ..], id) = two_people(dir, &server.url());
    let link = mac.new_invite(Role::Reader, None);
    let record = record_of(&server, &link.code);
    // The server says admin.
    plant(&server, &id, &link.code, "admin", &ada.account(), &record);
    let (first, device) = mallory(dir, &server.url(), "first");
    device.accept(&link);
    mac.sync();
    assert_eq!(
        mac.sees(&first),
        Some((Standing::Active, Some(Role::Reader)))
    );
    // Someone else with the same link, and the same person after they were taken out.
    plant(&server, &id, &link.code, "reader", &ada.account(), &record);
    let (second, other) = mallory(dir, &server.url(), "second");
    other.accept(&link);
    let account = first.account();
    mac.team(|e, s, t| e.remove_person(s, t, &account)).unwrap();
    plant(&server, &id, &link.code, "reader", &ada.account(), &record);
    device.accept(&link);
    for device in [&mut mac, &mut phone] {
        device.sync();
        assert!(device.waits(&first) && device.waits(&second));
    }
    // Two at once with one link: a person decides.
    let link = mac.new_invite(Role::Editor, None);
    let record = record_of(&server, &link.code);
    let (third, device) = mallory(dir, &server.url(), "third");
    device.accept(&link);
    plant(&server, &id, &link.code, "editor", &ada.account(), &record);
    let (fourth, device) = mallory(dir, &server.url(), "fourth");
    device.accept(&link);
    mac.sync();
    assert!(mac.waits(&third) && mac.waits(&fourth));
}

/// The invitations of someone who stopped being admin, or owner, end with that, also when they are
/// one again. Those of one owner are nothing to the devices of another.
#[test]
fn an_invitation_ends_with_the_role_of_who_made_it() {
    let Some(program) = program() else { return };
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let server = Server::start(&program, &dir.join("server"));
    let (_ada, grace, [mut mac, _, mut laptop, _], id) = two_people(dir, &server.url());
    let g = grace.account();
    let role = |mac: &mut Device, role| {
        mac.team(|e, s, t| e.set_role(s, t, &g, role)).unwrap();
    };
    role(&mut mac, Role::Owner);
    laptop.sync();
    let admin = laptop.new_invite(Role::Admin, None);
    let editor = laptop.new_invite(Role::Editor, None);
    let kept = [&admin, &editor].map(|link| record_of(&server, &link.code));
    // An owner, then an admin: only the one for an editor stays good.
    role(&mut mac, Role::Admin);
    plant(&server, &id, &admin.code, "admin", &g, &kept[0]);
    let (one, device) = mallory(dir, &server.url(), "one");
    device.accept(&admin);
    let (two, device) = mallory(dir, &server.url(), "two");
    device.accept(&editor);
    mac.sync();
    assert!(mac.waits(&one) && mac.waits(&two), "they are not Ada's");
    laptop.sync();
    assert!(laptop.waits(&one));
    assert_eq!(
        laptop.sees(&two),
        Some((Standing::Active, Some(Role::Editor)))
    );
    // An editor for a moment.
    let link = laptop.new_invite(Role::Reader, None);
    let record = record_of(&server, &link.code);
    role(&mut mac, Role::Editor);
    role(&mut mac, Role::Owner);
    plant(&server, &id, &link.code, "reader", &g, &record);
    let (three, device) = mallory(dir, &server.url(), "three");
    device.accept(&link);
    laptop.sync();
    assert!(laptop.waits(&one) && laptop.waits(&three));
}

/// An admin, with an honest server, makes an epoch whose key nobody has. It stops nobody from
/// reading what was there, and an owner takes the admin out and goes on.
#[test]
fn an_admin_locks_nobody_out() {
    let Some(program) = program() else { return };
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let server = Server::start(&program, &dir.join("server"));
    let (ada, grace, [mut mac, mut phone, laptop, _pad], id) = two_people(dir, &server.url());
    let g = grace.account();
    mac.team(|e, s, t| e.set_role(s, t, &g, Role::Admin))
        .unwrap();
    let before = mac.write("Before", "x");
    mac.sync();
    let mut log = Log::read(&id, laptop.carrier.log(&id, 0).unwrap()).unwrap();
    let after = log.head().n;
    let commit = [7; 32];
    let epoch = Entry::Epoch { epoch: 2, commit };
    let entry = log.add(&grace.person(), &epoch).unwrap();
    let junk = |who: &Somebody| knode_sync::SealedKey {
        account: who.account(),
        epoch: 2,
        key: SpaceKey::generate().wrap(&who.person().box_key()).unwrap(),
    };
    laptop
        .carrier
        .append_log(&id, after, &[entry], &[junk(&ada), junk(&grace)])
        .unwrap();
    // What was there arrives. What is new waits here, and it says why.
    let blamed = |report: &Report| {
        let missing = &report.keys_missing;
        assert_eq!(missing.len(), 1);
        assert_eq!((missing[0].epoch, &missing[0].made_by), (2, &g));
    };
    let report = phone.sync();
    blamed(&report);
    assert!(phone.body(&before).is_some());
    let here = phone.write("Written meanwhile", "y");
    let report = phone.sync();
    assert_eq!((report.sent, report.kept_here > 0), (0, true));
    blamed(&mac.sync());
    let mut fresh = ada.device(dir, &server.url(), "Ada", "ada-new");
    fresh.bring(dir, &id);
    blamed(&fresh.sync());
    assert!(fresh.body(&before).is_some());
    // Each of these mends it: a demotion does, and so would a removal or a new key.
    mac.team(|e, s, t| e.set_role(s, t, &g, Role::Reader))
        .unwrap();
    settle(&mut [&mut mac, &mut phone, &mut fresh]);
    assert!(mac.body(&here).is_some() && fresh.body(&here).is_some());
    assert!(mac.sync().keys_missing.iter().all(|key| key.epoch == 2));
    mac.team(|e, s, t| e.remove_person(s, t, &g)).unwrap();
    mac.team(|e, s, t| e.change_key(s, t)).unwrap();
    let last = mac.write("After", "z");
    settle(&mut [&mut mac, &mut phone, &mut fresh]);
    assert!(phone.body(&last).is_some());
}

/// A server that keeps a key back holds back only what is locked with it, and nothing goes out
/// under an older key, which someone who was taken out has.
#[test]
fn a_key_that_comes_late_brings_what_waited_for_it() {
    let Some(program) = program() else { return };
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let server = Server::start(&program, &dir.join("server"));
    let (ada, grace, [mut mac, mut phone, ..], _) = two_people(dir, &server.url());
    let g = grace.account();
    mac.team(|e, s, t| e.remove_person(s, t, &g)).unwrap();
    let secret = mac.write("After Grace", "not for her");
    mac.sync();
    let conn = db(&server);
    let kept: Vec<u8> = conn
        .query_row(
            "DELETE FROM wrapped_keys WHERE account_id = ?1 AND epoch = 2 RETURNING key",
            [ada.account()],
            |row| row.get(0),
        )
        .unwrap();
    let mine = phone.write("From the phone", "not for her either");
    let report = phone.try_sync().unwrap();
    assert_eq!((report.sent, report.keys_missing.len()), (0, 1));
    assert!(phone.body(&secret).is_none());
    let old: i64 = conn
        .query_row("SELECT count(*) FROM updates", [], |row| row.get(0))
        .unwrap();
    conn.execute(
        "INSERT INTO wrapped_keys SELECT space_id, ?1, 2, ?2 FROM spaces",
        rusqlite::params![ada.account(), kept],
    )
    .unwrap();
    settle(&mut [&mut phone, &mut mac]);
    assert!(phone.body(&secret).is_some() && mac.body(&mine).is_some());
    let query = "SELECT count(*) FROM updates WHERE epoch < 2 AND position > ?1";
    let leaked: i64 = conn.query_row(query, [old], |row| row.get(0)).unwrap();
    assert_eq!(leaked, 0);
}

/// Someone removed, or who may only read now, writes with the help of the server as if it had
/// been before.
#[test]
fn whoever_was_taken_out_writes_no_more() {
    let Some(program) = program() else { return };
    for removed in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        let server = Server::start(&program, &dir.join("server"));
        let (ada, grace, [mut mac, _, mut laptop, _], id) = two_people(dir, &server.url());
        let g = grace.account();
        // The last thing she sent, that this device has not seen, counts.
        let last = laptop.write("In time", "before");
        laptop.sync();
        mac.team(|e, s, t| match removed {
            true => e.remove_person(s, t, &g),
            false => e.set_role(s, t, &g, Role::Reader),
        })
        .unwrap();
        mac.sync();
        assert!(mac.body(&last).is_some());
        let note = laptop.write("After", "written by someone who may not");
        let Device { engine, space, .. } = &mut laptop;
        engine.capture(space.as_mut().unwrap()).unwrap();
        let device = laptop.space().sync_device().unwrap().unwrap();
        let device = device.split_once('.').unwrap().1.to_owned();
        let conn = db(&server);
        for u in laptop.space().sync_outbox(100).unwrap() {
            let at: i64 = conn
                .query_row("SELECT position FROM spaces", [], |r| r.get(0))
                .unwrap();
            conn.execute(
                "INSERT INTO updates VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
                rusqlite::params![
                    id,
                    at + 1,
                    g,
                    device,
                    u.seq as i64,
                    u.epoch,
                    u.ct,
                    u.signature
                ],
            )
            .unwrap();
            conn.execute("UPDATE spaces SET position = ?1", [at + 1])
                .unwrap();
        }
        let report = mac.try_sync().unwrap();
        assert!(!report.refused.is_empty());
        assert!(mac.body(&note).is_none());
        let mut fresh = ada.device(dir, &server.url(), "Ada", "ada-new");
        fresh.bring(dir, &id);
        fresh.try_sync().unwrap();
        assert!(fresh.body(&note).is_none() && fresh.body(&last).is_some());
    }
}

/// Someone who was out for a while, with a device that saw none of it, sends what they wrote.
#[test]
fn back_in_nothing_written_meanwhile_is_lost() {
    let Some(program) = program() else { return };
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let server = Server::start(&program, &dir.join("server"));
    let (_ada, grace, [mut mac, _, mut laptop, _], _) = two_people(dir, &server.url());
    let g = grace.account();
    let note = laptop.write("Offline", "while she was a reader");
    let Device { engine, space, .. } = &mut laptop;
    engine.capture(space.as_mut().unwrap()).unwrap();
    for role in [Role::Reader, Role::Editor] {
        mac.team(|e, s, t| e.set_role(s, t, &g, role)).unwrap();
    }
    settle(&mut [&mut laptop, &mut mac]);
    assert!(mac.body(&note).is_some());
}

/// What a space or a person is called is shown as it is safe to, and a new name for someone known
/// is told.
#[test]
fn names_are_plain_and_a_changed_one_is_told() {
    let Some(program) = program() else { return };
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let server = Server::start(&program, &dir.join("server"));
    let (ada, grace, [mut mac, ..], _) = two_people(dir, &server.url());
    let conn = db(&server);
    let rename = |who: &Somebody, name: &str| {
        let who = rusqlite::params![name, who.account()];
        let set = "UPDATE accounts SET name = ?1 WHERE account_id = ?2";
        conn.execute(set, who).unwrap();
    };
    rename(&ada, "Grace\u{1b}[2J");
    rename(&grace, "Ada");
    mac.team(|e, s, t| e.refresh_people(s, t)).unwrap();
    let people = mac.engine.people(mac.space.as_ref().unwrap()).unwrap();
    for (who, name, before) in [(&ada, "Grace[2J", "Ada"), (&grace, "Ada", "Grace")] {
        let found = people.iter().find(|p| p.account == who.account()).unwrap();
        assert_eq!(found.name, name);
        assert_eq!(found.known_as.as_deref(), Some(before));
        assert_eq!(found.code, account_code(&who.account()));
    }
}

/// What an owner deletes on the server does not come back with the device that made it.
#[test]
fn a_deleted_space_stays_deleted() {
    let Some(program) = program() else { return };
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let server = Server::start(&program, &dir.join("server"));
    let ada = Somebody::new();
    let mut mac = ada.device(dir, &server.url(), "Ada", "ada-mac");
    register("Ada", &mac);
    let id = mac.make(dir, "Garden");
    mac.sync();
    let conn = db(&server);
    conn.pragma_update(None, "foreign_keys", true).unwrap();
    conn.execute("DELETE FROM spaces", []).unwrap();
    conn.execute("INSERT INTO deleted_spaces VALUES (?1, 0)", [&id])
        .unwrap();
    assert!(matches!(mac.try_sync(), Err(SyncError::Deleted)));
}

fn raw(device: &mut Device) -> rusqlite::Connection {
    rusqlite::Connection::open(device.space().path().join("knode.db")).unwrap()
}

/// Sends the state of a device as its snapshot, whatever it says, as a changed program would.
fn send_snapshot(device: &mut Device, who: &Person, id: &str) {
    let update = device.space().sync_snapshot().unwrap();
    let cursor = device.space().sync_value("cursor").unwrap().unwrap();
    let ours = device.space().sync_device().unwrap().unwrap();
    let kept = device.space().sync_value("keys").unwrap().unwrap();
    let kept: Vec<(u32, String)> = serde_json::from_str(&kept).unwrap();
    let mut keys = SpaceKeys::default();
    for (epoch, key) in &kept {
        let key = who.unwrap(&BASE64.decode(key).unwrap()).unwrap();
        keys.insert(*epoch, key);
    }
    let log = Log::read(id, device.carrier.log(id, 0).unwrap()).unwrap();
    let mut plain = (cursor.len() as u32).to_be_bytes().to_vec();
    plain.extend_from_slice(cursor.as_bytes());
    plain.extend_from_slice(&update.encode().unwrap());
    let plain = log.head().before(&plain);
    let sealed = SealedSnapshot {
        account: who.account_id(),
        cursor,
        bytes: keys.seal_snapshot(id, who, &plain).unwrap(),
    };
    let (_, ours) = ours.split_once('.').unwrap();
    device
        .carrier
        .put_snapshot(id, ours, log.epoch(), &sealed)
        .unwrap();
}

/// An editor puts a purge in a snapshot, with a value or without: nobody takes it.
#[test]
fn an_editor_erases_nothing_with_a_snapshot() {
    let Some(program) = program() else { return };
    for value in [Some(r#"[true,1,["person","Grace","",""]]"#), None] {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(&program, &dir.path().join("data"));
        let (_ada, grace, devices, id) = two_people(dir.path(), &server.url());
        let [mut mac, mut phone, mut laptop, _pad] = devices;
        let note = mac.write("Plan", "EVERY WORD OF ADA");
        settle(&mut [&mut mac, &mut phone, &mut laptop]);
        let by = Provenance::person("Grace");
        assert!(laptop.space().purge(&note, &by).is_err());
        let conn = raw(&mut laptop);
        // It says it covers an update nobody has, so that the others read it.
        let fake = format!("{}.{}", grace.account(), Ulid::generate());
        conn.execute(
            "INSERT INTO sync_devices (device, applied) VALUES (?1, 1)",
            [&fake],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO sync_fields (entity, id, field, value, clock, device)
             SELECT 'node', ?1, 'purged', ?2, 9, id FROM sync_devices WHERE device = ?3",
            rusqlite::params![note.to_string(), value, fake],
        )
        .unwrap();
        drop(conn);
        for device in [&mut mac, &mut phone] {
            send_snapshot(&mut laptop, &grace.person(), &id);
            let Device {
                engine,
                carrier,
                space,
                ..
            } = device;
            engine.compact(space.as_mut().unwrap(), carrier).unwrap();
            assert_eq!(device.body(&note).as_deref(), Some("EVERY WORD OF ADA"));
            assert!(device.space().sync_kept().unwrap().is_empty());
        }
    }
}

/// An editor says in a snapshot that it has updates of Ada that do not exist yet: they are not
/// taken for known when they come.
#[test]
fn a_snapshot_of_updates_to_come_hides_nothing() {
    let Some(program) = program() else { return };
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(&program, &dir.path().join("data"));
    let (_ada, _grace, devices, _id) = two_people(dir.path(), &server.url());
    let [mut mac, mut phone, mut laptop, _pad] = devices;
    let theirs = phone.space().sync_device().unwrap().unwrap();
    raw(&mut laptop)
        .execute(
            "UPDATE sync_devices SET applied = applied + 50 WHERE device = ?1",
            [&theirs],
        )
        .unwrap();
    for device in [&mut laptop, &mut mac] {
        let Device {
            engine,
            carrier,
            space,
            ..
        } = device;
        let _ = engine.compact(space.as_mut().unwrap(), carrier);
    }
    let note = phone.write("New", "WRITTEN AFTER");
    phone.sync();
    mac.sync();
    assert_eq!(mac.body(&note).as_deref(), Some("WRITTEN AFTER"));
}

/// An editor may not erase for good from the moment the space syncs, before the first round too.
#[test]
fn an_editor_erases_nothing_right_after_sync_starts() {
    let Some(program) = program() else { return };
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(&program, &dir.path().join("data"));
    let (_ada, _grace, devices, _id) = two_people(dir.path(), &server.url());
    let [mut mac, _phone, mut laptop, _pad] = devices;
    let note = mac.write("Plan", "EVERY WORD OF ADA");
    mac.sync();
    laptop.sync();
    laptop.space().disable_sync().unwrap();
    let Device {
        engine,
        carrier,
        space,
        ..
    } = &mut laptop;
    engine.set_up(space.as_mut().unwrap(), carrier).unwrap();
    let grace = Provenance::person("Grace");
    assert!(laptop.space().purge(&note, &grace).is_err());
}

/// A server and [`two_people`], for what a member with a changed program tries: everything they
/// send is signed as it should be.
struct Garden {
    dir: tempfile::TempDir,
    server: Server,
    proxy: Proxy,
    ada: Somebody,
    grace: Somebody,
    id: String,
}

fn garden() -> Option<(Garden, [Device; 4])> {
    let program = program()?;
    let dir = tempfile::tempdir().unwrap();
    let (server, proxy) = Server::behind(&program, &dir.path().join("server"), &[]);
    let (ada, grace, devices, id) = two_people(dir.path(), &proxy.url());
    let garden = Garden {
        dir,
        server,
        proxy,
        ada,
        grace,
        id,
    };
    Some((garden, devices))
}

fn device_of(device: &mut Device) -> String {
    device.space().sync_device().unwrap().unwrap()
}

fn by(name: &str) -> Who {
    Who("person".into(), name.into(), String::new(), String::new())
}

fn held(value: serde_json::Value) -> Option<String> {
    held_at(value, 1)
}

fn held_at(value: serde_json::Value, at: i64) -> Option<String> {
    Some(serde_json::json!([value, at, by("Grace")]).to_string())
}

/// A clock a little ahead, so what is written with it wins.
fn soon() -> u64 {
    (Timestamp::now().0 as u64 + 1000) << 16
}

fn field(entity: Entity, id: &str, field: &str, value: Option<String>, clock: u64) -> Op {
    Op::Field {
        entity,
        id: id.into(),
        field: field.into(),
        value,
        clock,
        device: 0,
    }
}

fn member(entity: Entity, id: &str, member: &str, added: u64, value: Option<String>) -> Op {
    Op::Member {
        entity,
        id: id.into(),
        member: member.into(),
        device: 0,
        added,
        removed: 0,
        value,
    }
}

/// A change that says nothing of itself but what it wrote.
fn change(device: &str, ops: Vec<Op>) -> Group {
    Group {
        uid: format!("{device}:{}", Ulid::generate().timestamp_ms()),
        at: Timestamp::now().0,
        by: by("Grace"),
        action: String::new(),
        subject: String::new(),
        undoes: String::new(),
        detail: "{}".into(),
        ops,
    }
}

impl Device {
    fn compact(&mut self) {
        let space = self.space.as_mut().unwrap();
        self.engine.compact(space, &self.carrier).unwrap();
    }
}

impl Garden {
    fn log(&self, device: &Device) -> Log {
        Log::read(&self.id, device.carrier.log(&self.id, 0).unwrap()).unwrap()
    }

    /// Queues an update of Grace, whatever it says and wherever in the log it says it is from.
    /// Its pieces are of the device `named`.
    fn forge(&self, device: &mut Device, at: Option<Position>, named: &str, group: Group) {
        self.forge_after(device, at, named, group, &[]);
    }

    /// The same, after these updates.
    fn forge_after(
        &self,
        device: &mut Device,
        at: Option<Position>,
        named: &str,
        group: Group,
        after: &[(String, u64)],
    ) {
        let grace = self.grace.person();
        let log = self.log(device);
        let at = at.unwrap_or(log.head());
        let epoch = log.epoch_at(at.n);
        let kept = device.space().sync_value("keys").unwrap().unwrap();
        let kept: Vec<(u32, String)> = serde_json::from_str(&kept).unwrap();
        let (_, key) = kept.iter().find(|(e, _)| *e == epoch).unwrap();
        let key = grace.unwrap(&BASE64.decode(key).unwrap()).unwrap();
        let name = device_of(device);
        let mut update = Update {
            devices: vec![named.into()],
            groups: vec![group],
            ..Update::default()
        };
        for (device, seq) in after {
            let index = update.index(device);
            update.after.push((index, *seq));
        }
        let queue = |r: &mut Replica<'_>| {
            let seq = r.next_seq()?;
            let header = Header {
                space: &self.id,
                device: name.split_once('.').unwrap().1,
                seq,
                epoch,
            };
            let ct = key.seal_update(&header, &at.before(&update.encode()?));
            let signature = grace.sign_update(&header, &ct).to_vec();
            r.queue(&Outgoing {
                seq,
                epoch,
                ct,
                signature,
            })
        };
        device
            .space()
            .replicate::<_, knode_format::Error>(queue)
            .unwrap();
    }

    /// Some pieces in an update of Grace, from now.
    fn send(&self, device: &mut Device, ops: Vec<Op>) {
        let name = device_of(device);
        self.forge(device, None, &name, change(&name, ops));
        // Her own program may refuse what it reads back: only the others matter.
        let _ = device.try_sync();
    }
}

/// Nothing a member sends that a table would refuse stops the others.
#[test]
fn what_no_table_takes_stops_nobody() {
    let Some((garden, [mut mac, mut phone, mut laptop, _])) = garden() else {
        return;
    };
    let note = mac.write("Plan", "text");
    settle(&mut [&mut mac, &mut phone, &mut laptop]);
    let note_id = note.to_string();
    let view = |name: &str, value: serde_json::Value| {
        let (id, clock) = (Ulid::generate().to_string(), soon());
        vec![
            member(Entity::View, &id, "", clock, None),
            field(Entity::View, &id, "kind", held("graph".into()), clock),
            field(Entity::View, &id, "name", held("x".into()), clock),
            field(Entity::View, &id, name, held(value), clock),
        ]
    };
    let kind =
        |row: serde_json::Value| vec![field(Entity::LinkKind, "zeta", "row", held(row), soon())];
    let file = |name: &str, size: i64| {
        let name = format!("\u{1f}{}\u{1f}{name}", "a".repeat(64));
        let value = held(serde_json::json!([size, "text/plain"]));
        vec![member(Entity::Node, &note_id, &name, soon(), value)]
    };
    let box_ = serde_json::json!(["x", "0.0", "0.0", "1.0", "1.0", "open"]);
    let place = serde_json::json!(["0.0", "0.0", "0.0", "-1.0", 0, "?", "none"]);
    let folder = Ulid::generate().to_string();
    let title = |value, at| {
        let value = held_at(value, at);
        vec![field(Entity::Node, &note_id, "title", value, soon())]
    };
    let bad = [
        view("node", "short".into()),
        view("node", format!("{}\0", "A".repeat(25)).into()),
        view("node", 7.into()),
        view("kind", "\0".into()),
        view("settings", "not JSON".into()),
        // 26 bytes, and 13 characters.
        view(&format!("g:{}", "é".repeat(13)), box_.clone()),
        view(&format!("g:{}\0", "A".repeat(25)), box_),
        view("p:short", place.clone()),
        view(&format!("p:{note_id}"), place),
        kind(serde_json::json!(["\0ab", "", "directed", ""])),
        kind(serde_json::json!(["", "", "directed", ""])),
        kind(serde_json::json!(["a", "", "sideways", ""])),
        kind(serde_json::json!("a")),
        file("\0a", 1),
        file(&"a".repeat(256), 1),
        file("a", -1),
        title("\0".into(), i64::MAX),
        title("Late".into(), i64::MIN),
        title(serde_json::Value::Null, 1),
        vec![
            member(Entity::Folder, &folder, "", soon(), None),
            field(
                Entity::Folder,
                &folder,
                "kind",
                held("project".into()),
                soon(),
            ),
            field(Entity::Folder, &folder, "path", held("~/a".into()), soon()),
            field(Entity::Folder, &folder, "rules", held("[".into()), soon()),
        ],
        vec![field(
            Entity::Node,
            &note_id,
            "p:\0",
            held("x".into()),
            soon(),
        )],
        vec![field(Entity::Space, "", "name", held(" ".into()), soon())],
    ];
    for (n, ops) in bad.into_iter().enumerate() {
        garden.send(&mut laptop, ops);
        for device in [&mut mac, &mut phone] {
            let done = device.try_sync();
            assert!(done.is_ok(), "{n}, {}: {:?}", device.name, done.err());
        }
    }
    let later = mac.write("Later", "written after");
    settle(&mut [&mut mac, &mut phone]);
    assert_eq!(phone.body(&later).as_deref(), Some("written after"));
    assert_eq!(phone.body(&note).as_deref(), Some("text"));
}

/// If a table refuses something all the same, only that is left out.
#[test]
fn one_thing_a_table_refuses_does_not_stop_the_rest() {
    let Some((_garden, [mut mac, _, mut laptop, _])) = garden() else {
        return;
    };
    raw(&mut mac)
        .execute_batch(
            "CREATE TRIGGER refuses BEFORE INSERT ON nodes WHEN new.title = 'No'
             BEGIN SELECT RAISE(ABORT, 'no'); END",
        )
        .unwrap();
    let (no, yes) = (laptop.write("No", "a"), laptop.write("Yes", "b"));
    laptop.sync();
    let left_out = mac.sync().left_out;
    assert_eq!((mac.body(&no), mac.body(&yes)), (None, Some("b".into())));
    assert_eq!(left_out, 1);
}

/// The details of a change are read as JSON when someone else erases the note.
#[test]
fn details_that_are_not_json_stop_nobody() {
    let Some((garden, [mut mac, mut phone, mut laptop, _])) = garden() else {
        return;
    };
    let note = mac.write("Plan", "text");
    settle(&mut [&mut mac, &mut phone, &mut laptop]);
    let named = device_of(&mut mac);
    let sql =
        "SELECT max(added) FROM sync_members WHERE entity = 'node' AND member = '' AND id = ?1";
    let added: i64 = raw(&mut laptop)
        .query_row(sql, [note.to_string()], |r| r.get(0))
        .unwrap();
    let ops = vec![Op::Member {
        entity: Entity::Node,
        id: note.to_string(),
        member: String::new(),
        device: 0,
        added: 0,
        removed: added as u64,
        value: None,
    }];
    let group = Group {
        action: "node.delete".into(),
        subject: note.to_string(),
        detail: "not json".into(),
        ..change(&device_of(&mut laptop), ops)
    };
    garden.forge(&mut laptop, None, &named, group);
    laptop.sync();
    mac.sync();
    phone.sync();
    assert_eq!((mac.body(&note), phone.body(&note)), (None, None));
    let who = mac.who.clone();
    mac.space().purge(&note, &who).unwrap();
    let later = mac.write("Later", "x");
    settle(&mut [&mut mac, &mut phone]);
    assert!(phone.body(&later).is_some());
}

/// A snapshot with a text built on changes that nobody has does not stop who starts from it.
#[test]
fn a_snapshot_with_part_of_a_text_stops_nobody() {
    let Some((garden, [mut mac, mut phone, mut laptop, _])) = garden() else {
        return;
    };
    let note = mac.write("Plan", "text");
    settle(&mut [&mut mac, &mut phone, &mut laptop]);
    let doc = loro::LoroDoc::new();
    doc.get_text("body").insert(0, "first").unwrap();
    doc.commit();
    let before = doc.oplog_vv();
    doc.get_text("body").insert(0, "second").unwrap();
    doc.commit();
    let part = doc.export(loro::ExportMode::updates(&before)).unwrap();
    raw(&mut laptop)
        .execute(
            "UPDATE sync_docs SET doc = ?1 WHERE node_id = ?2",
            rusqlite::params![part, note.to_string()],
        )
        .unwrap();
    send_snapshot(&mut laptop, &garden.grace.person(), &garden.id);
    let (dir, url) = (garden.dir.path(), garden.proxy.url());
    let mut fresh = garden.ada.device(dir, &url, "Ada", "ada-new");
    fresh.bring(dir, &garden.id);
    let report = fresh.try_sync().unwrap();
    assert!(
        report
            .refused
            .iter()
            .all(|r| r.reason.contains("part of a text"))
    );
    settle(&mut [&mut mac]);
    assert_eq!(fresh.body(&note).as_deref(), Some("text"));
}

/// Who was an admin erases nothing for good by saying that it was before.
#[test]
fn an_old_place_in_the_log_erases_nothing() {
    let Some((garden, [mut mac, mut phone, mut laptop, _])) = garden() else {
        return;
    };
    let g = garden.grace.account();
    let role = |mac: &mut Device, role| {
        mac.team(|e, s, t| e.set_role(s, t, &g, role)).unwrap();
    };
    role(&mut mac, Role::Admin);
    settle(&mut [&mut mac, &mut phone, &mut laptop]);
    let then = garden.log(&laptop).head();
    role(&mut mac, Role::Editor);
    let note = mac.write("Plan", "written after");
    settle(&mut [&mut mac, &mut phone, &mut laptop]);
    let id = note.to_string();
    let purge = field(Entity::Node, &id, "purged", held(true.into()), soon());
    for at in [None, Some(then)] {
        let name = device_of(&mut laptop);
        garden.forge(&mut laptop, at, &name, change(&name, vec![purge.clone()]));
        let _ = laptop.try_sync();
        for device in [&mut mac, &mut phone] {
            let _ = device.try_sync();
            assert!(device.body(&note).is_some(), "{}", device.name);
        }
    }
}

/// An admin erases a note without a connection and is made an editor before it is sent: nobody
/// takes it, and the note is back on their device too. What they erased before stays erased, also
/// on a device that comes later.
#[test]
fn a_note_erased_too_late_is_back_on_every_device() {
    let Some((garden, [mut mac, mut phone, mut laptop, mut pad])) = garden() else {
        return;
    };
    let g = garden.grace.account();
    mac.team(|e, s, t| e.set_role(s, t, &g, Role::Admin))
        .unwrap();
    let early = mac.write("Early", "erased in time");
    let late = mac.write("Late", "erased too late");
    let hers = laptop.write("Hers", "erased too late, and hers");
    settle(&mut [&mut mac, &mut phone, &mut laptop, &mut pad]);
    let who = laptop.who.clone();
    laptop.space().purge(&early, &who).unwrap();
    settle(&mut [&mut mac, &mut phone, &mut laptop]);
    laptop.space().purge(&late, &who).unwrap();
    laptop.space().purge(&hers, &who).unwrap();
    let unsent = laptop.write("Unsent", "written without a connection");
    mac.team(|e, s, t| e.set_role(s, t, &g, Role::Editor))
        .unwrap();
    settle(&mut [&mut mac, &mut phone, &mut laptop, &mut pad]);
    let mut fresh = garden
        .ada
        .device(garden.dir.path(), &garden.proxy.url(), "Ada", "ada-new");
    fresh.bring(garden.dir.path(), &garden.id);
    settle(&mut [&mut mac, &mut phone, &mut laptop, &mut pad, &mut fresh]);
    for device in [&mut mac, &mut phone, &mut laptop, &mut pad, &mut fresh] {
        let name = device.name;
        assert_eq!(device.body(&early), None, "{name}");
        assert_eq!(
            device.body(&late).as_deref(),
            Some("erased too late"),
            "{name}"
        );
        assert!(device.body(&hers).is_some(), "{name}");
        assert!(device.body(&unsent).is_some(), "{name}");
    }
}

/// Only a person says what of theirs is captured, and a space with other people takes nothing
/// again until they say so on that device.
#[test]
fn nobody_turns_the_capture_of_someone_else_on() {
    let Some((garden, [mut mac, mut phone, mut laptop, _])) = garden() else {
        return;
    };
    let key = setting_keys::CAPTURE_ENABLED;
    let ada = mac.who.clone();
    let consent = |mac: &mut Device| {
        let on = mac.space().setting(key).unwrap().is_none_or(|v| v == "on");
        on && mac.space().capture_among_others().unwrap() == Some(true)
    };
    let mine = format!("v:{}", garden.ada.account());
    let on = |space: &mut Space| {
        space.set_setting(key, Some("on"), &ada).unwrap();
        space.allow_capture_among_others().unwrap();
    };
    on(mac.space());
    mac.sync();
    assert!(consent(&mut mac));
    // Nor off: it is hers.
    let off = field(Entity::Setting, key, &mine, held("off".into()), soon());
    garden.send(&mut laptop, vec![off]);
    mac.sync();
    assert!(consent(&mut mac));

    mac.space().set_setting(key, Some("off"), &ada).unwrap();
    settle(&mut [&mut mac, &mut phone, &mut laptop]);
    for value in [held("on".into()), None] {
        let clock = soon() + (5000 << 16);
        let field = field(Entity::Setting, key, &mine, value, clock);
        garden.send(&mut laptop, vec![field]);
        mac.sync();
        assert!(!consent(&mut mac));
    }
    // In a snapshot nothing tells whose it was, and it does not turn it on either.
    let sql = "UPDATE sync_fields SET value = ?2, clock = ?3 WHERE field = ?1";
    raw(&mut laptop)
        .execute(
            sql,
            rusqlite::params![mine, held("on".into()), soon() as i64],
        )
        .unwrap();
    send_snapshot(&mut laptop, &garden.grace.person(), &garden.id);
    mac.compact();
    assert!(!consent(&mut mac));

    // On another device of hers it is only for that one.
    on(phone.space());
    phone.sync();
    mac.sync();
    assert!(consent(&mut phone) && !consent(&mut mac));
    on(mac.space());
    assert!(consent(&mut mac));
}

/// A folder of a project takes no more because of what someone else wrote in the choice of its
/// person.
#[test]
fn nobody_makes_the_folder_of_someone_else_take_more() {
    let Some((garden, [mut mac, _, mut laptop, _])) = garden() else {
        return;
    };
    let ada = mac.who.clone();
    let spec = |rules| knode_format::FolderSpec {
        id: None,
        kind: "project".into(),
        path: "~/garden".into(),
        capture: true,
        rules,
    };
    let narrow = serde_json::json!({ "exclude": ["private/**"] });
    let made = mac.space().set_folder(&spec(narrow), &ada).unwrap();
    settle(&mut [&mut mac, &mut laptop]);
    assert!(mac.space().folder(&made.id).unwrap().unwrap().capture);
    let choice = serde_json::json!(["on", "~/garden", null]);
    let mine = format!("capture:{}", garden.ada.account());
    let ops = vec![
        field(Entity::Folder, &made.id, "rules", held("{}".into()), soon()),
        field(Entity::Folder, &made.id, &mine, held(choice), soon()),
    ];
    garden.send(&mut laptop, ops);
    mac.sync();
    assert!(!mac.space().folder(&made.id).unwrap().unwrap().capture);
}

/// The highest clock there is leaves room above for everyone else.
#[test]
fn a_clock_at_the_end_of_time_wins_nothing_for_ever() {
    let Some((garden, [mut mac, mut phone, mut laptop, _])) = garden() else {
        return;
    };
    let ada = mac.who.clone();
    let (note, other) = (mac.write("Plan", "text"), mac.write("Other", "text"));
    settle(&mut [&mut mac, &mut phone, &mut laptop]);
    for named in [device_of(&mut mac), device_of(&mut phone)] {
        let gone = Op::Member {
            entity: Entity::Node,
            id: note.to_string(),
            member: String::new(),
            device: 0,
            added: 0,
            removed: MAX_CLOCK,
            value: None,
        };
        let group = Group {
            action: "node.delete".into(),
            subject: note.to_string(),
            ..change(&device_of(&mut laptop), vec![gone])
        };
        garden.forge(&mut laptop, None, &named, group);
    }
    laptop.sync();
    settle(&mut [&mut mac, &mut phone]);
    let undo = |device: &mut Device, note: &NodeId| {
        let id = note.to_string();
        let all = device.space().changes(50, None).unwrap().into_iter();
        let gone = |c: &knode_format::Change| c.subject == id && c.action == "node.delete";
        let change = all.filter(gone).map(|c| c.id).next().unwrap();
        device.space().undo(change, &ada, true).unwrap();
    };
    assert_eq!(mac.body(&note), None);
    undo(&mut mac, &note);
    settle(&mut [&mut mac, &mut phone]);
    assert!(phone.body(&note).is_some());
    for i in 0..4 {
        let device = if i % 2 == 0 { &mut mac } else { &mut phone };
        let title = format!("Title {i}");
        let update = NodeUpdate {
            title: Some(title.clone()),
            ..NodeUpdate::default()
        };
        device.space().update_node(&other, update, &ada).unwrap();
        settle(&mut [&mut mac, &mut phone]);
        let now = phone.space().get_node(&other).unwrap().unwrap().title;
        assert_eq!(now, title);
    }
    mac.space().delete_node(&other, &ada).unwrap();
    settle(&mut [&mut mac, &mut phone]);
    undo(&mut phone, &other);
    settle(&mut [&mut mac, &mut phone]);
    assert!(mac.body(&other).is_some());

    // A new device reads the clocks past it from a snapshot.
    mac.compact();
    let (dir, url) = (garden.dir.path(), garden.proxy.url());
    let mut fresh = garden.ada.device(dir, &url, "Ada", "ada-new");
    fresh.bring(dir, &garden.id);
    fresh.sync();
    let now = fresh.space().get_node(&other).unwrap().unwrap().title;
    assert_eq!(now, "Title 3");

    // One no device could have reached waits, and only that.
    let far = field(
        Entity::Node,
        &other.to_string(),
        "title",
        held("Far".into()),
        i64::MAX as u64,
    );
    garden.send(&mut laptop, vec![far]);
    let later = mac.write("Later", "x");
    for _ in 0..2 {
        mac.sync();
        phone.sync();
    }
    assert!(phone.body(&later).is_some());
    let now = phone.space().get_node(&other).unwrap().unwrap().title;
    assert_eq!(now, "Title 3");
}

/// Whoever signed a change made it, whatever it says.
#[test]
fn a_change_is_of_the_account_that_signed_it() {
    let Some((garden, [mut mac, mut phone, mut laptop, _])) = garden() else {
        return;
    };
    let note = mac.write("Plan", "text");
    settle(&mut [&mut mac, &mut phone, &mut laptop]);
    let theirs = device_of(&mut mac);
    let id = note.to_string();
    for (n, action) in ["node.update", ""].into_iter().enumerate() {
        let clock = soon() + ((n as u64 * 5000) << 16);
        let stamp = serde_json::json!([1, by("Ada")]);
        let ops = vec![
            field(
                Entity::Node,
                &id,
                "title",
                held(format!("I resign {n}").into()),
                clock,
            ),
            field(Entity::Node, &id, "updated", held(stamp), clock),
        ];
        let group = Group {
            action: action.into(),
            subject: id.clone(),
            by: by("Ada"),
            ..change(&theirs, ops)
        };
        garden.forge(&mut laptop, None, &theirs, group);
        laptop.sync();
        phone.sync();
        let last = phone.space().history(&note).unwrap().pop().unwrap();
        assert_eq!(last.title, format!("I resign {n}"));
        let space = phone.space.as_ref().unwrap();
        let authors = phone.engine.authors(space, &[last.change_id.unwrap()]);
        assert_eq!(authors.unwrap()[0].1, garden.grace.account(), "{action}");
    }
}

/// A snapshot of an editor that leaves a note out hides it from nobody.
#[test]
fn a_note_left_out_of_a_snapshot_still_arrives() {
    let Some((garden, [mut mac, mut phone, mut laptop, _])) = garden() else {
        return;
    };
    let note = mac.write("Plan", "text");
    settle(&mut [&mut mac, &mut phone, &mut laptop]);
    let conn = raw(&mut laptop);
    for sql in [
        "DELETE FROM sync_fields WHERE id = ?1",
        "DELETE FROM sync_members WHERE id = ?1",
        "DELETE FROM sync_docs WHERE node_id = ?1",
    ] {
        conn.execute(sql, [note.to_string()]).unwrap();
    }
    drop(conn);
    send_snapshot(&mut laptop, &garden.grace.person(), &garden.id);
    let (dir, url) = (garden.dir.path(), garden.proxy.url());
    let mut fresh = garden.ada.device(dir, &url, "Ada", "ada-new");
    fresh.bring(dir, &garden.id);
    fresh.sync();
    assert_eq!(fresh.body(&note).as_deref(), Some("text"));
    settle(&mut [&mut mac, &mut fresh]);
}

/// Someone else who may write, with their device.
fn vera(garden: &Garden, mac: &mut Device) -> (Somebody, Device) {
    let who = Somebody::new();
    let (dir, url) = (garden.dir.path(), garden.proxy.url());
    let mut device = who.device(dir, &url, "Vera", "vera");
    register("Vera", &device);
    let link = mac.new_invite(Role::Editor, None);
    device.accept(&link);
    mac.sync();
    mac.sync();
    device.bring(dir, &garden.id);
    (who, device)
}

fn edit(device: &mut Device, note: &NodeId, text: &str) {
    let who = device.who.clone();
    let update = NodeUpdate {
        body: Some(text.into()),
        ..NodeUpdate::default()
    };
    device.space().update_node(note, update, &who).unwrap();
}

/// The document of a note: its clock, the device that started it and its bytes.
fn doc_of(device: &mut Device, note: &NodeId) -> (u64, String, Vec<u8>) {
    let state = device.space().sync_snapshot().unwrap();
    let mut ops = state.groups.iter().flat_map(|g| &g.ops);
    ops.find_map(|op| match op {
        Op::Body {
            node,
            clock,
            device,
            data,
            ..
        } if *node == note.to_string() => {
            let name = state.devices[*device as usize].clone();
            Some((*clock, name, data.clone()))
        }
        _ => None,
    })
    .unwrap()
}

fn put_doc(device: &mut Device, note: &NodeId, doc: &[u8]) {
    let sql = "UPDATE sync_docs SET doc = ?2 WHERE node_id = ?1";
    let done = raw(device).execute(sql, rusqlite::params![note.to_string(), doc]);
    assert_eq!(done.unwrap(), 1);
}

fn put_title(device: &mut Device, note: &NodeId, value: &str, clock: i64, named: &str) {
    let sql = "UPDATE sync_fields SET value = ?2, clock = ?3,
                   device = (SELECT id FROM sync_devices WHERE device = ?4)
               WHERE id = ?1 AND field = 'title'";
    let done = raw(device).execute(
        sql,
        rusqlite::params![note.to_string(), value, clock, named],
    );
    assert_eq!(done.unwrap(), 1);
}

/// As if the server had been put back from a backup.
fn say_restored(garden: &Garden) {
    db(&garden.server)
        .execute("UPDATE spaces SET restored_at = 1700000000", [])
        .unwrap();
}

/// An editor puts in a snapshot something no update has, waits until a colleague reads it, and
/// puts a clean one in its place. What the colleague writes still reaches everyone.
#[test]
fn a_snapshot_of_an_editor_silences_nobody() {
    for (clock, restored, joins) in [
        (true, false, true),
        (false, false, true),
        (true, true, true),
        (false, true, false),
        (true, false, false),
    ] {
        let Some((garden, [mut mac, mut phone, mut laptop, _])) = garden() else {
            return;
        };
        let note = mac.write("Plan", "text");
        settle(&mut [&mut mac, &mut phone, &mut laptop]);
        if restored {
            say_restored(&garden);
        }
        let (_, mut vera) = vera(&garden, &mut mac);
        laptop.sync();
        if !joins {
            settle(&mut [&mut mac, &mut phone, &mut laptop, &mut vera]);
            // While something waits, snapshots are read.
            let name = device_of(&mut laptop);
            let icon = held("x".into());
            let op = field(Entity::Setting, setting_keys::SPACE_ICON, "v", icon, soon());
            let nobody = format!("{}.{}", garden.grace.account(), Ulid::generate());
            let group = change(&name, vec![op]);
            garden.forge_after(&mut laptop, None, &name, group, &[(nobody, 7)]);
            let _ = laptop.try_sync();
        }
        let (_, _, clean) = doc_of(&mut laptop, &note);
        let ada = device_of(&mut mac);
        let title = |t: &str| serde_json::json!([t, 1, by("Ada")]).to_string();
        if clock {
            let last = (MAX_CLOCK + (1 << 40)) as i64;
            put_title(&mut laptop, &note, &title("I resign"), last, &ada);
        } else {
            let doc = loro::LoroDoc::new();
            doc.import(&clean).unwrap();
            doc.get_text("body").insert(0, "x").unwrap();
            doc.commit();
            let doc = doc.export(loro::ExportMode::Snapshot).unwrap();
            put_doc(&mut laptop, &note, &doc);
        }
        send_snapshot(&mut laptop, &garden.grace.person(), &garden.id);
        vera.try_sync().unwrap();
        let read = vera.space().get_node(&note).unwrap().unwrap();
        assert_eq!((&*read.title, &*read.body), ("Plan", "text"));
        put_title(&mut laptop, &note, &title("Plan"), 1, &ada);
        put_doc(&mut laptop, &note, &clean);
        send_snapshot(&mut laptop, &garden.grace.person(), &garden.id);

        edit(&mut vera, &note, "text VERA");
        let one = vera.write("One", "HONEST ONE");
        vera.try_sync().unwrap();
        let two = vera.write("Two", "HONEST TWO");
        vera.try_sync().unwrap();
        for device in [&mut mac, &mut phone] {
            device.try_sync().unwrap();
            assert_eq!(device.body(&note).as_deref(), Some("text VERA"));
            assert_eq!(device.body(&one).as_deref(), Some("HONEST ONE"));
            assert_eq!(device.body(&two).as_deref(), Some("HONEST TWO"));
        }
    }
}

/// After the server came back from a backup, an editor says in a snapshot that it has a million
/// updates of a device that nobody made.
#[test]
fn no_device_is_muted_after_a_restore() {
    let Some((garden, [mut mac, mut phone, mut laptop, _])) = garden() else {
        return;
    };
    settle(&mut [&mut mac, &mut phone, &mut laptop]);
    say_restored(&garden);
    settle(&mut [&mut mac, &mut phone, &mut laptop]);
    let theirs = device_of(&mut mac);
    let more = "UPDATE sync_devices SET applied = applied + ?2 WHERE device = ?1";
    let more = |device: &mut Device, theirs: &str, n: i64| {
        raw(device)
            .execute(more, rusqlite::params![theirs, n])
            .unwrap();
    };
    more(&mut laptop, &theirs, 1_000_000);
    send_snapshot(&mut laptop, &garden.grace.person(), &garden.id);
    phone.sync();
    more(&mut laptop, &theirs, -1_000_000);
    send_snapshot(&mut laptop, &garden.grace.person(), &garden.id);
    let note = mac.write("New", "WRITTEN AFTER");
    mac.sync();
    assert_eq!(device_of(&mut mac), theirs);
    phone.sync();
    assert_eq!(phone.body(&note).as_deref(), Some("WRITTEN AFTER"));

    // An owner is believed, but what comes after all is not taken for known.
    let theirs = device_of(&mut laptop);
    more(&mut phone, &theirs, 1_000_000);
    send_snapshot(&mut phone, &garden.ada.person(), &garden.id);
    let (_, mut vera) = vera(&garden, &mut mac);
    vera.sync();
    let notes = ["Hers 1", "Hers 2"].map(|title| {
        let note = laptop.write(title, "BY GRACE");
        laptop.sync();
        assert_eq!(device_of(&mut laptop), theirs, "she sent no more than that");
        note
    });
    vera.sync();
    for note in notes {
        assert_eq!(vera.body(&note).as_deref(), Some("BY GRACE"));
    }
}

/// The server lost what Ada wrote, and only an editor has it.
#[test]
fn what_only_an_editor_has_after_a_restore_reaches_the_rest() {
    let Some((mut garden, [mut mac, mut phone, mut laptop, _])) = garden() else {
        return;
    };
    let note = mac.write("Plan", "Start.");
    let (vera_, mut vera) = vera(&garden, &mut mac);
    settle(&mut [&mut mac, &mut phone, &mut laptop, &mut vera]);
    let backup = garden.dir.path().join("backup");
    garden.server.backup(&backup);
    let lost = mac.write("Lost", "ONLY ADA WROTE THIS");
    edit(&mut mac, &note, "Start. And ADA went on.");
    mac.sync();
    laptop.sync();
    edit(&mut laptop, &note, "Start. And ADA went on. GRACE too.");
    laptop.sync();
    garden.server.restore(Some(&backup));

    laptop.sync();
    let after = laptop.write("After", "x");
    edit(
        &mut laptop,
        &note,
        "Start. And ADA went on. GRACE too. Twice.",
    );
    laptop.sync();
    // Whatever snapshot is there says nothing to the others.
    laptop.compact();
    let (dir, url) = (garden.dir.path(), garden.proxy.url());
    let mut fresh = vera_.device(dir, &url, "Vera", "vera-new");
    fresh.bring(dir, &garden.id);
    for device in [&mut vera, &mut fresh] {
        let report = device.sync();
        assert_eq!((report.waiting, report.missing), (0, 0));
        assert_eq!(device.body(&lost).as_deref(), Some("ONLY ADA WROTE THIS"));
        assert_eq!(device.body(&after).as_deref(), Some("x"));
        let text = device.body(&note).unwrap();
        assert_eq!(text, "Start. And ADA went on. GRACE too. Twice.");
    }
    // The one who wrote it comes back.
    let all = &mut [&mut mac, &mut phone, &mut laptop, &mut vera, &mut fresh];
    settle(all);
    let text = mac.body(&note).unwrap();
    assert!(
        text.contains("ADA went on") && text.contains("Twice"),
        "{text}"
    );
}

/// The server goes back to a backup, and everyone who had what it lost comes back.
fn restored(owner_first: bool) {
    let Some((mut garden, [mut mac, mut phone, mut laptop, mut pad])) = garden() else {
        return;
    };
    let note = mac.write("Plan", "Start.");
    let (_, mut vera) = vera(&garden, &mut mac);
    let all = &mut [&mut mac, &mut phone, &mut laptop, &mut pad, &mut vera];
    settle(all);
    let backup = garden.dir.path().join("backup");
    garden.server.backup(&backup);
    edit(&mut mac, &note, "Start. ADA WENT ON.");
    let new = mac.write("New", "ONLY ADA WROTE THIS.");
    settle(&mut [&mut mac, &mut phone, &mut laptop, &mut pad, &mut vera]);
    garden.server.restore(Some(&backup));
    if owner_first {
        mac.sync();
    }
    // An editor goes on writing meanwhile, on top of what was lost.
    laptop.sync();
    edit(&mut laptop, &note, "Start. ADA WENT ON. GRACE TOO.");
    for _ in 0..2 {
        settle(&mut [&mut laptop, &mut pad, &mut vera, &mut mac, &mut phone]);
    }
    settle(&mut [&mut laptop, &mut pad, &mut vera, &mut mac, &mut phone]);
    for device in [&mut mac, &mut phone, &mut laptop, &mut pad, &mut vera] {
        assert_eq!(device.sync().waiting, 0);
        let text = device.body(&note);
        assert_eq!(text.as_deref(), Some("Start. ADA WENT ON. GRACE TOO."));
        assert_eq!(device.body(&new).as_deref(), Some("ONLY ADA WROTE THIS."));
    }
    assert_eq!(dump(mac.space()), dump(vera.space()));
}

#[test]
fn a_restore_repeats_nothing_when_editors_come_first() {
    restored(false);
}

#[test]
fn a_restore_repeats_nothing_when_an_owner_comes_first() {
    restored(true);
}

/// Neither who wrote what a server lost nor an owner comes back: the editors who have it write it
/// again, and it is there once.
#[test]
fn what_nobody_brings_back_is_written_again_once() {
    let Some((mut garden, [mut mac, mut phone, mut laptop, mut pad])) = garden() else {
        return;
    };
    let note = mac.write("Plan", "Start.");
    let (vera_, mut vera) = vera(&garden, &mut mac);
    settle(&mut [&mut mac, &mut phone, &mut laptop, &mut pad, &mut vera]);
    let backup = garden.dir.path().join("backup");
    garden.server.backup(&backup);
    edit(&mut mac, &note, "Start. ADA WENT ON.");
    let new = mac.write("New", "ONLY ADA WROTE THIS.");
    settle(&mut [&mut mac, &mut phone, &mut laptop, &mut pad, &mut vera]);
    garden.server.restore(Some(&backup));
    settle(&mut [&mut laptop, &mut pad, &mut vera]);
    for device in [&mut laptop, &mut pad, &mut vera] {
        device.sync();
    }
    settle(&mut [&mut laptop, &mut pad, &mut vera]);
    let (dir, url) = (garden.dir.path(), garden.proxy.url());
    let mut fresh = vera_.device(dir, &url, "Vera", "vera-new");
    fresh.bring(dir, &garden.id);
    for device in [&mut laptop, &mut pad, &mut vera, &mut fresh] {
        device.sync();
        let text = device.body(&note);
        assert_eq!(
            text.as_deref(),
            Some("Start. ADA WENT ON."),
            "{}",
            device.name
        );
        assert_eq!(device.body(&new).as_deref(), Some("ONLY ADA WROTE THIS."));
    }
}

/// Two editors wrote one on top of the other, and no owner had it. A reader had it too.
#[test]
fn what_editors_wrote_on_each_other_comes_back_whole() {
    let Some((mut garden, [mut mac, mut phone, mut laptop, mut pad])) = garden() else {
        return;
    };
    let note = mac.write("Plan", "Start.\n- [ ] Water the plants\n");
    let (_, mut vera) = vera(&garden, &mut mac);
    let zoe = Somebody::new();
    let (dir, url) = (garden.dir.path().to_owned(), garden.proxy.url());
    let mut reader = zoe.device(&dir, &url, "Zoe", "zoe");
    register("Zoe", &reader);
    let link = mac.new_invite(Role::Reader, None);
    reader.accept(&link);
    mac.sync();
    mac.sync();
    reader.bring(&dir, &garden.id);
    settle(&mut [&mut mac, &mut phone, &mut laptop, &mut pad, &mut vera]);
    let backup = dir.join("backup");
    garden.server.backup(&backup);
    let one = "Start.\n- [ ] Water the plants\nVERA WROTE.\n";
    edit(&mut vera, &note, one);
    vera.sync();
    laptop.sync();
    // The same words again, on purpose.
    let two = format!("{one}GRACE WENT ON.\n- [ ] Water the plants\n");
    edit(&mut laptop, &note, &two);
    laptop.sync();
    reader.sync();
    vera.sync();
    garden.server.restore(Some(&backup));
    laptop.sync();
    let three = format!("{two}AND MORE.\n");
    edit(&mut laptop, &note, &three);
    settle(&mut [&mut laptop, &mut vera, &mut mac, &mut phone, &mut pad]);
    reader.sync();
    let all = [
        &mut mac,
        &mut phone,
        &mut laptop,
        &mut pad,
        &mut vera,
        &mut reader,
    ];
    for device in all {
        let report = device.sync();
        assert_eq!((report.waiting, report.missing), (0, 0), "{}", device.name);
        assert_eq!(
            device.body(&note).as_deref(),
            Some(three.as_str()),
            "{}",
            device.name
        );
    }
    assert_eq!(dump(mac.space()), dump(reader.space()));
}

/// Whoever wrote what was lost comes back days after the others wrote it again, with more.
#[test]
fn an_owner_who_comes_back_late_repeats_nothing() {
    let Some((mut garden, [mut mac, mut phone, mut laptop, mut pad])) = garden() else {
        return;
    };
    let note = mac.write("Plan", "Start.");
    let (_, mut vera) = vera(&garden, &mut mac);
    settle(&mut [&mut mac, &mut phone, &mut laptop, &mut pad, &mut vera]);
    let backup = garden.dir.path().join("backup");
    garden.server.backup(&backup);
    edit(&mut mac, &note, "Start. ADA WENT ON.");
    settle(&mut [&mut mac, &mut laptop, &mut vera]);
    // Only she has this, and it was not sent.
    edit(&mut mac, &note, "Start. ADA WENT ON. OFFLINE.");
    garden.server.restore(Some(&backup));
    settle(&mut [&mut laptop, &mut vera, &mut pad]);
    edit(&mut vera, &note, "VERA. Start. ADA WENT ON.");
    settle(&mut [&mut vera, &mut laptop, &mut pad]);
    settle(&mut [&mut mac, &mut phone, &mut laptop, &mut pad, &mut vera]);
    for device in [&mut mac, &mut phone, &mut laptop, &mut pad, &mut vera] {
        assert_eq!(device.sync().waiting, 0);
        let text = device.body(&note);
        assert_eq!(text.as_deref(), Some("VERA. Start. ADA WENT ON. OFFLINE."));
    }
    assert_eq!(dump(mac.space()), dump(vera.space()));
}

/// The first half of the Loro peers an account writes with.
fn mark(account: &str) -> u64 {
    use sha2::Digest as _;
    let hash = sha2::Sha256::digest(format!("knode-peer-v1\0{account}").as_bytes());
    u64::from(u32::from_be_bytes([0, hash[0], hash[1], hash[2]])) << 40
}

/// Changes of a text under one Loro peer: `text` before all, or half of it written and taken out,
/// which has the same number of operations.
fn text_with(peer: u64, base: &[u8], fill: &str, keep: bool) -> Vec<u8> {
    let doc = loro::LoroDoc::new();
    doc.import(base).unwrap();
    let before = doc.oplog_vv();
    doc.set_peer_id(peer).unwrap();
    let text = doc.get_text("body");
    if keep {
        text.insert(0, fill).unwrap();
    } else {
        let half = fill.len() / 2;
        text.insert(0, &fill[..half]).unwrap();
        text.delete(0, half).unwrap();
    }
    doc.commit();
    doc.export(loro::ExportMode::updates(&before)).unwrap()
}

/// An editor writes two different texts under one peer of their own, from two devices. What a
/// colleague writes on one of them stops nothing else the colleague writes.
#[test]
fn an_editor_who_says_two_things_stops_no_colleague() {
    let Some((garden, [mut mac, mut phone, laptop, pad])) = garden() else {
        return;
    };
    let note = mac.write("Plan", "Start.");
    let (_, mut vera) = vera(&garden, &mut mac);
    let (mut first, mut last) = (laptop, pad);
    settle(&mut [&mut mac, &mut phone, &mut first, &mut last, &mut vera]);
    let (clock, name, base) = doc_of(&mut first, &note);
    // The one that sorts first is read first by whoever gets both at once.
    if device_of(&mut first) > device_of(&mut last) {
        std::mem::swap(&mut first, &mut last);
    }
    let peer = mark(&garden.grace.account()) | 77;
    let body = |keep| {
        let data = text_with(peer, &base, &"m".repeat(1000), keep);
        let node = note.to_string();
        let (device, edited) = (0, soon());
        change(
            &name,
            vec![Op::Body {
                node,
                clock,
                device,
                edited,
                data,
            }],
        )
    };
    garden.forge(&mut last, None, &name, body(true));
    let _ = last.try_sync();
    vera.try_sync().unwrap();
    assert!(vera.body(&note).unwrap().len() > 1000);
    garden.forge(&mut first, None, &name, body(false));
    let _ = first.try_sync();
    for text in ["Start. VERA ONE", "Start. VERA ONE. TWO"] {
        edit(&mut vera, &note, text);
        vera.try_sync().unwrap();
    }
    let other = vera.write("Other", "HONEST WORK");
    vera.try_sync().unwrap();
    for device in [&mut mac, &mut phone] {
        let report = device.try_sync().unwrap();
        assert_eq!(device.body(&other).as_deref(), Some("HONEST WORK"));
        assert!(report.waiting > 0, "it is told that something waits");
        let due = device.space().sync_held_is_due(Timestamp(0)).unwrap();
        assert!(!due, "it is not tried again until the note changes");
    }
    // Nor for whoever starts from a snapshot.
    mac.compact();
    let (dir, url) = (garden.dir.path(), garden.proxy.url());
    let mut fresh = garden.ada.device(dir, &url, "Ada", "ada-new");
    fresh.bring(dir, &garden.id);
    fresh.try_sync().unwrap();
    assert_eq!(fresh.body(&other).as_deref(), Some("HONEST WORK"));
    // Erased for good, nothing of the note is left waiting.
    let who = mac.who.clone();
    mac.space().delete_node(&note, &who).unwrap();
    mac.space().purge(&note, &who).unwrap();
    mac.try_sync().unwrap();
    phone.try_sync().unwrap();
    for device in [&mut mac, &mut phone] {
        assert!(device.space().sync_held().unwrap().is_empty());
    }
}

/// An editor writes under the peers of someone who is not in the space yet.
#[test]
fn whoever_comes_in_reads_what_was_there() {
    let Some((garden, [mut mac, mut phone, mut laptop, _])) = garden() else {
        return;
    };
    let note = mac.write("Plan", "Start.");
    settle(&mut [&mut mac, &mut phone, &mut laptop]);
    let zoe = Somebody::new();
    let (clock, name, base) = doc_of(&mut laptop, &note);
    let op = Op::Body {
        node: note.to_string(),
        clock,
        device: 0,
        edited: soon(),
        data: text_with(mark(&zoe.account()) | 5, &base, "hello ", true),
    };
    garden.forge(&mut laptop, None, &name, change(&name, vec![op]));
    laptop.try_sync().unwrap();
    mac.sync();
    edit(&mut mac, &note, "hello Start. ADA");
    let two = mac.write("Two", "BY ADA");
    mac.sync();
    let (dir, url) = (garden.dir.path(), garden.proxy.url());
    let mut device = zoe.device(dir, &url, "Zoe", "zoe");
    register("Zoe", &device);
    let link = mac.new_invite(Role::Editor, None);
    device.accept(&link);
    mac.sync();
    mac.sync();
    device.bring(dir, &garden.id);
    device.try_sync().unwrap();
    assert_eq!(device.body(&two).as_deref(), Some("BY ADA"));
    assert_eq!(device.body(&note).as_deref(), Some("hello Start. ADA"));
}

/// An editor writes in a document under the name a colleague is using, before the colleague does.
#[test]
fn nobody_writes_under_the_name_of_someone_else() {
    let Some((garden, [mut mac, mut phone, mut laptop, _])) = garden() else {
        return;
    };
    let note = mac.write("Plan", "Start.");
    settle(&mut [&mut mac, &mut phone, &mut laptop]);
    let (_, _, before) = doc_of(&mut laptop, &note);
    edit(&mut mac, &note, "Start. One.");
    settle(&mut [&mut mac, &mut phone, &mut laptop]);
    let (clock, name, after) = doc_of(&mut laptop, &note);
    let (old, new) = (loro::LoroDoc::new(), loro::LoroDoc::new());
    old.import(&before).unwrap();
    new.import(&after).unwrap();
    let (old, all) = (old.oplog_vv(), new.oplog_vv());
    let mut peers = all.iter();
    let (peer, _) = peers.find(|(p, end)| old.get(p) != Some(end)).unwrap();
    new.set_peer_id(*peer).unwrap();
    let text = new.get_text("body");
    text.insert(0, &"m".repeat(1000)).unwrap();
    text.delete(0, 1000).unwrap();
    new.commit();
    let op = Op::Body {
        node: note.to_string(),
        clock,
        device: 0,
        edited: 1,
        data: new.export(loro::ExportMode::updates(&all)).unwrap(),
    };
    garden.forge(&mut laptop, None, &name, change(&name, vec![op]));
    laptop.try_sync().unwrap();
    phone.try_sync().unwrap();
    for text in ["Start. One. BY ADA", "Start. One. BY ADA. AGAIN"] {
        edit(&mut mac, &note, text);
        mac.try_sync().unwrap();
        let report = phone.try_sync().unwrap();
        assert_eq!(phone.body(&note).as_deref(), Some(text));
        assert_eq!(report.waiting, 1, "it is told that something waits");
    }
    laptop.try_sync().unwrap();
    // An owner still makes snapshots, and a new device starts from one.
    mac.compact();
    let (dir, url) = (garden.dir.path(), garden.proxy.url());
    let mut fresh = garden.ada.device(dir, &url, "Ada", "ada-new");
    fresh.bring(dir, &garden.id);
    fresh.try_sync().unwrap();
    for device in [&mut laptop, &mut fresh] {
        let text = device.body(&note);
        assert_eq!(text.as_deref(), Some("Start. One. BY ADA. AGAIN"));
    }
    assert_eq!(dump(mac.space()), dump(phone.space()));
}

/// Updates that say they build on what two devices never sent make neither start again, and stop
/// no snapshot of an owner.
#[test]
fn an_update_after_nothing_real_stops_nobody() {
    let Some((garden, [mut mac, mut phone, mut laptop, _])) = garden() else {
        return;
    };
    for n in 0..50 {
        mac.write(&format!("Note {n}"), &"lorem ipsum ".repeat(50));
    }
    settle(&mut [&mut mac, &mut phone, &mut laptop]);
    let size = || -> i64 {
        let sql = "SELECT sum(length(ct)) FROM updates";
        db(&garden.server).query_row(sql, [], |r| r.get(0)).unwrap()
    };
    let before = size();
    let names = [device_of(&mut mac), device_of(&mut phone)];
    let after = names.clone().map(|name| (name, 1_000_000));
    let name = device_of(&mut laptop);
    for _ in 0..3 {
        let icon = held("x".into());
        let op = field(Entity::Setting, setting_keys::SPACE_ICON, "v", icon, soon());
        garden.forge_after(&mut laptop, None, &name, change(&name, vec![op]), &after);
        laptop.try_sync().unwrap();
        mac.try_sync().unwrap();
        phone.try_sync().unwrap();
    }
    assert_eq!([device_of(&mut mac), device_of(&mut phone)], names);
    assert!(size() - before < 10_000, "{}", size() - before);

    // What she wrote after it waits with it, and the snapshot ends before both.
    let last = mac.write("Last", "x");
    mac.try_sync().unwrap();
    mac.compact();
    let made = |garden: &Garden| -> i64 {
        let sql = "SELECT count(*) FROM snapshots";
        db(&garden.server).query_row(sql, [], |r| r.get(0)).unwrap()
    };
    assert_eq!(made(&garden), 1);
    let (dir, url) = (garden.dir.path(), garden.proxy.url());
    let mut fresh = garden.ada.device(dir, &url, "Ada", "ada-new");
    fresh.bring(dir, &garden.id);
    assert_eq!(fresh.try_sync().unwrap().waiting, 3);
    assert_eq!(fresh.body(&last).as_deref(), Some("x"));

    // Her own snapshot, further on, does not keep the owner from making one for ever.
    send_snapshot(&mut laptop, &garden.grace.person(), &garden.id);
    let long_ago = Timestamp::now().0 / 1000 - 3 * 24 * 60 * 60;
    let long_ago = serde_json::json!({ name: long_ago }).to_string();
    let space = mac.space();
    space.set_sync_value("not_whole", Some(&long_ago)).unwrap();
    let who = garden.grace.account();
    mac.team(|e, s, t| e.remove_person(s, t, &who)).unwrap();
    mac.try_sync().unwrap();
    mac.compact();
    let sql = "SELECT account_id FROM snapshots";
    let by: String = db(&garden.server).query_row(sql, [], |r| r.get(0)).unwrap();
    assert_eq!(by, garden.ada.account());
}

/// An update that waits has the text of a note that is erased for good meanwhile.
#[test]
fn what_waits_has_no_text_of_an_erased_note() {
    let Some((garden, [mut mac, _phone, mut laptop, _])) = garden() else {
        return;
    };
    let (_, mut vera) = vera(&garden, &mut mac);
    let note = mac.write("Plan", "text");
    settle(&mut [&mut mac, &mut laptop, &mut vera]);
    let name = device_of(&mut laptop);
    let next = vera.space().sync_applied().unwrap();
    let hers = device_of(&mut vera);
    let next = next.iter().find(|(d, _)| *d == hers).map_or(0, |(_, n)| *n) + 1;
    let send = |laptop: &mut Device, n: usize| {
        let id = note.to_string();
        let ops = ["title", "p:secret"].map(|f| {
            // Any but the first is long enough to travel compressed.
            let words = (0..400 * (n - 1)).map(|i| format!(" {}", i * 7919 % 977));
            let text = held(format!("XYLOPHONE {n}{}", words.collect::<String>()).into());
            field(Entity::Node, &id, f, text, soon())
        });
        let group = change(&name, ops.to_vec());
        garden.forge_after(laptop, None, &name, group, &[(hers.clone(), next)]);
        laptop.try_sync().unwrap();
    };
    let kept = |mac: &mut Device| -> (i64, i64) {
        let conn = raw(mac);
        let mut waits = conn.prepare("SELECT payload FROM sync_inbox").unwrap();
        let waits = waits.query_map([], |r| r.get::<_, Vec<u8>>(0)).unwrap();
        let waits: Vec<_> = waits
            .map(|payload| format!("{:?}", Update::decode(&payload.unwrap()).unwrap()))
            .collect();
        let has = waits.iter().filter(|w| w.contains("XYLOPHONE")).count();
        (waits.len() as i64, has as i64)
    };
    send(&mut laptop, 2);
    mac.try_sync().unwrap();
    assert_eq!(kept(&mut mac), (1, 1));
    let ada = mac.who.clone();
    mac.space().delete_node(&note, &ada).unwrap();
    mac.space().purge(&note, &ada).unwrap();
    assert_eq!(kept(&mut mac), (1, 0));
    // One that comes later too.
    send(&mut laptop, 1);
    mac.try_sync().unwrap();
    send(&mut laptop, 3);
    mac.try_sync().unwrap();
    assert_eq!(kept(&mut mac), (3, 0));
    // What they waited for arrives, and what Grace writes goes on.
    let first = vera.write("First", "x");
    vera.try_sync().unwrap();
    let later = laptop.write("Later", "x");
    laptop.try_sync().unwrap();
    assert_eq!(mac.try_sync().unwrap().waiting, 0);
    assert!(mac.body(&first).is_some() && mac.body(&later).is_some());
}

/// As if the last time a device believed a restore were long ago.
fn an_hour_later(devices: &mut [&mut Device]) {
    for device in devices {
        device.space().set_sync_value("mended", None).unwrap();
    }
}

#[test]
fn lines_written_apart_and_changed_later_come_back_as_they_were() {
    let Some((mut garden, [mut mac, mut phone, mut laptop, mut pad])) = garden() else {
        return;
    };
    let notes: Vec<_> = (0..10)
        .map(|n| mac.write(&format!("Note {n}"), "Shopping\n"))
        .collect();
    let (_, mut vera) = vera(&garden, &mut mac);
    let mut all = [&mut mac, &mut phone, &mut laptop, &mut pad, &mut vera];
    settle(&mut all);
    let backup = garden.dir.path().join("backup");
    garden.server.backup(&backup);
    for note in &notes {
        edit(all[0], note, "Shopping\nmilk and bread\n");
        edit(all[1], note, "phone\nShopping\n");
        edit(all[2], note, "Shopping\ncall the bank\n");
    }
    settle(&mut all);
    for note in &notes {
        let text = all[0].body(note).unwrap();
        edit(all[0], note, &text.replace("milk and bread\n", ""));
        edit(all[4], note, &text.replace("bank", "bank on Monday"));
    }
    settle(&mut all);
    let was: Vec<_> = notes.iter().map(|note| all[0].body(note)).collect();
    let history = |device: &mut Device| -> i64 {
        let count = "SELECT count(*) FROM history";
        raw(device).query_row(count, [], |r| r.get(0)).unwrap()
    };
    let rows = history(all[0]);
    garden.server.restore(Some(&backup));
    settle(&mut all);
    settle(&mut all);
    for device in &mut all {
        let now: Vec<_> = notes.iter().map(|note| device.body(note)).collect();
        assert_eq!(now, was, "{}", device.name);
    }
    assert_eq!(history(all[0]), rows, "nothing changed");
}

/// The program is closed in the first round after a restore, when some of what others wrote again
/// is here and the rest is not.
#[test]
fn a_round_that_does_not_end_after_a_restore_repeats_nothing() {
    let Some((mut garden, [mut mac, mut phone, mut laptop, mut pad])) = garden() else {
        return;
    };
    let note = mac.write("Plan", "Start\n");
    let (_, mut vera) = vera(&garden, &mut mac);
    settle(&mut [&mut mac, &mut phone, &mut laptop, &mut pad, &mut vera]);
    let backup = garden.dir.path().join("backup");
    garden.server.backup(&backup);
    edit(&mut mac, &note, "Start\nTUESDAY\n");
    settle(&mut [&mut mac, &mut phone, &mut laptop, &mut pad, &mut vera]);
    garden.server.restore(Some(&backup));
    laptop.sync();
    for n in 0..260 {
        laptop.write(&format!("x{n}"), "x");
        laptop.sync();
    }
    let stop = Arc::new(AtomicBool::new(false));
    let engine = std::mem::replace(&mut vera.engine, Engine::new(garden.ada.person()));
    vera.engine = engine.stopping_with(stop.clone());
    let path = vera.space().path().join("knode.db");
    let inbox = "SELECT count(*) FROM sync_inbox";
    // Twice: with the first page in, and as soon as something of it could have been read.
    for full in [true, false] {
        let (path, stop) = (path.clone(), stop.clone());
        let ended = stop.clone();
        let closes = std::thread::spawn(move || {
            let conn = rusqlite::Connection::open(path).unwrap();
            for _ in 0..10_000 {
                let count = conn.query_row(inbox, [], |r| r.get::<_, i64>(0));
                if count.is_ok_and(|n| if full { n > 100 } else { n == 0 }) {
                    return ended.store(true, SeqCst);
                }
                std::thread::sleep(std::time::Duration::from_micros(200));
            }
        });
        let _ = vera.try_sync();
        closes.join().unwrap();
        stop.store(false, SeqCst);
        let text = vera.body(&note);
        assert_eq!(text.as_deref(), Some("Start\nTUESDAY\n"), "{full}");
    }
    edit(&mut vera, &note, "Start\nTUESDAY\nVERA\n");
    settle(&mut [&mut vera, &mut laptop, &mut mac, &mut phone, &mut pad]);
    settle(&mut [&mut vera, &mut laptop, &mut mac, &mut phone, &mut pad]);
    for device in [&mut vera, &mut laptop, &mut mac, &mut phone, &mut pad] {
        assert_eq!(device.sync().waiting, 0);
        let text = device.body(&note);
        assert_eq!(
            text.as_deref(),
            Some("Start\nTUESDAY\nVERA\n"),
            "{}",
            device.name
        );
    }
}

/// The server is put back twice within the hour, and someone writes before, between and after.
#[test]
fn what_is_written_around_a_second_restore_reaches_everybody() {
    for loses in [false, true] {
        let Some((mut garden, [mut mac, mut phone, mut laptop, mut pad])) = garden() else {
            return;
        };
        let note = mac.write("Plan", "Start\n");
        let (_, mut vera) = vera(&garden, &mut mac);
        settle(&mut [&mut mac, &mut phone, &mut laptop, &mut pad, &mut vera]);
        edit(&mut laptop, &note, "Start\nONE\n");
        settle(&mut [&mut mac, &mut phone, &mut laptop, &mut pad, &mut vera]);
        let backup = garden.dir.path().join("backup");
        garden.server.backup(&backup);
        garden.server.restore(Some(&backup));
        settle(&mut [&mut mac, &mut phone, &mut laptop, &mut pad, &mut vera]);
        let mut words = vec!["Start", "ONE"];
        let mut write = |device: &mut Device, word: &'static str| {
            let text = device.body(&note).unwrap() + word + "\n";
            edit(device, &note, &text);
            words.push(word);
        };
        std::thread::sleep(std::time::Duration::from_millis(1100));
        if loses {
            write(&mut mac, "ADA");
            mac.sync();
            laptop.sync();
        }
        write(&mut laptop, "TWO");
        garden.server.restore(Some(&backup));
        for word in ["THREE", "FOUR"] {
            for _ in 0..3 {
                for device in [&mut laptop, &mut mac, &mut phone, &mut pad, &mut vera] {
                    let _ = device.try_sync();
                }
            }
            write(&mut laptop, word);
        }
        an_hour_later(&mut [&mut mac, &mut phone, &mut laptop, &mut pad, &mut vera]);
        for _ in 0..4 {
            for device in [&mut laptop, &mut mac, &mut phone, &mut pad, &mut vera] {
                let _ = device.try_sync();
            }
        }
        let text = laptop.body(&note).unwrap();
        let mut lines: Vec<_> = text.lines().collect();
        lines.sort_unstable();
        words.sort_unstable();
        assert_eq!(lines, words, "{loses}");
        for device in [&mut laptop, &mut mac, &mut phone, &mut pad, &mut vera] {
            assert_eq!(device.sync().waiting, 0, "{}", device.name);
            assert_eq!(device.body(&note).as_ref(), Some(&text), "{}", device.name);
        }
    }
}

/// Somebody comes in while a device waits to send again what a second restore lost.
#[test]
fn who_comes_in_after_a_second_restore_reads_everything_once() {
    let Some((mut garden, [mut mac, mut phone, mut laptop, mut pad])) = garden() else {
        return;
    };
    let note = mac.write("Plan", "Start\n");
    settle(&mut [&mut mac, &mut phone, &mut laptop, &mut pad]);
    let backup = garden.dir.path().join("backup");
    garden.server.backup(&backup);
    edit(&mut mac, &note, "Start\nONE\n");
    settle(&mut [&mut mac, &mut phone, &mut laptop, &mut pad]);
    garden.server.restore(Some(&backup));
    settle(&mut [&mut mac, &mut phone, &mut laptop, &mut pad]);
    std::thread::sleep(std::time::Duration::from_millis(1100));
    garden.server.restore(Some(&backup));
    let _ = mac.try_sync();
    edit(&mut mac, &note, "Start\nONE\nEARLY\n");
    let _ = mac.try_sync();
    let (_, mut vera) = vera(&garden, &mut mac);
    for _ in 0..3 {
        for device in [&mut mac, &mut phone, &mut laptop, &mut pad, &mut vera] {
            let _ = device.try_sync();
        }
    }
    let mut all = [&mut mac, &mut phone, &mut laptop, &mut pad, &mut vera];
    an_hour_later(&mut all);
    for _ in 0..4 {
        for device in &mut all {
            let _ = device.try_sync();
        }
    }
    let text = "Start\nONE\nEARLY\nVERA\n";
    edit(all[4], &note, text);
    settle(&mut all);
    settle(&mut all);
    for device in &mut all {
        assert_eq!(device.sync().waiting, 0, "{}", device.name);
        assert_eq!(device.body(&note).as_deref(), Some(text), "{}", device.name);
    }
}

impl Device {
    /// The program ends while it merges what it just read.
    fn cut_short(&mut self) {
        let stop = "CREATE TRIGGER stop BEFORE UPDATE ON sync_docs
                    BEGIN SELECT RAISE(ABORT, 'power'); END";
        raw(self).execute_batch(stop).unwrap();
        let _ = self.try_sync();
        raw(self).execute_batch("DROP TRIGGER stop").unwrap();
    }

    /// The server keeps what it is sent, and its answer never comes.
    fn unanswered(&mut self, proxy: &Proxy) {
        proxy.lies(|what, status, _| {
            if what.starts_with("POST") && what.contains("updates") {
                *status = 502;
            }
        });
        let _ = self.try_sync();
        proxy.is_honest();
    }

    fn stop_and_start(&mut self) {
        let space = self.space.as_mut().unwrap();
        space.disable_sync().unwrap();
        self.engine.set_up(space, &self.carrier).unwrap();
    }
}

/// Syncs all of them until nothing is left, and says that the note is the same everywhere, also
/// after everybody writes once more.
fn ends_the_same(all: &mut [&mut Device], note: &NodeId) -> String {
    let rounds = |all: &mut [&mut Device], times: usize| {
        for _ in 0..times {
            for device in all.iter_mut() {
                let _ = device.try_sync();
            }
        }
    };
    rounds(all, 4);
    let text = all[0].body(note).unwrap();
    for n in 0..all.len() {
        let more = all[n].body(note).unwrap() + &format!("more {n}\n");
        edit(all[n], note, &more);
        rounds(all, 2);
    }
    rounds(all, 3);
    let last = all[0].body(note).unwrap();
    for device in all.iter_mut() {
        assert_eq!(device.sync().waiting, 0, "{}", device.name);
        assert_eq!(device.body(note).as_ref(), Some(&last), "{}", device.name);
    }
    text
}

/// Vera's program ended with an update read and not applied, and then the server lost it.
#[test]
fn what_was_read_before_a_restore_is_there_once() {
    for vera_first in [false, true] {
        let Some((mut garden, [mut mac, mut phone, mut laptop, mut pad])) = garden() else {
            return;
        };
        let note = mac.write("Plan", "Start\n");
        let (_, mut vera) = vera(&garden, &mut mac);
        settle(&mut [&mut mac, &mut phone, &mut laptop, &mut pad, &mut vera]);
        let backup = garden.dir.path().join("backup");
        garden.server.backup(&backup);
        edit(&mut mac, &note, "Start\nTUESDAY\n");
        mac.sync();
        vera.cut_short();
        assert!(vera.space().sync_waiting().unwrap().1 > 0);
        garden.server.restore(Some(&backup));
        let mut all = [&mut mac, &mut phone, &mut laptop, &mut pad, &mut vera];
        if vera_first {
            all.reverse();
        }
        assert_eq!(ends_the_same(&mut all, &note), "Start\nTUESDAY\n");
    }
}

/// The same, and whoever wrote it never comes back: Vera has the only copy.
#[test]
fn what_only_waited_here_after_a_restore_is_not_lost() {
    let Some((mut garden, [mut mac, mut phone, mut laptop, mut pad])) = garden() else {
        return;
    };
    let note = mac.write("Plan", "Start\n");
    let (_, mut vera) = vera(&garden, &mut mac);
    settle(&mut [&mut mac, &mut phone, &mut laptop, &mut pad, &mut vera]);
    let backup = garden.dir.path().join("backup");
    garden.server.backup(&backup);
    edit(&mut mac, &note, "Start\nTUESDAY\n");
    mac.sync();
    vera.cut_short();
    garden.server.restore(Some(&backup));
    let mut all = [&mut phone, &mut laptop, &mut pad, &mut vera];
    assert_eq!(ends_the_same(&mut all, &note), "Start\nTUESDAY\n");
}

/// The Mac keeps apart a change that builds on one it has not, and the server loses the update it came
/// in. Nobody says it again under that name, so the Mac does not wait for it.
#[test]
fn what_was_kept_apart_before_a_restore_waits_for_nothing() {
    let Some((mut garden, [mut mac, mut phone, mut laptop, mut pad])) = garden() else {
        return;
    };
    let note = mac.write("Plan", "Start\n");
    settle(&mut [&mut mac, &mut phone, &mut laptop, &mut pad]);
    let backup = garden.dir.path().join("backup");
    garden.server.backup(&backup);
    let (clock, name, base) = doc_of(&mut laptop, &note);
    let peer = mark(&garden.grace.account()) | 77;
    let first = text_with(peer, &base, "ONE ", true);
    let doc = loro::LoroDoc::new();
    doc.import(&base).unwrap();
    doc.import(&first).unwrap();
    let data = text_with(
        peer + 1,
        &doc.export(loro::ExportMode::Snapshot).unwrap(),
        "TWO ",
        true,
    );
    let op = Op::Body {
        node: note.to_string(),
        clock,
        device: 0,
        edited: soon(),
        data,
    };
    garden.forge(&mut laptop, None, &name, change(&name, vec![op]));
    let _ = laptop.try_sync();
    assert_eq!(mac.sync().waiting, 1);
    garden.server.restore(Some(&backup));
    let mut all = [&mut mac, &mut phone, &mut pad, &mut laptop];
    assert_eq!(ends_the_same(&mut all, &note), "Start\n");
}

/// The server kept what the laptop sent, the answer was lost, and then the server too.
#[test]
fn what_was_sent_without_an_answer_before_a_restore_is_there_once() {
    for laptop_first in [false, true] {
        let Some((mut garden, [mut mac, mut phone, mut laptop, mut pad])) = garden() else {
            return;
        };
        let note = mac.write("Plan", "Start\n");
        settle(&mut [&mut mac, &mut phone, &mut laptop, &mut pad]);
        let backup = garden.dir.path().join("backup");
        garden.server.backup(&backup);
        edit(&mut laptop, &note, "Start\nTUESDAY\n");
        laptop.unanswered(&garden.proxy);
        settle(&mut [&mut mac, &mut phone]);
        assert_eq!(mac.body(&note).as_deref(), Some("Start\nTUESDAY\n"));
        garden.server.restore(Some(&backup));
        let mut all = [&mut mac, &mut phone, &mut pad, &mut laptop];
        if laptop_first {
            all.reverse();
        }
        assert_eq!(ends_the_same(&mut all, &note), "Start\nTUESDAY\n");
    }
}

/// The laptop stops and starts sync before it sees that the server was put back.
#[test]
fn sync_started_again_after_a_restore_repeats_nothing() {
    for laptop_first in [false, true] {
        let Some((mut garden, [mut mac, mut phone, mut laptop, mut pad])) = garden() else {
            return;
        };
        let note = mac.write("Plan", "Start\n");
        settle(&mut [&mut mac, &mut phone, &mut laptop, &mut pad]);
        let backup = garden.dir.path().join("backup");
        garden.server.backup(&backup);
        edit(&mut mac, &note, "Start\nTUESDAY\n");
        settle(&mut [&mut mac, &mut phone, &mut laptop, &mut pad]);
        garden.server.restore(Some(&backup));
        laptop.stop_and_start();
        let mut all = [&mut mac, &mut phone, &mut pad, &mut laptop];
        if laptop_first {
            all.reverse();
        }
        assert_eq!(ends_the_same(&mut all, &note), "Start\nTUESDAY\n");
    }
}

/// The server is put back from an old backup and, within the hour, from a newer one that has
/// everything. What was in both may be there twice, but nothing is missing and nobody waits.
#[test]
fn an_old_backup_and_then_a_newer_one_leave_nobody_waiting() {
    let Some((mut garden, [mut mac, mut phone, mut laptop, mut pad])) = garden() else {
        return;
    };
    let note = mac.write("Plan", "Start\n");
    settle(&mut [&mut mac, &mut phone, &mut laptop, &mut pad]);
    let old = garden.dir.path().join("old");
    garden.server.backup(&old);
    edit(&mut mac, &note, "Start\nTUESDAY\n");
    settle(&mut [&mut mac, &mut phone, &mut laptop, &mut pad]);
    let new = garden.dir.path().join("new");
    garden.server.backup(&new);
    garden.server.restore(Some(&new));
    settle(&mut [&mut mac, &mut phone, &mut laptop, &mut pad]);
    edit(&mut laptop, &note, "Start\nTUESDAY\nGRACE\n");
    for backup in [&old, &new] {
        std::thread::sleep(std::time::Duration::from_millis(1100));
        garden.server.restore(Some(backup));
        for device in [&mut laptop, &mut mac, &mut phone, &mut pad] {
            let _ = device.try_sync();
        }
    }
    let mut all = [&mut mac, &mut phone, &mut laptop, &mut pad];
    an_hour_later(&mut all);
    let text = ends_the_same(&mut all, &note);
    assert_eq!(text, "Start\nTUESDAY\nGRACE\n");
}

/// Five devices of two people write and take out lines, sync or not, and the server is put back
/// from a backup once, or twice, soon or an hour later. In the even cases programs also end halfway,
/// answers are lost, sync is stopped and started, and the second backup may be another one:
/// then what was in both may be there twice. `KNODE_SYNC_SEEDS`, such as `1..200`, says which cases.
#[test]
fn a_team_and_restores_at_random_lose_and_repeat_nothing() {
    let seeds = std::env::var("KNODE_SYNC_SEEDS").unwrap_or_else(|_| "1..13".into());
    let (from, to) = seeds.split_once("..").unwrap();
    let (from, to): (u64, u64) = (from.parse().unwrap(), to.parse().unwrap());
    for seed in from..to {
        let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        let mut random = |n: usize| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 11) as usize % n
        };
        let Some((mut garden, [mut mac, phone, laptop, pad])) = garden() else {
            return;
        };
        let notes = [mac.write("One", "Start\n"), mac.write("Two", "Start\n")];
        let (_, vera) = vera(&garden, &mut mac);
        let mut all = [mac, phone, laptop, pad, vera];
        settle(&mut all.each_mut());
        let backup = garden.dir.path().join("backup");
        let (kept, back) = (5 + random(10), 18 + random(10));
        let (again, soon) = (random(3) > 0, random(2) == 0);
        let rough = seed % 2 == 0;
        let two = rough && again && random(3) == 0;
        let other = garden.dir.path().join("other");
        let (mut lines, mut gone) = ([vec![], vec![]], vec![]);
        for step in 0..45 {
            if step == kept {
                garden.server.backup(&backup);
            }
            if two && step == back - 1 {
                garden.server.backup(&other);
            }
            if step == back || again && step == back + 8 {
                if step != back {
                    std::thread::sleep(std::time::Duration::from_millis(1100));
                    if !soon {
                        an_hour_later(&mut all.each_mut());
                    }
                }
                let from = if two && step != back { &other } else { &backup };
                garden.server.restore(Some(from));
            }
            let device = &mut all[random(5)];
            match if rough { random(12) } else { 12 } {
                0 => device.cut_short(),
                1 => device.unanswered(&garden.proxy),
                2 => device.stop_and_start(),
                _ => {}
            }
            if random(2) == 0 {
                let _ = device.try_sync();
                continue;
            }
            let n = random(2);
            let text = device.body(&notes[n]).unwrap();
            let mut now: Vec<String> = text.lines().map(Into::into).collect();
            if random(4) == 0 && now.len() > 1 {
                gone.push(now.remove(random(now.len())));
            } else {
                // Letters of its own, so no change keeps some of another line, and enough of them to
                // keep it when what is around changes.
                let line: String = (0..12)
                    .map(|n| char::from_u32(0x4E00 + step as u32 * 12 + n).unwrap())
                    .collect();
                let at = if random(2) == 0 {
                    now.len()
                } else {
                    random(now.len() + 1)
                };
                now.insert(at, line.clone());
                lines[n].push(line);
            }
            let text: String = now.iter().map(|line| format!("{line}\n")).collect();
            edit(device, &notes[n], &text);
        }
        for _ in 0..3 {
            for device in &mut all {
                let _ = device.try_sync();
            }
        }
        an_hour_later(&mut all.each_mut());
        for _ in 0..6 {
            for device in &mut all {
                let _ = device.try_sync();
            }
        }
        for (n, note) in notes.iter().enumerate() {
            let text = all[0].body(note).unwrap();
            for line in &lines[n] {
                // Two lines are one when the end of the first was taken out meanwhile.
                let times = usize::from(!gone.iter().any(|gone| gone.contains(line.as_str())));
                let there = text.matches(line.as_str()).count();
                let right = if two { there >= times } else { there == times };
                assert!(right, "seed {seed}: {there} of {line} in {text}");
            }
            for device in &mut all {
                assert_eq!(device.body(note).as_ref(), Some(&text), "seed {seed}");
                assert_eq!(device.sync().waiting, 0, "seed {seed}");
            }
        }
    }
}

/// Another person comes into the space, with one device.
fn let_in(
    garden: &Garden,
    mac: &mut Device,
    who: &Somebody,
    title: &str,
    name: &'static str,
    role: Role,
) -> Option<Device> {
    let (dir, url) = (garden.dir.path(), garden.proxy.url());
    let mut device = who.device(dir, &url, title, name);
    let _ = device.carrier.register(title, None);
    let link = mac.team(|e, s, t| e.invite(s, t, role, None)).ok()?;
    let link = InviteLink::parse(&link.link).unwrap();
    device.engine.accept_invite(&link, &device.carrier).ok()?;
    let _ = mac.try_sync();
    let _ = mac.try_sync();
    let remote = device.carrier.spaces().ok()?;
    let remote = remote.iter().find(|s| s.id == garden.id)?;
    let name = device.engine.look(remote, &device.carrier).ok()?.name;
    let mut space = Space::create_with_id(
        dir.join(format!("{}.knode", device.name)),
        &name,
        &garden.id,
    )
    .unwrap();
    device.engine.set_up(&mut space, &device.carrier).ok()?;
    device.space = Some(space);
    Some(device)
}

/// The laptop starts sync again when the server does not know yet that Vera, who wrote the line, is in
/// the space.
#[test]
fn sync_started_again_before_the_log_is_back_repeats_nothing() {
    for mac_first in [false, true] {
        let Some((mut garden, [mut mac, mut phone, mut laptop, mut pad])) = garden() else {
            return;
        };
        let note = mac.write("Plan", "Start\n");
        settle(&mut [&mut mac, &mut phone, &mut laptop, &mut pad]);
        // She has her account already.
        let who = Somebody::new();
        let mut vera = who.device(garden.dir.path(), &garden.proxy.url(), "Vera", "vera");
        register("Vera", &vera);
        let backup = garden.dir.path().join("backup");
        garden.server.backup(&backup);
        let link = mac.new_invite(Role::Editor, None);
        vera.accept(&link);
        mac.sync();
        mac.sync();
        vera.bring(garden.dir.path(), &garden.id);
        settle(&mut [&mut vera, &mut mac, &mut phone, &mut laptop, &mut pad]);
        edit(&mut vera, &note, "Start\nTUESDAY\n");
        settle(&mut [&mut vera, &mut mac, &mut phone, &mut laptop, &mut pad]);
        garden.server.restore(Some(&backup));
        if mac_first {
            let _ = mac.try_sync();
        }
        laptop.stop_and_start();
        let mut all = [&mut laptop, &mut mac, &mut phone, &mut pad, &mut vera];
        assert_eq!(ends_the_same(&mut all, &note), "Start\nTUESDAY\n");
    }
}

/// Someone was taken out after the backup, with a new key. Vera, who may not give keys, is the first
/// who gives the server its log back, and the Mac starts sync again before it does.
#[test]
fn a_key_a_server_lost_reaches_everybody_again() {
    for (editor_first, starts_again) in [(false, false), (true, false), (true, true)] {
        let Some((mut garden, [mut mac, mut phone, mut laptop, mut pad])) = garden() else {
            return;
        };
        let note = mac.write("Plan", "Start\n");
        let (_, mut vera) = vera(&garden, &mut mac);
        let olga = Somebody::new();
        let _ = let_in(&garden, &mut mac, &olga, "Olga", "olga", Role::Editor).unwrap();
        settle(&mut [&mut mac, &mut phone, &mut laptop, &mut pad, &mut vera]);
        let backup = garden.dir.path().join("backup");
        garden.server.backup(&backup);
        mac.team(|e, s, t| e.remove_person(s, t, &olga.account()))
            .unwrap();
        settle(&mut [&mut mac, &mut vera]);
        garden.server.restore(Some(&backup));
        if editor_first {
            let _ = vera.try_sync();
        }
        if starts_again {
            mac.stop_and_start();
        }
        let mut all = [&mut phone, &mut laptop, &mut pad, &mut vera, &mut mac];
        assert_eq!(ends_the_same(&mut all, &note), "Start\n");
    }
}

/// Rita is taken out, or made a reader, and the server forgets it. She goes on writing before the Mac
/// is back, and Vera writes on top or not. Nobody is stopped, and everybody ends with the same.
#[test]
fn who_was_taken_out_and_writes_after_a_restore_stops_nobody() {
    for case in 0..4 {
        let (removed, vera_reads) = (case & 1 == 0, case & 2 == 0);
        let Some((mut garden, [mut mac, mut phone, mut laptop, mut pad])) = garden() else {
            return;
        };
        let note = mac.write("Plan", "Start\n");
        let (_, mut vera) = vera(&garden, &mut mac);
        let who = Somebody::new();
        let mut rita = let_in(&garden, &mut mac, &who, "Rita", "rita", Role::Editor).unwrap();
        settle(&mut [
            &mut mac,
            &mut phone,
            &mut laptop,
            &mut pad,
            &mut vera,
            &mut rita,
        ]);
        let backup = garden.dir.path().join("backup");
        garden.server.backup(&backup);
        mac.team(|e, s, t| match removed {
            true => e.remove_person(s, t, &who.account()),
            false => e.set_role(s, t, &who.account(), Role::Reader),
        })
        .unwrap();
        mac.sync();
        garden.server.restore(Some(&backup));
        edit(&mut rita, &note, "Start\nRITA\n");
        let _ = rita.try_sync();
        if vera_reads {
            let _ = vera.try_sync();
            assert!(vera.body(&note).unwrap().contains("RITA"));
        }
        let more = vera.body(&note).unwrap() + "VERA\n";
        edit(&mut vera, &note, &more);
        let _ = vera.try_sync();
        let mut all = [&mut mac, &mut phone, &mut laptop, &mut pad, &mut vera];
        an_hour_later(&mut all);
        let text = ends_the_same(&mut all, &note);
        assert_eq!(text.matches("VERA").count(), 1, "case {case}: {text}");
        if vera_reads {
            assert_eq!(text.matches("RITA").count(), 1, "case {case}: {text}");
        }
        assert_eq!(garden.log(&mac).head(), garden.log(&vera).head());
    }
}

/// Only Rita, who can read, sees the server put back from an old backup, before it is put back from a
/// newer one that has everything.
#[test]
fn a_reader_between_two_backups_reads_everything_once() {
    for hour in [false, true] {
        let Some((mut garden, [mut mac, mut phone, mut laptop, mut pad])) = garden() else {
            return;
        };
        let note = mac.write("Plan", "Start\n");
        let who = Somebody::new();
        let mut rita = let_in(&garden, &mut mac, &who, "Rita", "rita", Role::Reader).unwrap();
        settle(&mut [&mut mac, &mut phone, &mut laptop, &mut pad, &mut rita]);
        let (old, new) = (garden.dir.path().join("old"), garden.dir.path().join("new"));
        garden.server.backup(&old);
        edit(&mut laptop, &note, "Start\nTUESDAY\n");
        settle(&mut [&mut laptop, &mut mac, &mut phone, &mut pad, &mut rita]);
        garden.server.backup(&new);
        garden.server.restore(Some(&old));
        rita.sync();
        std::thread::sleep(std::time::Duration::from_millis(1100));
        garden.server.restore(Some(&new));
        let mut all = [&mut mac, &mut phone, &mut laptop, &mut pad, &mut rita];
        if hour {
            an_hour_later(&mut all);
        }
        for _ in 0..3 {
            for device in &mut all {
                let _ = device.try_sync();
            }
        }
        an_hour_later(&mut all);
        for _ in 0..3 {
            for device in &mut all {
                let _ = device.try_sync();
            }
        }
        for device in &mut all {
            let text = device.body(&note);
            assert_eq!(text.as_deref(), Some("Start\nTUESDAY\n"), "{}", device.name);
            assert_eq!(device.sync().waiting, 0, "{}", device.name);
        }
    }
}

/// The server comes back from a backup of before the space existed, or empty. Whoever made the space
/// brings it back, also after starting sync again, and nobody else puts another in its place.
#[test]
fn a_space_a_server_lost_whole_comes_back_once() {
    for case in 0..5 {
        let Some(program) = program() else { return };
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path();
        let (mut server, proxy) = Server::behind(&program, &path.join("server"), &[]);
        let (ada, grace) = (Somebody::new(), Somebody::new());
        let mut mac = ada.device(path, &proxy.url(), "Ada", "ada-mac");
        let mut phone = ada.device(path, &proxy.url(), "Ada", "ada-phone");
        let mut laptop = grace.device(path, &proxy.url(), "Grace", "grace-laptop");
        register("Ada", &mac);
        register("Grace", &laptop);
        let backup = path.join("backup");
        server.backup(&backup);
        let id = mac.make(path, "Garden");
        let note = mac.write("Plan", "Start\n");
        mac.sync();
        laptop.accept(&mac.new_invite(Role::Editor, None));
        mac.sync();
        mac.sync();
        phone.bring(path, &id);
        laptop.bring(path, &id);
        settle(&mut [&mut mac, &mut phone, &mut laptop]);
        // The phone sent nothing.
        edit(&mut laptop, &note, "Start\nGRACE\n");
        settle(&mut [&mut mac, &mut phone, &mut laptop]);
        server.restore(Some(&backup));
        match case {
            0 => {}
            1 => mac.stop_and_start(),
            2 => phone.stop_and_start(),
            3 => {
                mac.sync();
                laptop.stop_and_start();
            }
            _ => {
                let space = laptop.space.as_mut().unwrap();
                space.disable_sync().unwrap();
                let made = laptop.engine.set_up(space, &laptop.carrier);
                assert!(matches!(made, Err(SyncError::Gone)), "{made:?}");
                mac.sync();
                let space = laptop.space.as_mut().unwrap();
                laptop.engine.set_up(space, &laptop.carrier).unwrap();
            }
        }
        let mut all = [&mut mac, &mut phone, &mut laptop];
        an_hour_later(&mut all);
        let text = ends_the_same(&mut all, &note);
        assert_eq!(text, "Start\nGRACE\n", "case {case}");
    }
}

/// Rita was taken out and the server forgot it. Vera reads what she wrote since a moment before the
/// log is back: in the same round, or in one that ends in the middle.
#[test]
fn what_was_read_a_moment_before_the_log_is_back_does_not_count() {
    for (cut, compares) in [(false, false), (false, true), (true, false), (true, true)] {
        let Some((mut garden, [mut mac, mut phone, mut laptop, mut pad])) = garden() else {
            return;
        };
        let note = mac.write("Plan", "Start\n");
        let (_, mut vera) = vera(&garden, &mut mac);
        let who = Somebody::new();
        let mut rita = let_in(&garden, &mut mac, &who, "Rita", "rita", Role::Editor).unwrap();
        let mut all = [&mut mac, &mut phone, &mut laptop, &mut pad];
        settle(&mut all);
        settle(&mut [&mut vera, &mut rita]);
        let backup = garden.dir.path().join("backup");
        garden.server.backup(&backup);
        mac.team(|e, s, t| e.remove_person(s, t, &who.account()))
            .unwrap();
        mac.sync();
        garden.server.restore(Some(&backup));
        if !compares {
            vera.sync();
        }
        edit(&mut rita, &note, "Start\nRITA\n");
        rita.sync();
        if cut {
            vera.cut_short();
        } else {
            let _ = mac.try_sync();
            mac.write("Other", "of the mac\n");
            let _ = mac.try_sync();
            // The first answer has the log as it was before the Mac gave it back.
            let first = AtomicBool::new(true);
            garden.proxy.lies(move |what, status, said| {
                let log = what.starts_with("GET") && what.contains("/log") && *status == 200;
                if log && first.swap(false, SeqCst) {
                    let mut answer: serde_json::Value = serde_json::from_slice(said).unwrap();
                    answer["entries"].as_array_mut().unwrap().truncate(1);
                    *said = serde_json::to_vec(&answer).unwrap();
                }
            });
            let _ = vera.try_sync();
            garden.proxy.is_honest();
            let more = vera.body(&note).unwrap() + "VERA\n";
            edit(&mut vera, &note, &more);
        }
        let mut all = [&mut mac, &mut phone, &mut laptop, &mut pad, &mut vera];
        an_hour_later(&mut all);
        let text = ends_the_same(&mut all, &note);
        assert_eq!(text.contains("VERA"), !cut, "{cut} {compares}: {text}");
    }
}

/// Rita wrote, can only read since, and the server went back to before she wrote: nothing of hers
/// waits to be sent.
#[test]
fn who_can_only_read_since_is_up_to_date_after_a_restore() {
    for before in [true, false] {
        let Some((mut garden, [mut mac, mut phone, mut laptop, mut pad])) = garden() else {
            return;
        };
        let note = mac.write("Plan", "Start\n");
        let who = Somebody::new();
        let mut rita = let_in(&garden, &mut mac, &who, "Rita", "rita", Role::Editor).unwrap();
        settle(&mut [&mut mac, &mut phone, &mut laptop, &mut pad, &mut rita]);
        let backup = garden.dir.path().join("backup");
        garden.server.backup(&backup);
        edit(&mut rita, &note, "Start\nRITA\n");
        settle(&mut [&mut rita, &mut mac, &mut phone, &mut laptop, &mut pad]);
        let reads = |mac: &mut Device| {
            mac.team(|e, s, t| e.set_role(s, t, &who.account(), Role::Reader))
                .unwrap();
        };
        if before {
            reads(&mut mac);
            settle(&mut [&mut rita, &mut mac]);
        }
        garden.server.restore(Some(&backup));
        if !before {
            mac.sync();
            reads(&mut mac);
        }
        let mut all = [&mut mac, &mut phone, &mut laptop, &mut pad, &mut rita];
        for _ in 0..3 {
            for device in &mut all {
                let _ = device.try_sync();
            }
        }
        for _ in 0..2 {
            an_hour_later(&mut all);
            for device in &mut all {
                device.sync();
            }
        }
        for device in &mut all {
            assert_eq!(device.body(&note).as_deref(), Some("Start\nRITA\n"));
            assert_eq!(device.sync().lost, 0, "{}", device.name);
        }
    }
}

/// The server lost the space whole. Grace, who had left it, cannot take its place; when Ada, who made
/// it, had left it to her, there is nobody else to bring it back.
#[test]
fn only_who_is_left_alone_makes_a_lost_space_anew() {
    for grace_left in [true, false] {
        let Some(program) = program() else { return };
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path();
        let (mut server, proxy) = Server::behind(&program, &path.join("server"), &[]);
        let (ada, grace) = (Somebody::new(), Somebody::new());
        let mut mac = ada.device(path, &proxy.url(), "Ada", "ada-mac");
        let mut laptop = grace.device(path, &proxy.url(), "Grace", "grace-laptop");
        register("Ada", &mac);
        register("Grace", &laptop);
        let backup = path.join("backup");
        server.backup(&backup);
        let id = mac.make(path, "Garden");
        let note = mac.write("Plan", "Start\n");
        mac.sync();
        laptop.accept(&mac.new_invite(Role::Editor, None));
        mac.sync();
        mac.sync();
        laptop.bring(path, &id);
        settle(&mut [&mut mac, &mut laptop]);
        if grace_left {
            laptop.team(|e, s, t| e.leave(s, t)).unwrap();
            let _ = laptop.try_sync();
            mac.sync();
        } else {
            mac.team(|e, s, t| e.pass_ownership(s, t, &grace.account()))
                .unwrap();
            laptop.sync();
            mac.team(|e, s, t| e.leave(s, t)).unwrap();
            laptop.sync();
            laptop.sync();
        }
        server.restore(Some(&backup));
        let space = laptop.space.as_mut().unwrap();
        space.disable_sync().unwrap();
        let made = laptop.engine.set_up(space, &laptop.carrier);
        let there = if grace_left {
            assert!(matches!(made, Err(SyncError::Gone)), "{made:?}");
            &mut mac
        } else {
            made.unwrap();
            &mut laptop
        };
        there.sync();
        assert_eq!(there.sync().waiting, 0);
        assert_eq!(there.body(&note).as_deref(), Some("Start\n"));
    }
}

/// Ada deletes her account and starts anew with another phrase, on the same server.
#[test]
fn another_account_of_a_person_makes_the_space_anew() {
    let Some(program) = program() else { return };
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    let (_server, proxy) = Server::behind(&program, &path.join("server"), &[]);
    let (ada, anew) = (Somebody::new(), Somebody::new());
    let mut mac = ada.device(path, &proxy.url(), "Ada", "ada-mac");
    register("Ada", &mac);
    mac.make(path, "Garden");
    let note = mac.write("Plan", "Start\n");
    mac.sync();
    let space = mac.space.as_mut().unwrap();
    mac.engine
        .delete_account(&mac.carrier, &mut [&mut *space], true)
        .unwrap();
    if space.sync_device().unwrap().is_some() {
        space.disable_sync().unwrap();
    }
    let mut again = anew.device(path, &proxy.url(), "Ada", "ada-anew");
    register("Ada", &again);
    again.space = mac.space.take();
    let space = again.space.as_mut().unwrap();
    let mut made = again.engine.set_up(space, &again.carrier);
    // The server is still deleting what the other account had.
    for _ in 0..12 {
        let Err(SyncError::Transport(TransportError::Wait { .. })) = made else {
            break;
        };
        std::thread::sleep(Duration::from_secs(5));
        made = again.engine.set_up(space, &again.carrier);
    }
    made.unwrap();
    again.sync();
    assert_eq!(again.sync().waiting, 0);
    assert_eq!(again.body(&note).as_deref(), Some("Start\n"));
}
