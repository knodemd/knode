//! What a dishonest server, a dishonest member or both together try, against the real server:
//! `KNODE_CLOUD_BIN=.../knode-cloud cargo test -p knode-sync --test attacks`.

use std::path::Path;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as BASE64;
use knode_format::{NewNode, NodeId, Provenance, Space};
use knode_sync::keys::{
    InviteRecord, Person, SpaceKey, SpaceKeys, account_code, invite_id, invite_proof,
};
use knode_sync::log::{Entry, Log, LogError};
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
use server::{Server, program};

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
        send_snapshot(&mut laptop, &grace.person(), &id);
        for device in [&mut mac, &mut phone] {
            let Device {
                engine,
                carrier,
                space,
                ..
            } = device;
            engine.compact(space.as_mut().unwrap(), carrier).unwrap();
            let read = device.space().sync_applied().unwrap();
            assert!(read.iter().any(|(d, _)| *d == fake), "it was not read");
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
