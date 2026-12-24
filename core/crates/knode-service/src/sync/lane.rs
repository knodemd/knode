//! One carrier of this device at work: its account, its spaces and the thread that keeps them the
//! same. Each has its own, so one that is slow or does not answer keeps nobody waiting but the
//! spaces that go through it.

use std::collections::{BTreeMap, HashMap};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, TryLockError};
use std::thread;
use std::time::{Duration, Instant};

use knode_format::{ChangeId, MANIFEST_FILE, NodeId, Space, actions};
use knode_sync::keys::{Person, plain_text};
use knode_sync::links::LinkScope;
use knode_sync::teams::{InviteLink, Invited, Standing, read_invite_name};
use knode_sync::{
    Engine, FolderTransport, HttpTransport, Role, SyncError, Teams, Transport, TransportError,
    Usage,
};

use super::{
    COPIES, CarriedSpace, Carrier, Entry, Held, KeptLink, KeptNote, MissingKey, START_OVER,
    STOP_TURN_WAIT, Shared, SyncOptions, SyncState, TURN_WAIT, device_name, failure, no_server,
    now_ms,
};
use crate::protocol::RpcError;
use crate::server::{State, last_change, lock_ignoring_poison};
use crate::sources::pause_all;
use crate::spaces::{SpaceEventKind, captures_now};
use crate::team::{
    ChangeAuthor, CloudStorage, InviteCapture, LinkShows, NewNoteLink, NewTeamInvite, NoteLink,
    SpaceLinkContents, SyncDevice, Team, TeamInvite, TeamPerson,
};

/// The person with their carrier, ready to work.
pub(super) struct Account {
    pub(super) person: Person,
    pub(super) transport: Arc<dyn Transport>,
    /// The same as `transport`, when a server carries the updates.
    pub(super) server: Option<Arc<HttpTransport>>,
    copies: PathBuf,
}

impl Account {
    pub(super) fn connect(
        shared: &Shared,
        carrier: &Carrier,
        person: Person,
        device: &str,
    ) -> Result<Account, SyncError> {
        let mut server = None;
        let transport: Arc<dyn Transport> = match carrier {
            Carrier::Folder { path } => Arc::new(FolderTransport::new(path, &person)),
            Carrier::Cloud { url } => {
                let made = HttpTransport::new(url, copy(&person)?, device, device_name())?;
                server.insert(Arc::new(made)).clone()
            }
        };
        Ok(Account {
            person,
            transport,
            server,
            copies: shared.home.join(COPIES),
        })
    }

    fn engine(&self) -> Result<Engine, SyncError> {
        Ok(Engine::new(copy(&self.person)?).noting_in(&self.copies))
    }
}

fn copy(person: &Person) -> Result<Person, SyncError> {
    Ok(Person::from_phrase(&person.phrase())?)
}

/// What the worker knows of a space besides `sync.json`.
#[derive(Debug, Clone, Default)]
pub(super) struct Progress {
    pub(super) state: Option<SyncState>,
    pub(super) error: Option<String>,
    pub(super) error_kind: Option<String>,
    pub(super) role: Option<String>,
    pub(super) people_waiting: u64,
    pub(super) kept_here: u64,
    pub(super) synced_at: Option<i64>,
    pub(super) to_send: u64,
    pub(super) waiting: u64,
    pub(super) missing: u64,
    pub(super) lost: u64,
    pub(super) missing_files: u64,
    pub(super) refused: Vec<String>,
    pub(super) kept_notes: Vec<KeptNote>,
    pub(super) left_out: u64,
    pub(super) snapshot_refused: Option<String>,
    pub(super) keys_missing: Vec<MissingKey>,
}

#[derive(Default)]
struct Inner {
    account: Option<Arc<Account>>,
    /// Why no space of this carrier syncs: a message and its kind.
    error: Option<(String, Option<String>)>,
    progress: BTreeMap<String, Progress>,
}

enum Wake {
    /// The carrier may have something new.
    Remote,
    /// The person asked, or changed what syncs: do not wait for the next try.
    Now,
    Stop,
}

/// One carrier of this device and the spaces that go through it.
pub(crate) struct Lane {
    shared: Arc<Shared>,
    pub(super) id: String,
    pub(super) carrier: Carrier,
    device: String,
    inner: Mutex<Inner>,
    /// Held for a round, and while what syncs changes, so a space never stops syncing in the
    /// middle of one. Locked before `inner` and before any space.
    work: Mutex<()>,
    /// Tells the round that runs to end soon, for someone who waits for `work`.
    interrupt: Arc<AtomicBool>,
    /// The space that is being worked on with the carrier, by its id.
    at: Mutex<Vec<String>>,
    wake: Mutex<Sender<Wake>>,
    /// How much each space takes on the server and when it was asked, by the id of the space.
    usage: Mutex<HashMap<String, (Instant, Option<Usage>)>>,
    stopping: AtomicBool,
    thread: Mutex<Option<thread::JoinHandle<()>>>,
}

/// Says which space is being worked on until it goes.
struct At<'a>(&'a Lane, String);

impl Drop for At<'_> {
    fn drop(&mut self) {
        let mut at = lock_ignoring_poison(&self.0.at);
        if let Some(n) = at.iter().position(|id| *id == self.1) {
            at.swap_remove(n);
        }
    }
}

impl Lane {
    /// Starts the thread of a carrier. Without an account it reads the secret when there is
    /// something to sync.
    pub(super) fn start(
        state: Arc<State>,
        shared: Arc<Shared>,
        held: &Held,
        account: Option<Account>,
    ) -> io::Result<Arc<Lane>> {
        let (wake, woken) = channel();
        let lane = Arc::new(Lane {
            shared,
            id: held.id.clone(),
            carrier: held.carrier.clone(),
            device: held.device.clone(),
            inner: Mutex::default(),
            work: Mutex::new(()),
            interrupt: Arc::default(),
            at: Mutex::default(),
            wake: Mutex::new(wake),
            usage: Mutex::default(),
            stopping: AtomicBool::new(false),
            thread: Mutex::default(),
        });
        let thread = {
            let lane = lane.clone();
            thread::Builder::new()
                .name("knode-sync".into())
                .spawn(move || work(&state, &lane, &woken))?
        };
        *lock_ignoring_poison(&lane.thread) = Some(thread);
        if let Some(account) = account {
            lane.use_account(account);
        }
        Ok(lane)
    }

    /// Tells the thread to end. Nobody waits for it: what it was writing is in one transaction.
    pub(super) fn halt(&self) {
        self.stopping.store(true, Ordering::SeqCst);
        self.interrupt.store(true, Ordering::SeqCst);
        self.wake(Wake::Stop);
    }

    /// Waits for the thread to end, until `end`.
    pub(super) fn wait(&self, end: Instant) {
        let Some(thread) = lock_ignoring_poison(&self.thread).take() else {
            return;
        };
        while !thread.is_finished() {
            if Instant::now() > end {
                return;
            }
            thread::sleep(Duration::from_millis(10));
        }
        let _ = thread.join();
    }

    fn is_stopping(&self) -> bool {
        self.stopping.load(Ordering::SeqCst)
    }

    fn working_on(&self, id: &str) -> At<'_> {
        lock_ignoring_poison(&self.at).push(id.to_owned());
        At(self, id.to_owned())
    }

    /// Whether something waits for the carrier with this space open.
    pub(super) fn is_on(&self, id: &str) -> bool {
        lock_ignoring_poison(&self.at).iter().any(|at| at == id)
    }

    /// The spaces that go through it.
    pub(super) fn entries(&self) -> Vec<Entry> {
        self.shared.held(&self.id).map_or(Vec::new(), |h| h.spaces)
    }

    pub(super) fn progress_of(&self, id: &str) -> Progress {
        let inner = lock_ignoring_poison(&self.inner);
        inner.progress.get(id).cloned().unwrap_or_default()
    }

    pub(super) fn error(&self) -> Option<(String, Option<String>)> {
        lock_ignoring_poison(&self.inner).error.clone()
    }

    pub(super) fn is_server(&self) -> bool {
        matches!(self.carrier, Carrier::Cloud { .. })
    }

    pub(super) fn try_now(&self) {
        self.wake(Wake::Now);
    }

    /// Waits for its turn to change what syncs, and asks the round that runs to end: what it did
    /// stays done, and the next one goes on from there.
    fn turn(&self) -> Result<MutexGuard<'_, ()>, RpcError> {
        let end = Instant::now() + TURN_WAIT;
        let turn = loop {
            match self.work.try_lock() {
                Ok(turn) => break Some(turn),
                Err(TryLockError::Poisoned(e)) => break Some(e.into_inner()),
                Err(TryLockError::WouldBlock) if Instant::now() > end => break None,
                Err(TryLockError::WouldBlock) => self.interrupt.store(true, Ordering::SeqCst),
            }
            thread::sleep(Duration::from_millis(10));
        };
        self.interrupt.store(false, Ordering::SeqCst);
        turn.ok_or_else(|| failure("sync is busy with a slow carrier: try again in a moment"))
    }

    /// As [`turn`](Self::turn), for someone who stops syncing: a round that waits for a server that
    /// does not answer is not waited for. It finds sync off in the space when it goes on, writes
    /// nothing more and ends; what syncs again takes a whole [`turn`](Self::turn).
    fn brief_turn(&self) -> Option<MutexGuard<'_, ()>> {
        let end = Instant::now() + STOP_TURN_WAIT;
        loop {
            match self.work.try_lock() {
                Ok(turn) => return Some(turn),
                Err(TryLockError::Poisoned(e)) => return Some(e.into_inner()),
                Err(TryLockError::WouldBlock) if Instant::now() > end => return None,
                Err(TryLockError::WouldBlock) => self.interrupt.store(true, Ordering::SeqCst),
            }
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn wake(&self, wake: Wake) {
        let _ = lock_ignoring_poison(&self.wake).send(wake);
    }

    /// The account, reading its secret the first time.
    fn account(self: &Arc<Self>) -> Result<Arc<Account>, RpcError> {
        if let Some(account) = &lock_ignoring_poison(&self.inner).account {
            return Ok(account.clone());
        }
        let person = self.shared.person()?;
        let account = Account::connect(&self.shared, &self.carrier, person, &self.device)?;
        Ok(self.use_account(account))
    }

    fn use_account(self: &Arc<Self>, account: Account) -> Arc<Account> {
        let account = Arc::new(account);
        let mut inner = lock_ignoring_poison(&self.inner);
        if let Some(there) = &inner.account {
            return there.clone();
        }
        inner.account = Some(account.clone());
        drop(inner);
        self.listen(account.transport.clone());
        account
    }

    /// Listens to the carrier in a thread of its own, which nobody waits for: a server may take
    /// a while to let go of it. It holds no space.
    fn listen(self: &Arc<Self>, transport: Arc<dyn Transport>) {
        let lane = Arc::downgrade(self);
        let options = self.shared.options.clone();
        let _ = thread::Builder::new()
            .name("knode-sync-listen".into())
            .spawn(move || {
                let mut wait = options.backoff;
                loop {
                    let heard = transport.listen(options.listen);
                    let Some(lane) = lane.upgrade() else {
                        break;
                    };
                    if lane.is_stopping() {
                        break;
                    }
                    if heard.is_ok() {
                        wait = options.backoff;
                        lane.wake(Wake::Remote);
                        continue;
                    }
                    drop(lane);
                    thread::sleep(wait);
                    wait = (wait * 2).min(options.max_backoff);
                }
            });
    }

    /// The spaces the carrier has for the person.
    pub(super) fn carried(self: &Arc<Self>) -> Result<Vec<CarriedSpace>, RpcError> {
        let account = self.account()?;
        let engine = account.engine()?;
        let here = self.entries();
        let mut out = Vec::new();
        for remote in account.transport.spaces()? {
            let (name, role, error) = match engine.look(&remote, &*account.transport) {
                Ok(space) => (
                    plain_text(&space.name),
                    space.role.as_str().to_owned(),
                    None,
                ),
                Err(_) if remote.waiting => Default::default(),
                Err(e) if e.is_temporary() => return Err(e.into()),
                Err(e) => (
                    String::new(),
                    String::new(),
                    Some(plain_text(&e.to_string())),
                ),
            };
            out.push(CarriedSpace {
                carrier: self.id.clone(),
                name,
                role,
                waiting: remote.waiting,
                refused: false,
                error,
                space: here
                    .iter()
                    .find(|e| e.id == remote.id)
                    .map(|e| e.path.clone()),
                id: remote.id,
            });
        }
        let refusals = match account.transport.teams() {
            Some(teams) => teams.refusals()?,
            None => Vec::new(),
        };
        out.extend(refusals.into_iter().map(|id| CarriedSpace {
            space: here.iter().find(|e| e.id == id).map(|e| e.path.clone()),
            id,
            carrier: self.id.clone(),
            name: String::new(),
            role: String::new(),
            waiting: false,
            refused: true,
            error: None,
        }));
        Ok(out)
    }

    fn change_spaces(&self, change: impl FnOnce(&mut Vec<Entry>)) -> Result<(), RpcError> {
        self.shared
            .change(&self.id, |held| change(&mut held.spaces))
    }

    /// Starts syncing a space of this device.
    pub(super) fn add(self: &Arc<Self>, path: &Path) -> Result<(), RpcError> {
        let account = self.account()?;
        let _work = self.turn()?;
        let path = std::fs::canonicalize(path)
            .map_err(|_| knode_format::Error::NotASpace(path.to_path_buf()))?;
        let mut space = Space::open(&path)?;
        let id = space.manifest().id.clone();
        let there = self.entries().into_iter().find(|e| e.id == id);
        match there {
            Some(there) if there.path == path => return Ok(()),
            // The package was moved: what it knows of sync went with it.
            Some(there) if !there.path.exists() && space.sync_device()?.is_some() => {}
            Some(there) if there.path.exists() => {
                return Err(failure(format!(
                    "another copy of this space already syncs on this device: {}",
                    there.path.display()
                )));
            }
            _ => {
                // What is left of another account, or of a copy of the package.
                space.disable_sync()?;
                account.engine()?.set_up(&mut space, &*account.transport)?;
                if space.capture_among_others()?.is_some() {
                    pause_all(&mut space)?;
                }
            }
        }
        let done = self.change_spaces(|spaces| {
            spaces.retain(|e| e.id != id);
            spaces.push(Entry {
                id: id.clone(),
                path,
            });
        });
        if let Err(e) = done {
            // The carrier was stopped meanwhile.
            space.disable_sync()?;
            return Err(e);
        }
        lock_ignoring_poison(&self.inner).progress.remove(&id);
        self.wake(Wake::Now);
        Ok(())
    }

    /// Makes a package at `path` for a space the carrier has and starts syncing it.
    pub(super) fn bring(self: &Arc<Self>, id: &str, path: &Path) -> Result<(), RpcError> {
        let account = self.account()?;
        let remote = account
            .transport
            .spaces()?
            .into_iter()
            .find(|s| s.id == id)
            .ok_or(TransportError::NotFound)?;
        let name = account.engine()?.look(&remote, &*account.transport)?.name;
        // One left empty by a try that was cut short is as good as a new one.
        if !is_left_empty(path, id) {
            drop(Space::create_with_id(path, &name, id)?);
        }
        self.add(path).inspect_err(|_| {
            // Made just now, and empty.
            let _ = std::fs::remove_dir_all(path);
        })
    }

    /// Stops syncing a space here. Its content stays, here and on the carrier.
    pub(super) fn remove(&self, path: &Path) -> Result<(), RpcError> {
        let _work = self.brief_turn();
        let path = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let entry = self
            .entries()
            .into_iter()
            .find(|e| e.path == path)
            .ok_or_else(|| failure(format!("{} does not sync here", path.display())))?;
        if path.exists() {
            Space::open(&path)?.disable_sync()?;
        }
        self.change_spaces(|spaces| spaces.retain(|e| e.id != entry.id))?;
        lock_ignoring_poison(&self.inner).progress.remove(&entry.id);
        Ok(())
    }

    /// Stops every space and ends. The spaces keep their content, here and on the carrier.
    pub(super) fn close(&self, sign_out: bool) {
        let _work = self.brief_turn();
        for entry in self.entries() {
            let stopped = Space::open(&entry.path).and_then(|mut space| space.disable_sync());
            if let Err(e) = stopped {
                eprintln!("Knode Service: sync of {}: {e}", entry.path.display());
            }
        }
        self.halt();
        let account = lock_ignoring_poison(&self.inner).account.clone();
        if let Some(server) = account.and_then(|a| a.server.clone())
            && sign_out
        {
            // So the server does not list a device that is not there any more. Nobody waits for
            // a server that does not answer.
            let device = self.device.clone();
            let _ = thread::Builder::new()
                .name("knode-sync-sign-out".into())
                .spawn(move || server.sign_out(&device));
        }
    }

    /// Deletes the account of the person from the server. What syncs through it has to stop next.
    pub(super) fn delete_account(self: &Arc<Self>, anyway: bool) -> Result<(), RpcError> {
        let account = self.account()?;
        let _work = self.turn()?;
        let (mut here, mut at) = (Vec::new(), Vec::new());
        for entry in self.entries() {
            // One that cannot be opened is not here.
            if let Ok(space) = Space::open(&entry.path) {
                at.push(self.working_on(&entry.id));
                here.push(space);
            }
        }
        let mut here: Vec<&mut Space> = here.iter_mut().collect();
        let mut engine = account.engine()?;
        Ok(engine.delete_account(&*account.transport, &mut here, anyway)?)
    }

    /// Brings the file of an attachment that is not on this device. Returns whether the carrier
    /// has it.
    pub(crate) fn fetch(self: &Arc<Self>, path: &Path, hash: &str) -> Result<bool, RpcError> {
        let account = self.account()?;
        let path = std::fs::canonicalize(path)
            .map_err(|_| knode_format::Error::NotASpace(path.to_path_buf()))?;
        if !self.entries().iter().any(|e| e.path == path) {
            return Err(failure(format!("{} does not sync here", path.display())));
        }
        let mut space = Space::open(&path)?;
        // Whoever moves the space to another carrier waits for this.
        let _at = self.working_on(&space.manifest().id);
        let there = account
            .engine()?
            .fetch_blob(&mut space, &*account.transport, hash)?;
        let missing = space.missing_blobs()?.len() as u64;
        if let Some(p) = lock_ignoring_poison(&self.inner)
            .progress
            .get_mut(&space.manifest().id)
        {
            p.missing_files = missing;
        }
        Ok(there)
    }

    /// Notes that the person was told of these copies of notes erased elsewhere.
    pub(crate) fn kept_seen(&self, path: &Path, ids: &[NodeId]) -> Result<(), RpcError> {
        let mut space = Space::open(path)?;
        space.sync_kept_seen(ids)?;
        self.progress(&space.manifest().id, |p| {
            p.kept_notes.retain(|note| !ids.contains(&note.id));
        });
        Ok(())
    }

    // ---- people ----

    /// Works on a space that syncs here, while no round runs.
    fn on<T>(
        self: &Arc<Self>,
        path: &Path,
        act: impl FnOnce(&mut Engine, &mut Space, &dyn Transport) -> Result<T, SyncError>,
    ) -> Result<T, RpcError> {
        let account = self.account()?;
        let path = self.synced(path)?;
        let _work = self.turn()?;
        let mut space = Space::open(&path)?;
        let _at = self.working_on(&space.manifest().id);
        let done = act(&mut account.engine()?, &mut space, &*account.transport)?;
        self.wake(Wake::Now);
        Ok(done)
    }

    /// The path of a space, if it syncs here.
    fn synced(&self, path: &Path) -> Result<PathBuf, RpcError> {
        let path = std::fs::canonicalize(path)
            .map_err(|_| knode_format::Error::NotASpace(path.to_path_buf()))?;
        match self.entries().iter().any(|e| e.path == path) {
            true => Ok(path),
            false => Err(failure(format!("{} does not sync here", path.display()))),
        }
    }

    fn server(self: &Arc<Self>) -> Result<Arc<HttpTransport>, RpcError> {
        let server = self.account()?.server.clone();
        server.ok_or_else(no_server)
    }

    /// Who is in a space. Asks the carrier when it can, and says what is known when it cannot.
    pub(crate) fn team(self: &Arc<Self>, path: &Path) -> Result<Team, RpcError> {
        let account = self.account()?;
        let path = self.synced(path)?;
        let engine = account.engine()?;
        let mut space = Space::open(&path)?;
        // A round that runs learns the same.
        if let Ok(_work) = self.work.try_lock() {
            let _at = self.working_on(&space.manifest().id);
            match engine.refresh_people(&mut space, &*account.transport) {
                Err(SyncError::Team { .. }) | Ok(()) => {}
                Err(e) if e.is_temporary() => {}
                Err(e) => return Err(e.into()),
            }
        }
        Ok(Team {
            id: space.manifest().id.clone(),
            role: engine.my_role(&space)?.as_str().to_owned(),
            people: engine
                .people(&space)?
                .into_iter()
                .map(|p| TeamPerson {
                    account: p.account,
                    name: p.name,
                    code: p.code,
                    known_as: p.known_as,
                    role: p.role.map(|r| r.as_str().to_owned()),
                    waiting: p.standing == Standing::Waiting,
                    you: p.you,
                })
                .collect(),
        })
    }

    pub(crate) fn invite(
        self: &Arc<Self>,
        path: &Path,
        role: &str,
        expires_in: Option<i64>,
    ) -> Result<NewTeamInvite, RpcError> {
        let role = read_role(role)?;
        let (made, capture, paused_sources) = self.on(path, |engine, space, carrier| {
            let before = captures_now(space)?;
            let made = engine.invite(space, carrier, role, expires_in)?;
            let capture = match (before, captures_now(space)?) {
                (_, true) => InviteCapture::On,
                (true, false) => InviteCapture::Stopped,
                (false, false) => InviteCapture::Off,
            };
            let paused = match made.first {
                true => pause_all(space)?,
                false => Vec::new(),
            };
            Ok((made, capture, paused))
        })?;
        Ok(NewTeamInvite {
            link: made.link,
            invite: made.invite.into(),
            capture,
            paused_sources,
        })
    }

    pub(crate) fn invites(self: &Arc<Self>, path: &Path) -> Result<Vec<TeamInvite>, RpcError> {
        let account = self.account()?;
        let space = Space::open(self.synced(path)?)?;
        let found = account.engine()?.invites(&space, &*account.transport)?;
        Ok(found.into_iter().map(TeamInvite::from).collect())
    }

    pub(crate) fn cancel_invite(self: &Arc<Self>, path: &Path, id: &str) -> Result<(), RpcError> {
        let id = read_invite_name(id)
            .ok_or_else(|| RpcError::invalid_params("that is not the id of an invitation"))?;
        self.on(path, |engine, space, carrier| {
            engine.cancel_invite(space, carrier, &id)
        })
    }

    /// What an invitation of this server is for.
    pub(super) fn look_at_invite(self: &Arc<Self>, link: &InviteLink) -> Result<Invited, RpcError> {
        let account = self.account()?;
        Ok(account
            .engine()?
            .look_at_invite(link, &*account.transport)?)
    }

    pub(super) fn accept_invite(self: &Arc<Self>, link: &InviteLink) -> Result<Invited, RpcError> {
        let account = self.account()?;
        Ok(account.engine()?.accept_invite(link, &*account.transport)?)
    }

    /// Says no to someone who waits.
    pub(crate) fn refuse(self: &Arc<Self>, path: &Path, account: &str) -> Result<Team, RpcError> {
        self.on(path, |engine, space, carrier| {
            engine.refuse(space, carrier, account)
        })?;
        self.team(path)
    }

    /// Deletes a space from the server and stops syncing it here.
    pub(super) fn delete_space(
        self: &Arc<Self>,
        path: &Path,
        name: &str,
        anyway: bool,
    ) -> Result<(), RpcError> {
        self.on(path, |engine, space, carrier| {
            engine.delete_space(space, carrier, name, anyway)
        })?;
        self.remove(path)
    }

    pub(crate) fn let_in(
        self: &Arc<Self>,
        path: &Path,
        account: &str,
        role: &str,
    ) -> Result<Team, RpcError> {
        let role = read_role(role)?;
        self.on(path, |engine, space, carrier| {
            engine.let_in(space, carrier, account, role)
        })?;
        self.team(path)
    }

    pub(crate) fn set_role(
        self: &Arc<Self>,
        path: &Path,
        account: &str,
        role: &str,
    ) -> Result<Team, RpcError> {
        let role = read_role(role)?;
        self.on(path, |engine, space, carrier| {
            engine.set_role(space, carrier, account, role)
        })?;
        self.team(path)
    }

    pub(crate) fn remove_person(
        self: &Arc<Self>,
        path: &Path,
        account: &str,
    ) -> Result<Team, RpcError> {
        if self.account()?.person.account_id() == account {
            return Err(RpcError::invalid_params(
                "that is you: use team.leave to leave the space",
            ));
        }
        self.on(path, |engine, space, carrier| {
            engine.remove_person(space, carrier, account)
        })?;
        self.team(path)
    }

    /// Locks what comes next with a new key.
    pub(crate) fn change_key(self: &Arc<Self>, path: &Path) -> Result<Team, RpcError> {
        self.on(path, |engine, space, carrier| {
            engine.change_key(space, carrier)
        })?;
        self.team(path)
    }

    /// Leaves a space. Its copy stays on this device, does not sync any more and can be changed.
    pub(super) fn leave(self: &Arc<Self>, path: &Path) -> Result<(), RpcError> {
        self.on(path, |engine, space, carrier| engine.leave(space, carrier))?;
        self.remove(path)
    }

    pub(crate) fn pass_ownership(
        self: &Arc<Self>,
        path: &Path,
        account: &str,
    ) -> Result<Team, RpcError> {
        self.on(path, |engine, space, carrier| {
            engine.pass_ownership(space, carrier, account)
        })?;
        self.team(path)
    }

    /// Who made some changes, by the signature that brought them.
    pub(crate) fn authors(
        self: &Arc<Self>,
        path: &Path,
        changes: &[ChangeId],
    ) -> Result<Vec<ChangeAuthor>, RpcError> {
        let account = self.account()?;
        let space = Space::open(self.synced(path)?)?;
        let me = account.person.account_id();
        let found = account.engine()?.authors(&space, changes)?;
        Ok(found
            .into_iter()
            .map(|(change, account, name)| ChangeAuthor {
                change,
                you: account == me,
                account,
                name,
            })
            .collect())
    }

    // ---- read-only links ----

    pub(super) fn share(
        self: &Arc<Self>,
        path: &Path,
        node: NodeId,
        expires_in: Option<i64>,
    ) -> Result<NewNoteLink, RpcError> {
        let account = self.account()?;
        // The note need not be in a space that syncs: the link holds a copy of its text.
        let space = Space::open(path)?;
        let title = space
            .get_node(&node)?
            .ok_or(knode_format::Error::NotFound(node))?
            .title;
        let made = account
            .engine()?
            .share_note(&space, &*account.transport, &node, expires_in)?;
        let kept = KeptLink {
            id: made.id.clone(),
            shows: LinkShows::Note,
            title,
            space: path.to_owned(),
            node: Some(node),
        };
        self.shared.change(&self.id, |held| held.links.push(kept))?;
        Ok(NewNoteLink {
            id: made.id,
            link: made.link,
        })
    }

    pub(super) fn share_space(
        self: &Arc<Self>,
        path: &Path,
        scope: &LinkScope,
        expires_in: Option<i64>,
    ) -> Result<(NewNoteLink, SpaceLinkContents), RpcError> {
        let account = self.account()?;
        let space = Space::open(path)?;
        let (made, contents) =
            account
                .engine()?
                .share_space(&space, &*account.transport, scope, expires_in)?;
        let kept = KeptLink {
            id: made.id.clone(),
            shows: match scope.project {
                Some(_) => LinkShows::Project,
                None => LinkShows::Space,
            },
            title: contents.name.clone(),
            space: path.to_owned(),
            node: scope.project,
        };
        self.shared.change(&self.id, |held| held.links.push(kept))?;
        let made = NewNoteLink {
            id: made.id,
            link: made.link,
        };
        Ok((made, contents.into()))
    }

    pub(crate) fn shared(self: &Arc<Self>) -> Result<Vec<NoteLink>, RpcError> {
        let account = self.account()?;
        let found = teams(&account)?.shared()?;
        let kept = self.shared.held(&self.id).map_or(Vec::new(), |h| h.links);
        // Links outlive what they show, and the person should know.
        let mut spaces: HashMap<PathBuf, Option<Space>> = HashMap::new();
        let mut is_deleted = |kept: &KeptLink| {
            let space = spaces.entry(kept.space.clone());
            let space = space.or_insert_with(|| Space::open(&kept.space).ok());
            let (Some(node), Some(space)) = (kept.node, space) else {
                return false;
            };
            matches!(space.get_node(&node), Ok(None))
        };
        let of = |id: &str| kept.iter().find(|k| k.id == id);
        Ok(found
            .into_iter()
            .map(|link| {
                let kept = of(&link.id);
                NoteLink {
                    carrier: self.id.clone(),
                    shows: kept.map(|k| k.shows),
                    deleted: kept.is_some_and(&mut is_deleted),
                    title: kept.map(|k| k.title.clone()),
                    space: kept.map(|k| k.space.clone()),
                    node: kept.and_then(|k| k.node),
                    id: link.id,
                    created_at: link.created_at,
                    expires_at: link.expires_at,
                }
            })
            .collect())
    }

    pub(crate) fn unshare(self: &Arc<Self>, id: &str) -> Result<(), RpcError> {
        let account = self.account()?;
        teams(&account)?.unshare(id)?;
        self.shared
            .change(&self.id, |held| held.links.retain(|l| l.id != id))
    }

    // ---- the account on a server ----

    /// How much a space takes on the server, asked now. `None` when the server does not say.
    pub(crate) fn cloud_storage(
        self: &Arc<Self>,
        path: &Path,
    ) -> Result<Option<CloudStorage>, RpcError> {
        let Some(id) = manifest_id(path) else {
            return Ok(None);
        };
        let account = self.account()?;
        self.ask_usage(&account, &id)?;
        Ok(self.known_storage(&id))
    }

    /// The same as the server last said it, asking nobody.
    pub(crate) fn known_storage(&self, id: &str) -> Option<CloudStorage> {
        let usage = lock_ignoring_poison(&self.usage).get(id)?.1?;
        let Carrier::Cloud { url } = &self.carrier else {
            return None;
        };
        Some(CloudStorage::new(url.clone(), &usage))
    }

    fn ask_usage(&self, account: &Account, id: &str) -> Result<(), RpcError> {
        let Some(teams) = account.transport.teams() else {
            return Ok(());
        };
        let found = teams.usage(id);
        let mut kept = lock_ignoring_poison(&self.usage);
        let before = kept.get(id).and_then(|(_, usage)| *usage);
        // Also when it failed, so that a server that does not answer is not asked all the time.
        let usage = found.as_ref().map_or(before, |usage| *usage);
        kept.insert(id.to_owned(), (Instant::now(), usage));
        found?;
        Ok(())
    }

    /// Asks again how much a space takes, now and then.
    fn keep_usage(&self, account: &Account, id: &str) {
        let asked = lock_ignoring_poison(&self.usage).get(id).map(|k| k.0);
        if asked.is_none_or(|at| at.elapsed() > USAGE_AGAIN) {
            let _ = self.ask_usage(account, id);
        }
    }

    pub(crate) fn devices(self: &Arc<Self>) -> Result<Vec<SyncDevice>, RpcError> {
        let found = self.server()?.devices()?;
        Ok(found
            .into_iter()
            .map(|d| SyncDevice {
                id: d.id,
                name: d.name,
                created_at: d.created_at,
                last_seen_at: d.last_seen_at,
                current: d.current,
            })
            .collect())
    }

    pub(crate) fn sign_out(self: &Arc<Self>, device: &str) -> Result<(), RpcError> {
        if self.device == device {
            return Err(RpcError::invalid_params(
                "that is this device: use sync.remove_carrier or sync.stop to stop sync here",
            ));
        }
        Ok(self.server()?.sign_out(device)?)
    }

    /// The name the others see, after changing it if there is a new one.
    pub(crate) fn name(self: &Arc<Self>, new: Option<&str>) -> Result<String, RpcError> {
        let server = self.server()?;
        if let Some(new) = new {
            server.rename_me(new)?;
        }
        Ok(server.my_name()?)
    }

    fn progress(&self, id: &str, change: impl FnOnce(&mut Progress)) {
        let mut inner = lock_ignoring_poison(&self.inner);
        change(inner.progress.entry(id.to_owned()).or_default());
    }
}

/// How long what a server said of the size of a space is good for.
const USAGE_AGAIN: Duration = Duration::from_secs(10 * 60);

fn read_role(role: &str) -> Result<Role, RpcError> {
    Role::parse(role).ok_or_else(|| {
        RpcError::invalid_params(format!(
            "{role:?} is not a role: owner, admin, editor or reader"
        ))
    })
}

fn teams(account: &Account) -> Result<&dyn Teams, RpcError> {
    account.transport.teams().ok_or_else(no_server)
}

/// A space the worker keeps open between rounds.
struct Open {
    space: Space,
    /// The manifest when it was last read: a rename changes nothing else.
    manifest: Option<std::time::SystemTime>,
    failures: u32,
    next: Instant,
    due: bool,
    /// It is not on the carrier any more for this person.
    over: bool,
    checked: Instant,
}

fn manifest_time(path: &Path) -> Option<std::time::SystemTime> {
    std::fs::metadata(path.join(MANIFEST_FILE))
        .and_then(|m| m.modified())
        .ok()
}

fn work(state: &State, lane: &Arc<Lane>, woken: &Receiver<Wake>) {
    let mut open: HashMap<String, Open> = HashMap::new();
    let mut engine: Option<Engine> = None;
    let mut account_retry = (0u32, Instant::now());
    loop {
        let mut wakes = Vec::new();
        if !lane.entries().is_empty() {
            match woken.recv_timeout(lane.shared.options.every) {
                Ok(wake) => wakes.push(wake),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
        } else {
            open.clear();
            match woken.recv() {
                Ok(wake) => wakes.push(wake),
                Err(_) => return,
            }
        }
        wakes.extend(woken.try_iter());
        if wakes.iter().any(|w| matches!(w, Wake::Stop)) || lane.is_stopping() {
            return;
        }
        let now = wakes.iter().any(|w| matches!(w, Wake::Now));
        let remote = wakes.iter().any(|w| matches!(w, Wake::Remote));

        let entries = lane.entries();
        open.retain(|id, o| {
            entries
                .iter()
                .any(|e| e.id == *id && e.path == o.space.path())
        });
        if entries.is_empty() || (!now && Instant::now() < account_retry.1) {
            continue;
        }
        let account = match lane.account() {
            Ok(account) => {
                account_retry = (0, Instant::now());
                lock_ignoring_poison(&lane.inner).error = None;
                account
            }
            Err(e) => {
                account_retry = (
                    account_retry.0 + 1,
                    Instant::now() + wait_after(&lane.shared.options, account_retry.0),
                );
                let kind = e.kind().map(str::to_owned);
                lock_ignoring_poison(&lane.inner).error = Some((e.message, kind));
                continue;
            }
        };
        let engine = match &mut engine {
            Some(engine) => engine,
            None => match account.engine() {
                // Others may interrupt this one.
                Ok(made) => engine.insert(made.stopping_with(lane.interrupt.clone())),
                Err(e) => {
                    let e = RpcError::from(e);
                    let kind = e.kind().map(str::to_owned);
                    lock_ignoring_poison(&lane.inner).error = Some((e.message, kind));
                    continue;
                }
            },
        };
        for entry in entries {
            if lane.is_stopping() {
                return;
            }
            let _work = lock_ignoring_poison(&lane.work);
            // Whoever interrupted the last one has had their turn.
            lane.interrupt.store(false, Ordering::SeqCst);
            if lane.is_stopping() {
                return;
            }
            // It may have stopped syncing since the list was made.
            if !lane.entries().iter().any(|e| e.id == entry.id) {
                continue;
            }
            let _at = lane.working_on(&entry.id);
            one(
                state, lane, &account, engine, &mut open, &entry, now, remote,
            );
            lane.keep_usage(&account, &entry.id);
        }
    }
}

fn wait_after(options: &SyncOptions, failures: u32) -> Duration {
    options
        .backoff
        .saturating_mul(1 << failures.min(16))
        .min(options.max_backoff)
}

/// Looks at one space, and runs a round when there is a reason to.
#[allow(clippy::too_many_arguments)]
fn one(
    state: &State,
    lane: &Lane,
    account: &Account,
    engine: &mut Engine,
    open: &mut HashMap<String, Open>,
    entry: &Entry,
    now: bool,
    remote: bool,
) {
    let id = &entry.id;
    // Another package may be at the path now.
    let same = |o: &Open| manifest_id(&entry.path).as_deref() == Some(&o.space.manifest().id);
    if open.get(id).is_some_and(|o| !same(o)) {
        open.remove(id);
    }
    if !open.contains_key(id) {
        match open_space(entry) {
            Ok(space) => {
                open.insert(
                    id.clone(),
                    Open {
                        space,
                        manifest: None,
                        failures: 0,
                        next: Instant::now(),
                        due: true,
                        over: false,
                        checked: Instant::now(),
                    },
                );
            }
            Err(message) => {
                lane.progress(id, |p| {
                    p.state = Some(SyncState::Failed);
                    p.error = Some(message);
                });
                return;
            }
        }
    }
    let Some(o) = open.get_mut(id) else { return };
    let manifest = manifest_time(&entry.path);
    o.due |= now || remote || manifest != o.manifest || o.space.has_local_changes().unwrap_or(true);
    if !o.due || (!now && Instant::now() < o.next) {
        return;
    }
    // One that is over is asked about from time to time, without a word.
    if !o.over {
        lane.progress(id, |p| p.state = Some(SyncState::Syncing));
    }
    if o.checked.elapsed() >= START_OVER {
        o.checked = Instant::now();
        let _ = engine.start_over(&mut o.space, &*account.transport);
    }
    let mark = last_change(&o.space).unwrap_or(0);
    let name = state_name(&entry.path);
    let alone = o.space.capture_among_others().is_ok_and(|o| o.is_none());
    let done = engine.sync(&mut o.space, &*account.transport);
    if alone && o.space.capture_among_others().is_ok_and(|o| o.is_some()) {
        // Someone came in, invited from another device.
        if let Err(e) = pause_all(&mut o.space) {
            eprintln!("Knode Service: {}: {e}", entry.path.display());
        }
        state.reroute(&o.space);
    }
    // Even a round that failed may have applied something before.
    announce(state, &entry.path, &o.space, mark, name.as_deref());
    let (to_send, waiting) = o.space.sync_waiting().unwrap_or_default();
    let missing = o.space.missing_blobs().map_or(0, |m| m.len() as u64);
    match done {
        Ok(report) => {
            o.failures = 0;
            o.over = false;
            o.next = Instant::now();
            o.due = false;
            o.manifest = manifest;
            let mut refused: Vec<String> = report
                .refused
                .iter()
                .map(|r| format!("update {} of device {}: {}", r.seq, r.device, r.reason))
                .collect();
            refused.extend(
                report
                    .files_refused
                    .iter()
                    .map(|(hash, reason)| format!("file {hash}: {reason}")),
            );
            refused.truncate(10);
            let still_refused = Engine::has_refused(&o.space).unwrap_or(true);
            let role = engine.my_role(&o.space).ok();
            let people_waiting = engine.people(&o.space).map_or(0, |people| {
                people
                    .iter()
                    .filter(|p| p.standing == Standing::Waiting)
                    .count() as u64
            });
            let snapshot_waits = Engine::has_snapshot_refused(&o.space).unwrap_or(false);
            let kept_notes = o.space.sync_kept().unwrap_or_default();
            let kept_notes = kept_notes
                .into_iter()
                .map(|(id, title)| KeptNote { id, title })
                .collect();
            let names = match report.keys_missing.is_empty() {
                true => Vec::new(),
                false => engine.people(&o.space).unwrap_or_default(),
            };
            let keys_missing: Vec<MissingKey> = report
                .keys_missing
                .iter()
                .map(|key| MissingKey {
                    epoch: key.epoch,
                    name: names
                        .iter()
                        .find(|p| p.account == key.made_by)
                        .map(|p| p.name.clone())
                        .unwrap_or_default(),
                    made_by: key.made_by.clone(),
                })
                .collect();
            lane.progress(id, |p| {
                p.keys_missing = keys_missing;
                p.error = None;
                p.error_kind = None;
                p.role = role.map(|r| r.as_str().to_owned());
                p.people_waiting = people_waiting;
                p.kept_here = report.kept_here;
                p.synced_at = Some(now_ms());
                p.to_send = to_send;
                p.waiting = waiting;
                p.missing = report.missing;
                p.lost = report.lost;
                p.missing_files = missing;
                p.kept_notes = kept_notes;
                p.left_out = report.left_out;
                p.snapshot_refused = report.snapshot_refused.or(p.snapshot_refused.take());
                if !snapshot_waits {
                    p.snapshot_refused = None;
                }
                // A quiet round does not hide what an earlier one refused until it is tried
                // again.
                if !refused.is_empty() || report.received > 0 || !still_refused {
                    p.refused = refused;
                }
                let whole = p.waiting + p.missing + p.lost == 0
                    && p.refused.is_empty()
                    && p.keys_missing.is_empty();
                p.state = Some(match whole {
                    true => SyncState::UpToDate,
                    false => SyncState::Incomplete,
                });
            });
        }
        // It goes on after whoever asked for it.
        Err(SyncError::Stopped) => lane.progress(id, |p| p.state = Some(SyncState::Waiting)),
        Err(e) => {
            // Offline is not news about a space that was over.
            o.over = e.is_over() || (o.over && e.is_temporary());
            let wait = match o.over {
                true => lane.shared.options.max_backoff,
                false => wait_after(&lane.shared.options, o.failures),
            };
            o.failures += 1;
            o.next = Instant::now() + wait.max(e.wait().unwrap_or_default());
            if o.over && e.is_temporary() {
                return;
            }
            let state = match e.is_temporary() {
                _ if o.over => SyncState::Gone,
                true => SyncState::Offline,
                false => SyncState::Failed,
            };
            let e = RpcError::from(e);
            lane.progress(id, |p| {
                p.state = Some(state);
                p.error_kind = e.kind().map(str::to_owned);
                p.error = Some(e.message);
                p.to_send = to_send;
                p.waiting = waiting;
                p.missing_files = missing;
            });
        }
    }
}

/// Whether at `path` there is only what [`Lane::bring`] makes first: a space with that id
/// and nothing in it.
fn is_left_empty(path: &Path, id: &str) -> bool {
    manifest_id(path).as_deref() == Some(id)
        && Space::open(path).is_ok_and(|space| {
            space.sync_device().is_ok_and(|d| d.is_none())
                && space.recent(1).is_ok_and(|n| n.is_empty())
                && space.changes(1, None).is_ok_and(|c| c.is_empty())
        })
}

fn manifest_id(path: &Path) -> Option<String> {
    let bytes = std::fs::read(path.join(MANIFEST_FILE)).ok()?;
    let value: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    Some(value["id"].as_str()?.to_owned())
}

fn state_name(path: &Path) -> Option<String> {
    let bytes = std::fs::read(path.join(MANIFEST_FILE)).ok()?;
    let value: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    Some(value["name"].as_str()?.to_owned())
}

fn open_space(entry: &Entry) -> Result<Space, String> {
    let space = Space::open(&entry.path).map_err(|e| e.to_string())?;
    if space.manifest().id != entry.id {
        return Err(format!(
            "the space at {} is not the one that syncs",
            entry.path.display()
        ));
    }
    match space.sync_device() {
        Ok(Some(_)) => Ok(space),
        // It stopped in the middle, and the engine goes on from there.
        Ok(None) if space.starts_sync_again().unwrap_or(false) => Ok(space),
        Ok(None) => Err("sync is off inside the space: stop syncing it and add it again".into()),
        Err(e) => Err(e.to_string()),
    }
}

/// Tells the clients, the index and the live Markdown folder what a round wrote.
fn announce(state: &State, path: &Path, synced: &Space, mark: ChangeId, name: Option<&str>) {
    let Some(shared) = state.open_space(path) else {
        return;
    };
    let mut shared = lock_ignoring_poison(&shared);
    let new_name = state_name(path);
    if new_name.as_deref() != name
        && let Some(new_name) = new_name
    {
        if let Err(e) = shared.rename(&new_name) {
            eprintln!("Knode Service: {}: {e}", path.display());
        }
        state.notify_space(&shared, SpaceEventKind::Renamed, |e| {
            e.name = Some(new_name.clone());
        });
    }
    if last_change(synced).unwrap_or(mark) == mark {
        return;
    }
    if let Err(e) = state.notify_since(&shared, mark) {
        eprintln!("Knode Service: {}: {}", path.display(), e.message);
    }
    for (kind, subject) in changed_parts(&shared, mark).unwrap_or_default() {
        state.notify_space(&shared, kind, |e| match kind {
            SpaceEventKind::Settings => e.key = Some(subject.clone()),
            SpaceEventKind::Folders => e.folder = Some(subject.clone()),
            SpaceEventKind::LinkKinds => e.link_kind = Some(subject.clone()),
            SpaceEventKind::Views => e.view = Some(subject.clone()),
            SpaceEventKind::Renamed => {}
        });
    }
}

/// The settings, folders, kinds of link and views the changes after `mark` wrote.
fn changed_parts(space: &Space, mark: ChangeId) -> Result<Vec<(SpaceEventKind, String)>, RpcError> {
    let mut parts = Vec::new();
    let mut before = None;
    loop {
        let page = space.changes(200, before)?;
        let Some(last) = page.last() else { break };
        before = Some(last.id);
        let old = last.id <= mark;
        for change in page.into_iter().filter(|c| c.id > mark) {
            let kind = match change.action.as_str() {
                actions::SETTINGS_SET => SpaceEventKind::Settings,
                actions::FOLDER_SET | actions::FOLDER_REMOVE => SpaceEventKind::Folders,
                actions::LINK_KIND_SET | actions::LINK_KIND_REMOVE => SpaceEventKind::LinkKinds,
                actions::VIEW_SET | actions::VIEW_REMOVE => SpaceEventKind::Views,
                _ => continue,
            };
            if !parts.contains(&(kind, change.subject.clone())) {
                parts.push((kind, change.subject));
            }
        }
        if old {
            break;
        }
    }
    parts.reverse();
    Ok(parts)
}
