//! The name, settings and folders of a space: the shapes of `space.rename`, `settings.get`,
//! `settings.set`, `folders.list`, `folders.set`, `folders.remove` and `folders.overlaps`, and the
//! rules they follow (section 15 of the .knode specification).
//!
//! These functions work on an open space, so the CLI can use them when the service cannot run.
//! Only a person changes the name, the settings and the folders of a space.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use chrono::{DateTime, SecondsFormat, Utc};
use knode_format::{
    ActorKind, Folder, FolderProject, FolderSpec, NodeId, Notice, Provenance, Space, folder_kinds,
    property_keys, setting_keys,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::markdown::{record_path, resolve_path};
use crate::protocol::SpaceInfo;

/// The most characters (Unicode scalar values) an icon may have: one emoji, even one made of
/// several joined together, such as a family.
const ICON_MAX_CHARS: usize = 16;

/// A folder of a space, as `folders.list` and `folders.set` return it: the folder as the space
/// records it, and where it is on this machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FolderInfo {
    /// The folder as the space records it.
    #[serde(flatten)]
    pub folder: Folder,
    /// The folder on this machine, or `None` for a path that cannot be resolved here.
    pub local: Option<PathBuf>,
    /// Whether the folder is missing on this machine. A missing folder is kept and skipped.
    pub missing: bool,
    /// For a project folder, the `project` node named after it that it holds the files of: when
    /// it was just added, `created` when that made the project, `already_held` when the folder
    /// had been added before, `held_before` when it was removed and took its project back,
    /// `passed_over` when another folder holds, or held, the project of that name, and
    /// `shared_with` for the folders it shares the project with. `None`
    /// for other folders, and for a project folder added before Knode made these, until it is
    /// added again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<FolderProject>,
}

impl FolderInfo {
    fn of(folder: Folder, project: Option<FolderProject>) -> Self {
        let local = resolve_path(&folder.path);
        let missing = !local.as_deref().is_some_and(Path::exists);
        FolderInfo {
            folder,
            local,
            missing,
            project,
        }
    }

    /// A folder as the space has it, with the project it holds the files of, if any.
    fn read(space: &Space, folder: Folder) -> knode_format::Result<Self> {
        let project = space.folder_project(&folder)?.map(FolderProject::found);
        Ok(FolderInfo::of(folder, project))
    }
}

/// A folder to add or change with `folders.set`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FolderInput {
    /// The id of the folder to change, or `None` to add one (or change the folder with the
    /// same kind and path).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// `project`, `notes` or `agent`.
    pub kind: String,
    /// The folder: an absolute path, or one starting with `~/`. It is recorded as the
    /// specification says (section 15.3), relative to the home folder when it is inside it.
    pub path: String,
    /// Whether the folder is captured and read. On when left out.
    #[serde(default = "on")]
    pub capture: bool,
    /// The rules of the folder (section 15.4): `exclude` for projects and notes, `include` for
    /// notes, `agent` (required) for agent folders.
    #[serde(default = "empty_object")]
    pub rules: Value,
}

fn on() -> bool {
    true
}

fn empty_object() -> Value {
    Value::Object(Default::default())
}

/// What changed in a space, other than its nodes: the params of a `space` notification.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpaceEvent {
    /// The space, as the service opened it.
    pub space: PathBuf,
    /// What changed.
    pub what: SpaceEventKind,
    /// The new name, for `renamed`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The setting that changed, for `settings`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    /// The id of the folder that was added, changed or removed, for `folders`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
    /// The kind of link that was defined, changed or removed, for `link_kinds`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link_kind: Option<String>,
    /// The id of the view that was created, changed or removed, for `views`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub view: Option<String>,
}

/// What changed in a [`SpaceEvent`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SpaceEventKind {
    /// The space was renamed.
    Renamed,
    /// A setting changed, such as its icon.
    Settings,
    /// A folder was added, changed or removed.
    Folders,
    /// A kind of link was defined, changed or removed.
    #[serde(rename = "link_kinds")]
    LinkKinds,
    /// A graph view or a canvas was created, changed or removed, or nodes or groups were
    /// placed on it.
    Views,
}

fn person(by: &Provenance, what: &str) -> knode_format::Result<()> {
    if by.kind == ActorKind::Person {
        Ok(())
    } else {
        Err(knode_format::Error::PersonOnly(what.into()))
    }
}

fn invalid(message: impl Into<String>) -> knode_format::Error {
    knode_format::Error::Invalid(message.into())
}

/// Renames the space: changes its name in `manifest.json`. Only a person can rename a space.
pub fn rename(space: &mut Space, name: &str, by: &Provenance) -> knode_format::Result<SpaceInfo> {
    person(by, "rename a space")?;
    let name = name.trim();
    if name.chars().any(char::is_control) {
        return Err(invalid(
            "the name of a space cannot have control characters",
        ));
    }
    if name != space.manifest().name {
        space.rename(name)?;
    }
    SpaceInfo::of(space)
}

/// Every setting of the space, by key, `space.id` included. Absent keys have their default
/// (section 15.1).
pub fn settings(space: &Space) -> knode_format::Result<BTreeMap<String, String>> {
    space.settings()
}

/// Whether captured conversations are written to the space: its `capture.enabled` setting.
/// Anything other than `on` means off; absent means on.
pub fn capture_enabled(space: &Space) -> knode_format::Result<bool> {
    Ok(space
        .setting(setting_keys::CAPTURE_ENABLED)?
        .is_none_or(|value| value == "on"))
}

/// Whether what writes by itself may write into the space on this device: the person can change
/// it and, when other people have it too, they turned capture on here
/// ([`Space::capture_among_others`]). Joining a space, or sharing one, never sends anyone what
/// a person does on their computer.
pub fn takes_by_itself(space: &Space) -> knode_format::Result<bool> {
    Ok(!space.is_read_only()? && space.capture_among_others()? != Some(false))
}

/// Whether captured conversations are written to the space now, on this device.
pub fn captures_now(space: &Space) -> knode_format::Result<bool> {
    Ok(capture_enabled(space)? && takes_by_itself(space)? && !capture_waits_for_setup(space)?)
}

/// The receipt onboarding leaves in a space it set up (`knode_vault::onboarding`).
const ONBOARDING_RECEIPT: &str = "onboarding.json";

/// The setting that records when the person turned capture on for the space (RFC 3339, UTC).
/// Knode Service writes it, not the person: see [`set_setting`].
pub const CAPTURE_SINCE: &str = "capture.since";

/// When the person turned capture on for the space, if they did after it was off or waiting
/// for setup: capture writes to it only the conversations started since, so "keep my
/// conversations from now on" does not also bring every earlier one. `None` for a space whose
/// capture was never turned on that way, which takes earlier conversations as before, and for a
/// value that cannot be read.
pub fn capture_since(space: &Space) -> knode_format::Result<Option<DateTime<Utc>>> {
    Ok(space
        .setting(CAPTURE_SINCE)?
        .and_then(|value| DateTime::parse_from_rfc3339(&value).ok())
        .map(|time| time.with_timezone(&Utc)))
}

/// Whether capture waits before writing anything into the space, because it is a new space
/// nobody has set up yet: its `capture.enabled` was never chosen, it has no onboarding receipt,
/// no folders and no nodes at all. Capture into such a space starts, earlier sessions included,
/// as soon as one of these changes: the person turns capture on (or off), onboarding sets the
/// space up, a folder is added or anything is written into it. A space capture already wrote
/// to has nodes, so it never waits again.
///
/// This keeps a space that `knode init` or the app has just created, and that `knode connect`
/// starts Knode Service on, from filling with every earlier agent conversation of the machine
/// before the person was asked about capture.
pub fn capture_waits_for_setup(space: &Space) -> knode_format::Result<bool> {
    Ok(space.setting(setting_keys::CAPTURE_ENABLED)?.is_none()
        && !space.path().join(ONBOARDING_RECEIPT).exists()
        && space.folders()?.is_empty()
        && space.recent(1)?.is_empty())
}

/// Changes a setting of the space, or puts it back to its default with `None`, and records the
/// change. Returns whether anything changed. Only a person can change settings.
///
/// The settings that can be changed this way are `space.icon` (one emoji) and
/// `capture.enabled` (`on` or `off`). `space.id` never changes, and the live Markdown folder
/// (`markdown.folder`) is changed with `markdown.folder.set`. A value equal to the default is
/// stored as no value, as the specification asks, except `capture.enabled` turned `on`: it is
/// kept as the person's choice, so a new space does not wait for setup
/// ([`capture_waits_for_setup`]).
///
/// Turning capture on for a space whose capture was off or waiting for setup also records the
/// time ([`CAPTURE_SINCE`]): capture starts from now, and earlier conversations stay out.
///
/// In a space other people have too, capture is off on each device until its person turns it on
/// this way ([`takes_by_itself`]).
///
/// Turning `photos.location` off also removes where they were taken from every photo of the
/// space ([`knode_ingest::photos::forget_locations`]); the attached originals are unchanged.
pub fn set_setting(
    space: &mut Space,
    key: &str,
    value: Option<&str>,
    by: &Provenance,
) -> knode_format::Result<bool> {
    person(by, "change the settings of a space")?;
    let value = value.map(str::trim);
    let value = match key {
        setting_keys::SPACE_ICON => match value {
            None | Some("") => None,
            Some(icon) => Some(check_icon(icon)?),
        },
        setting_keys::CAPTURE_ENABLED => match value {
            None => None,
            Some(value @ ("on" | "off")) => Some(value),
            Some(other) => {
                return Err(invalid(format!(
                    "capture.enabled is \"on\" or \"off\", not {other:?}"
                )));
            }
        },
        setting_keys::RECORDINGS_SUMMARIES => match value {
            None => None,
            Some(value @ ("on" | "off")) => Some(value),
            Some(other) => {
                return Err(invalid(format!(
                    "recordings.summaries is \"on\" or \"off\", not {other:?}"
                )));
            }
        },
        setting_keys::PHOTOS_LOCATION => match value {
            None => None,
            Some(value @ ("on" | "off")) => Some(value),
            Some(other) => {
                return Err(invalid(format!(
                    "photos.location is \"on\" or \"off\", not {other:?}"
                )));
            }
        },
        setting_keys::SPACE_ID => return Err(invalid("the id of a space never changes")),
        setting_keys::MARKDOWN_FOLDER => {
            return Err(invalid(
                "the live Markdown folder is changed with markdown.folder.set \
                 (`knode markdown folder`)",
            ));
        }
        other => {
            return Err(invalid(format!(
                "{other:?} is not a setting Knode knows: use space.icon, capture.enabled, \
                 recordings.summaries or photos.location"
            )));
        }
    };
    let started = key == setting_keys::CAPTURE_ENABLED && !captures_now(space)?;
    let mut changed = space.set_setting(key, value, by)?;
    if started && value == Some("on") {
        space.allow_capture_among_others()?;
    }
    if started && captures_now(space)? {
        changed = true;
        let now = Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);
        space.set_setting(CAPTURE_SINCE, Some(&now), by)?;
    }
    if key == setting_keys::PHOTOS_LOCATION && value == Some("off") {
        knode_ingest::photos::forget_locations(space, by)?;
    }
    Ok(changed)
}

/// Checks an icon: one emoji. Plain text, such as letters or words, is refused.
fn check_icon(icon: &str) -> knode_format::Result<&str> {
    let chars = icon.chars().count();
    let ok = chars <= ICON_MAX_CHARS
        && !icon.chars().any(|c| c.is_whitespace() || c.is_control())
        && !icon.is_ascii()
        && !icon.chars().any(char::is_alphabetic);
    if ok {
        Ok(icon)
    } else {
        Err(invalid(format!(
            "the icon of a space is one emoji, such as 🌱, not {icon:?}"
        )))
    }
}

/// The folders that feed the space, oldest first, with where each one is on this machine.
pub fn folders(space: &Space) -> knode_format::Result<Vec<FolderInfo>> {
    Ok(space
        .folders_with_projects()?
        .into_iter()
        .map(|(folder, project)| FolderInfo::of(folder, project.map(FolderProject::found)))
        .collect())
}

/// Adds a folder to the space, or changes one, and records the change. Only a person can
/// change folders.
///
/// Adding a project folder (no `id`) also creates the `project` node named after it, or finds
/// the one the space has ([`Space::add_folder`]), so every client that adds folders gets the same
/// project; it is returned in [`FolderInfo::project`]. Changing a folder by its id into a project
/// folder does the same; any other change by id creates nothing.
pub fn set_folder(
    space: &mut Space,
    input: &FolderInput,
    by: &Provenance,
) -> knode_format::Result<FolderInfo> {
    person(by, "change the folders of a space")?;
    let kind = input.kind.trim();
    if ![
        folder_kinds::PROJECT,
        folder_kinds::NOTES,
        folder_kinds::AGENT,
    ]
    .contains(&kind)
    {
        return Err(invalid(format!(
            "a folder is a project, notes or agent folder, not {kind:?}"
        )));
    }
    let path = local_path(&input.path)?;
    if path.starts_with(space.path()) {
        return Err(invalid(
            "a folder of a space cannot be inside the space itself",
        ));
    }
    check_rules(kind, &input.rules)?;
    let spec = FolderSpec {
        id: input.id.clone(),
        kind: kind.to_string(),
        path: record_path(&path),
        capture: input.capture,
        rules: input.rules.clone(),
    };
    // A folder changed to a project folder by its id records its project the way an added one
    // does; any other change by id keeps what the folder holds.
    let records_project = match &spec.id {
        Some(id) => {
            kind == folder_kinds::PROJECT
                && space.folder(id)?.is_some_and(|f| {
                    f.kind != folder_kinds::PROJECT || f.rules.get("project").is_none()
                })
        }
        None => true,
    };
    if !records_project {
        let folder = space.set_folder(&spec, by)?;
        return FolderInfo::read(space, folder);
    }
    let added = space.add_folder(&spec, by)?;
    Ok(FolderInfo::of(added.folder, added.project))
}

/// Removes a folder from the space and records the change. Nothing captured or imported from
/// it is removed, and the `project` node of a project folder stays with everything part of it.
/// Returns whether there was one. Only a person can change folders.
pub fn remove_folder(space: &mut Space, id: &str, by: &Provenance) -> knode_format::Result<bool> {
    person(by, "change the folders of a space")?;
    space.remove_folder(id, by)
}

/// The folder on this machine for a path given as absolute or starting with `~`.
fn local_path(path: &str) -> knode_format::Result<PathBuf> {
    let path = path.trim();
    let local = if path == "~" || path.starts_with("~/") {
        resolve_path(path)
    } else {
        Some(PathBuf::from(path)).filter(|p| p.is_absolute())
    };
    local.ok_or_else(|| {
        invalid(format!(
            "a folder is an absolute path, or one that starts with ~/, not {path:?}"
        ))
    })
}

fn check_rules(kind: &str, rules: &Value) -> knode_format::Result<()> {
    let Some(rules) = rules.as_object() else {
        return Err(invalid("the rules of a folder are a JSON object"));
    };
    for key in ["include", "exclude"] {
        if let Some(patterns) = rules.get(key) {
            let ok = patterns
                .as_array()
                .is_some_and(|p| p.iter().all(|p| p.as_str().is_some_and(|p| !p.is_empty())));
            if !ok {
                return Err(invalid(format!(
                    "the rule {key} is a list of patterns, such as [\"node_modules/**\"]"
                )));
            }
        }
    }
    if kind == folder_kinds::AGENT {
        let agent = rules.get("agent").and_then(Value::as_str).unwrap_or("");
        if knode_ingest::Agent::from_id(agent).is_none() {
            let known: Vec<&str> = knode_ingest::Agent::ALL.iter().map(|a| a.id()).collect();
            return Err(invalid(format!(
                "an agent folder needs the rule agent, one of {}",
                known.join(", ")
            )));
        }
    }
    Ok(())
}

/// Whether the recorded path `path` is the folder `folder` or inside it.
pub(crate) fn inside(folder: &str, path: &str) -> bool {
    if folder == "/" {
        return path.starts_with('/');
    }
    path.strip_prefix(folder)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// The folders of one space, for [`folder_overlaps`] and [`project_destinations`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpaceFolders {
    /// The space.
    pub space: PathBuf,
    /// Its name.
    pub name: String,
    /// Its folders, as the space records them.
    pub folders: Vec<Folder>,
    /// The title of the project each project folder holds the files of, by folder id.
    pub projects: BTreeMap<String, String>,
    /// Whether captured conversations are written to it: its
    /// [`capture.enabled`](setting_keys::CAPTURE_ENABLED) setting.
    pub capture: bool,
}

impl SpaceFolders {
    /// The folders of an open space.
    pub fn of(space: &Space) -> knode_format::Result<Self> {
        let mut folders = Vec::new();
        let mut projects = BTreeMap::new();
        for (folder, project) in space.folders_with_projects()? {
            if let Some(project) = project {
                projects.insert(folder.id.clone(), project.title);
            }
            folders.push(folder);
        }
        Ok(SpaceFolders {
            space: space.path().to_path_buf(),
            name: space.manifest().name.clone(),
            folders,
            projects,
            capture: capture_enabled(space)?,
        })
    }
}

/// A project folder of a space, as [`folder_overlaps`] and [`project_destinations`] name it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MappedFolder {
    /// The space it belongs to.
    pub space: PathBuf,
    /// The name of that space: where the folder's conversations go.
    pub space_name: String,
    /// The id of the folder.
    pub folder: String,
    /// The folder as the space records it.
    pub path: String,
    /// The title of the project it holds the files of, when it has one. It can differ from the
    /// folder's name, such as `api (b)` when two folders are named `api`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    /// Whether its conversations are captured.
    pub capture: bool,
    /// Whether its space keeps captured conversations: with this or [`capture`](Self::capture)
    /// off, the folder's conversations are captured nowhere.
    #[serde(default = "yes")]
    pub space_capture: bool,
}

fn yes() -> bool {
    true
}

impl MappedFolder {
    fn of(space: &SpaceFolders, folder: &Folder) -> Self {
        MappedFolder {
            space: space.space.clone(),
            space_name: space.name.clone(),
            folder: folder.id.clone(),
            path: folder.path.clone(),
            project: space.projects.get(&folder.id).cloned(),
            capture: folder.capture,
            space_capture: space.capture,
        }
    }

    /// The folder and its project, for a message: `~/code/site (project "site")`.
    fn named(&self) -> String {
        match &self.project {
            Some(project) => format!("{} (project \"{project}\")", self.path),
            None => self.path.clone(),
        }
    }

    /// The folder, its project and its space: `~/code/site (project "site", "Work")`.
    fn named_in_space(&self) -> String {
        match &self.project {
            Some(project) => format!(
                "{} (project \"{project}\", \"{}\")",
                self.path, self.space_name
            ),
            None => format!("{} (\"{}\")", self.path, self.space_name),
        }
    }

    /// The space and the project in it: `"Work" (project "site")`.
    fn space_and_project(&self) -> String {
        match &self.project {
            Some(project) => format!("\"{}\" (project \"{project}\")", self.space_name),
            None => format!("\"{}\"", self.space_name),
        }
    }

    /// Whether conversations held in the folder are written to its space.
    fn captures(&self) -> bool {
        self.capture && self.space_capture
    }

    /// Why its conversations are not captured, for a message: its own capture or its space's.
    fn off(&self) -> String {
        if self.capture {
            format!("capture is off in \"{}\"", self.space_name)
        } else {
            format!(
                "capture is off for {} in \"{}\"",
                self.path, self.space_name
            )
        }
    }
}

/// How two project folders overlap.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OverlapKind {
    /// The same folder is a project folder of two spaces: its conversations go to both, unless
    /// the two write its path in different ways.
    Same,
    /// One folder is inside the other: its conversations go to the inner folder's space only.
    Nested,
}

/// Two project folders that overlap, as `folders.overlaps` returns them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FolderOverlap {
    /// How they overlap.
    pub kind: OverlapKind,
    /// The outer folder; for [`OverlapKind::Same`], the folder of the first space.
    pub outer: MappedFolder,
    /// The folder inside it; for [`OverlapKind::Same`], the folder of the second space.
    pub inner: MappedFolder,
    /// What it means for capture, in a sentence, for people.
    pub message: String,
    /// The same with a key, for apps in other languages. Its arguments are the path of the inner
    /// folder, the path of the outer one, and the names of their spaces in the same order.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notice: Option<Notice>,
}

/// The project folders of `spaces`, in their order.
pub fn project_folders(spaces: &[SpaceFolders]) -> impl Iterator<Item = MappedFolder> {
    spaces.iter().flat_map(|space| {
        space
            .folders
            .iter()
            .filter(|f| f.kind == folder_kinds::PROJECT)
            .map(move |f| MappedFolder::of(space, f))
    })
}

/// The project folders of `spaces` that overlap: the same folder in two spaces, or a folder
/// inside another. Capture sends a conversation to the project folder nearest to where it was
/// held, and to every space that has that folder, so both are worth a look: the same folder in
/// two spaces is captured into both, and a nested folder takes its conversations away from the
/// folder around it. A folder that two spaces write in different ways, such as through a link or
/// with other capitals, is the same one too. Each pair once, in the order of `spaces` and their
/// folders.
pub fn folder_overlaps(spaces: &[SpaceFolders]) -> Vec<FolderOverlap> {
    let projects: Vec<Placed> = project_folders(spaces).map(Placed::of).collect();
    let mut overlaps = Vec::new();
    for (i, a) in projects.iter().enumerate() {
        overlaps.extend(projects[i + 1..].iter().filter_map(|b| overlap(a, b)));
    }
    overlaps
}

/// The overlaps the project folder `folder` would have once it is in `space`, one of `spaces`,
/// to show them before it is added. Nothing is written, and `space` need not have it yet.
pub fn overlaps_when_adding(
    spaces: &[SpaceFolders],
    space: &Path,
    folder: &Path,
    capture: bool,
) -> Vec<FolderOverlap> {
    let Some(target) = spaces.iter().find(|s| s.space == space) else {
        return Vec::new();
    };
    let added = Placed::of(MappedFolder {
        space: target.space.clone(),
        space_name: target.name.clone(),
        folder: String::new(),
        path: record_path(folder),
        project: None,
        capture,
        space_capture: target.capture,
    });
    project_folders(spaces)
        .filter_map(|other| overlap(&added, &Placed::of(other)))
        .collect()
}

/// A project folder and where it really is, links resolved, when it is on this machine.
struct Placed {
    folder: MappedFolder,
    real: Option<PathBuf>,
}

impl Placed {
    fn of(folder: MappedFolder) -> Self {
        let real = resolve_path(&folder.path).and_then(|path| std::fs::canonicalize(path).ok());
        Placed { folder, real }
    }
}

/// How two project folders overlap, or `None` when they do not.
fn overlap(a: &Placed, b: &Placed) -> Option<FolderOverlap> {
    let same_place = a.real.is_some() && a.real == b.real;
    let (a, b) = (&a.folder, &b.folder);
    if same_place && a.path != b.path && a.space != b.space {
        // Capture and agents compare the paths as they are written.
        let message = format!(
            "{} and {} are the same folder, written in two ways: a conversation held in it goes \
             to one of them at most, the one that writes it the way the agent does. Keep it in \
             one space.",
            a.named_in_space(),
            b.named_in_space()
        );
        return Some(FolderOverlap {
            kind: OverlapKind::Same,
            notice: Some(overlap_notice("folders.same.written", a, b, &message)),
            message,
            outer: a.clone(),
            inner: b.clone(),
        });
    }
    if a.path == b.path {
        if a.space == b.space {
            return None; // A space keeps one folder per kind and path.
        }
        let what = match (a.captures(), b.captures()) {
            (true, true) => "its conversations are captured into both".to_string(),
            (true, false) => format!(
                "its conversations are captured into \"{}\" only ({})",
                a.space_name,
                b.off()
            ),
            (false, true) => format!(
                "its conversations are captured into \"{}\" only ({})",
                b.space_name,
                a.off()
            ),
            (false, false) => format!(
                "its conversations are captured into neither ({}; {})",
                a.off(),
                b.off()
            ),
        };
        let message = format!(
            "{} is a project folder of both {} and {}: {what}.",
            a.path,
            a.space_and_project(),
            b.space_and_project()
        );
        let key = match (a.captures(), b.captures()) {
            (true, true) => "folders.same.both",
            (true, false) => "folders.same.outer",
            (false, true) => "folders.same.inner",
            (false, false) => "folders.same.neither",
        };
        return Some(FolderOverlap {
            kind: OverlapKind::Same,
            notice: Some(overlap_notice(key, a, b, &message)),
            message,
            outer: a.clone(),
            inner: b.clone(),
        });
    }
    let (outer, inner) = if inside(&a.path, &b.path) {
        (a, b)
    } else if inside(&b.path, &a.path) {
        (b, a)
    } else {
        return None;
    };
    let (key, message) = if outer.space == inner.space {
        (
            "folders.nested.one_space",
            format!(
                "{} is inside {}, both in \"{}\": conversations held in it belong to its own \
             project, not to the one around it.",
                inner.named(),
                outer.named(),
                inner.space_name
            ),
        )
    } else if inner.captures() {
        (
            "folders.nested.captured",
            format!(
                "{} is inside {}: conversations held in it are captured into \"{}\" only, \
             not into \"{}\".",
                inner.named_in_space(),
                outer.named_in_space(),
                inner.space_name,
                outer.space_name
            ),
        )
    } else {
        (
            "folders.nested.off",
            format!(
                "{} is inside {}: conversations held in it are not captured, since {}, and \
             do not go to \"{}\" either.",
                inner.named_in_space(),
                outer.named_in_space(),
                inner.off(),
                outer.space_name
            ),
        )
    };
    Some(FolderOverlap {
        kind: OverlapKind::Nested,
        notice: Some(overlap_notice(key, outer, inner, &message)),
        outer: outer.clone(),
        inner: inner.clone(),
        message,
    })
}

fn overlap_notice(key: &str, outer: &MappedFolder, inner: &MappedFolder, message: &str) -> Notice {
    let args = [
        &inner.path,
        &outer.path,
        &inner.space_name,
        &outer.space_name,
    ];
    Notice::new(key, args.map(String::clone), message)
}

/// The project folders a folder on this machine belongs to, as capture routes it: those
/// nearest to it, one per space (several when the same folder is in several spaces). Empty when
/// no project folder holds it. Whether capture is on is not considered.
pub fn project_destinations(spaces: &[SpaceFolders], folder: &Path) -> Vec<MappedFolder> {
    let recorded = record_path(folder);
    nearest(project_folders(spaces), |f| &f.path, &recorded)
}

/// The space an agent working in `folder` saves to (decision 0017 of the handbook): the space of
/// the project folder nearest to it, by the rule capture routes conversations with
/// ([`project_destinations`]). When that folder is a project folder of several of `spaces`, the
/// first of them in the order given wins, so callers put the default space first. `None` when no
/// project folder of `spaces` holds `folder`, as given or with its links resolved. A git worktree
/// counts as the checkout it belongs to ([`as_worked_in`]). Whether
/// capture is on is not considered: it decides what is kept of conversations, not where an
/// agent saves.
pub fn working_space<'a>(spaces: &'a [SpaceFolders], folder: &Path) -> Option<&'a SpaceFolders> {
    let is_project = |folder: &Path| {
        let recorded = record_path(folder);
        project_folders(spaces).any(|f| f.path == recorded)
    };
    let found = as_worked_in(folder, is_project, |folder| {
        Some(project_destinations(spaces, folder)).filter(|found| !found.is_empty())
    })?;
    let first = found.first()?;
    spaces.iter().find(|space| space.space == first.space)
}

/// What `find` finds for the folder an agent works in: as given, else with its links resolved.
/// Inside a git worktree the same place in the checkout it belongs to goes first, since agents often
/// work in worktrees kept next to other projects or outside them all, unless the worktree or a
/// folder in it, down to this one, is a project folder itself (`is_project`).
fn as_worked_in<T>(
    folder: &Path,
    is_project: impl Fn(&Path) -> bool,
    find: impl Fn(&Path) -> Option<T>,
) -> Option<T> {
    let real = std::fs::canonicalize(folder).ok();
    if let Some(real) = &real
        && let Some((root, main)) = worktree(real)
        && !real
            .ancestors()
            .take_while(|dir| dir.starts_with(&root))
            .any(&is_project)
        && let Some(found) = find(&main)
    {
        return Some(found);
    }
    find(folder).or_else(|| find(&real?))
}

/// The root of the linked git worktree that holds `folder` (with its links resolved), and the
/// folder in the main checkout that `folder` stands for. `None` outside a worktree, and for a
/// submodule, which is a repository of its own. Reads a few small files of git and runs nothing.
///
/// A `.git` file can come in any downloaded folder and name any repository, so it is believed only
/// when that repository names the worktree back, as git writes it.
fn worktree(folder: &Path) -> Option<(PathBuf, PathBuf)> {
    let root = folder.ancestors().find(|dir| dir.join(".git").exists())?;
    // A worktree has a file where a checkout has a folder: `gitdir: <main>/.git/worktrees/<name>`.
    let link = std::fs::read_to_string(root.join(".git")).ok()?;
    let git_dir = std::fs::canonicalize(root.join(link.strip_prefix("gitdir:")?.trim())).ok()?;
    let common = git_dir.parent().filter(|p| p.ends_with(".git/worktrees"))?;
    let back = std::fs::read_to_string(git_dir.join("gitdir")).ok()?;
    // The folder it names, and not where a link to its `.git` leads.
    let back = git_dir.join(back.trim());
    if !back.ends_with(".git") || std::fs::canonicalize(back.parent()?).ok()? != root {
        return None;
    }
    let main = common.parent()?.parent()?;
    let inside = folder.strip_prefix(root).ok()?;
    Some((root.to_path_buf(), main.join(inside)))
}

/// The project folder, of one space's `folders`, nearest to `folder` on this machine: the rule of [`working_space`], for what an agent saves there.
pub fn nearest_project_folder<'a>(folders: &'a [Folder], folder: &Path) -> Option<&'a Folder> {
    let find = |folder: &Path| {
        let of_projects = folders.iter().filter(|f| f.kind == folder_kinds::PROJECT);
        nearest(of_projects, |f| &f.path, &record_path(folder))
            .into_iter()
            .next()
    };
    let is_project = |folder: &Path| {
        let recorded = record_path(folder);
        folders
            .iter()
            .any(|f| f.kind == folder_kinds::PROJECT && f.path == recorded)
    };
    as_worked_in(folder, is_project, find)
}

/// Links every conversation held in a project folder of the space `part-of` the project of the
/// folder nearest to it, by the rule capture routes with, and returns those it linked. One that
/// is already part of something, or was and no longer is, is left as it is, and so is one whose
/// session is in `taken_out`: someone took it out of a project in another space. One whose
/// nearest folder has no project is not given to the project of a folder around it.
pub(crate) fn link_conversations(
    space: &mut Space,
    taken_out: &BTreeSet<String>,
    by: &Provenance,
) -> knode_format::Result<Vec<NodeId>> {
    let waiting = space.conversations_without_project()?;
    link_each(space, waiting, taken_out, by)
}

/// [`link_conversations`] for one conversation, which the person brought in: the others stay as
/// they are. Bringing it into this space is newer than taking it out of a project in another one.
pub(crate) fn link_conversation(
    space: &mut Space,
    id: &NodeId,
    by: &Provenance,
) -> knode_format::Result<()> {
    let mut waiting = space.conversations_without_project()?;
    waiting.retain(|(other, _)| other == id);
    link_each(space, waiting, &BTreeSet::new(), by).map(|_| ())
}

fn link_each(
    space: &mut Space,
    waiting: Vec<(NodeId, String)>,
    taken_out: &BTreeSet<String>,
    by: &Provenance,
) -> knode_format::Result<Vec<NodeId>> {
    let folders: Vec<(String, Option<NodeId>)> = space
        .folders_with_projects()?
        .into_iter()
        .filter(|(folder, _)| folder.kind == folder_kinds::PROJECT)
        .map(|(folder, project)| (folder.path, project.map(|p| p.id)))
        .collect();
    if folders.iter().all(|(_, project)| project.is_none()) {
        return Ok(Vec::new());
    }
    let mut linked = Vec::new();
    for (id, held_in) in waiting {
        let recorded = record_path(Path::new(&held_in));
        let nearest = nearest(&folders, |(path, _)| path, &recorded);
        let Some(project) = nearest.iter().find_map(|(_, project)| project.as_ref()) else {
            continue;
        };
        let session = space.property(&id, property_keys::CONVERSATION_SESSION)?;
        if !session.is_some_and(|session| taken_out.contains(&session))
            && space.file_under(&id, project, by)?
        {
            linked.push(id);
        }
    }
    Ok(linked)
}

/// Of `items`, those whose folder (`path_of`, as the space records it) holds the recorded path
/// `recorded` and is the nearest to it: the longest. Several when the same folder is given more
/// than once, such as by two spaces; none when no folder holds it. The rule of section 15.5,
/// shared by capture and by agents choosing where to save.
pub(crate) fn nearest<T>(
    items: impl IntoIterator<Item = T>,
    path_of: impl Fn(&T) -> &str,
    recorded: &str,
) -> Vec<T> {
    let matching: Vec<T> = items
        .into_iter()
        .filter(|item| inside(path_of(item), recorded))
        .collect();
    let Some(longest) = matching.iter().map(|item| path_of(item).len()).max() else {
        return Vec::new();
    };
    matching
        .into_iter()
        .filter(|item| path_of(item).len() == longest)
        .collect()
}

/// The patterns of a folder's rule (`include` or `exclude`).
pub fn rule_patterns<'a>(rules: &'a Value, key: &str) -> Vec<&'a str> {
    rules
        .get(key)
        .and_then(Value::as_array)
        .map(|patterns| patterns.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default()
}

/// Whether `path`, relative to a folder with `/` separators, or a folder it is in, matches a
/// pattern (section 15.4): `*` is any characters but `/`, `**` any number of folders, `?` one
/// character.
pub(crate) fn excluded(path: &str, patterns: &[&str]) -> bool {
    if path.is_empty() {
        return false;
    }
    let parts: Vec<&str> = path.split('/').collect();
    (1..=parts.len()).any(|n| {
        let prefix = parts[..n].join("/");
        patterns.iter().any(|pattern| glob(pattern, &prefix))
    })
}

/// Matches a whole path against a pattern of section 15.4.
pub(crate) fn glob(pattern: &str, path: &str) -> bool {
    let pattern: Vec<&str> = pattern.trim_matches('/').split('/').collect();
    let path: Vec<&str> = path.split('/').collect();
    match_parts(&pattern, &path)
}

fn match_parts(pattern: &[&str], path: &[&str]) -> bool {
    match pattern.split_first() {
        None => path.is_empty(),
        Some((&"**", rest)) => (0..=path.len()).any(|skip| match_parts(rest, &path[skip..])),
        Some((first, rest)) => match path.split_first() {
            Some((part, others)) => match_part(first, part) && match_parts(rest, others),
            None => false,
        },
    }
}

fn match_part(pattern: &str, text: &str) -> bool {
    let pattern: Vec<char> = pattern.chars().collect();
    let text: Vec<char> = text.chars().collect();
    // Classic wildcard matching with backtracking on the last `*`.
    let (mut p, mut t) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while t < text.len() {
        if p < pattern.len() && (pattern[p] == '?' || pattern[p] == text[t]) {
            p += 1;
            t += 1;
        } else if p < pattern.len() && pattern[p] == '*' {
            star = Some((p, t));
            p += 1;
        } else if let Some((sp, st)) = star {
            p = sp + 1;
            t = st + 1;
            star = Some((sp, st + 1));
        } else {
            return false;
        }
    }
    pattern[p..].iter().all(|c| *c == '*')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project_at(path: &str) -> Folder {
        Folder {
            id: path.to_string(),
            kind: folder_kinds::PROJECT.to_string(),
            path: path.to_string(),
            capture: true,
            rules: serde_json::json!({}),
            created_at: knode_format::Timestamp(0),
            created_by: Provenance::person("Ada"),
            updated_at: knode_format::Timestamp(0),
            updated_by: Provenance::person("Ada"),
        }
    }

    fn with_projects(name: &str, folders: &[&str]) -> SpaceFolders {
        SpaceFolders {
            space: PathBuf::from(format!("/spaces/{name}.knode")),
            name: name.to_string(),
            folders: folders.iter().map(|f| project_at(f)).collect(),
            projects: BTreeMap::new(),
            capture: true,
        }
    }

    fn working_in(spaces: &[SpaceFolders], folder: &str) -> Option<String> {
        working_space(spaces, Path::new(folder)).map(|s| s.name.clone())
    }

    #[test]
    fn an_agent_saves_to_the_space_of_the_nearest_project_folder() {
        let spaces = [
            with_projects("Personal", &["/work"]),
            with_projects("Team", &["/work/team-repo"]),
        ];
        // Nested folders: the nearest wins, as for capture.
        assert_eq!(
            working_in(&spaces, "/work/team-repo/src").as_deref(),
            Some("Team")
        );
        assert_eq!(
            working_in(&spaces, "/work/team-repo").as_deref(),
            Some("Team")
        );
        assert_eq!(
            working_in(&spaces, "/work/other").as_deref(),
            Some("Personal")
        );
        // A folder that only starts with the same letters is not inside it.
        assert_eq!(
            working_in(&spaces, "/work/team-repository").as_deref(),
            Some("Personal")
        );
        // No project folder holds it.
        assert_eq!(working_in(&spaces, "/elsewhere"), None);
    }

    /// Makes a worktree at `tree` of the checkout `main`, with the files git writes.
    fn worktree_of(main: &Path, tree: &Path) -> PathBuf {
        let git = main.join(".git/worktrees/fix");
        std::fs::create_dir_all(&git).unwrap();
        std::fs::create_dir_all(tree.join("src")).unwrap();
        let back = tree.join(".git");
        std::fs::write(&back, format!("gitdir: {}\n", git.display())).unwrap();
        std::fs::write(git.join("gitdir"), format!("{}\n", back.display())).unwrap();
        git
    }

    #[test]
    fn a_git_worktree_belongs_to_the_project_of_its_checkout() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let (web, tree) = (root.join("code/web"), root.join("trees/fix"));
        let git = worktree_of(&web, &tree);
        let project = |path: &Path| project_at(&record_path(path));
        let mut folders = vec![project(&web), project(&root.join("trees"))];
        let found = |folders: &[Folder], at: &Path| {
            nearest_project_folder(folders, at).map(|f| f.path.clone())
        };
        // Its checkout's, also when the worktree is inside the folder of another project.
        assert_eq!(found(&folders, &web), Some(record_path(&web)));
        assert_eq!(found(&folders, &tree.join("src")), Some(record_path(&web)));
        assert_eq!(
            found(&folders, &root.join("trees")),
            Some(record_path(&root.join("trees")))
        );
        let spaces = [
            space("Personal", vec![project(&root.join("trees"))]),
            space("Team", vec![project(&web)]),
        ];
        assert_eq!(working_space(&spaces, &tree).unwrap().name, "Team");
        // A worktree added as a project folder is its own project.
        folders.push(project(&tree));
        assert_eq!(found(&folders, &tree.join("src")), Some(record_path(&tree)));
        // A `.git` file that the repository does not know, as in a downloaded folder.
        let fake = root.join("downloads/fake");
        std::fs::create_dir_all(&fake).unwrap();
        std::fs::write(fake.join(".git"), format!("gitdir: {}\n", git.display())).unwrap();
        assert_eq!(found(&folders, &fake), None);
        #[cfg(unix)]
        {
            std::fs::remove_file(fake.join(".git")).unwrap();
            std::os::unix::fs::symlink(tree.join(".git"), fake.join(".git")).unwrap();
            assert_eq!(found(&folders, &fake), None);
        }
    }

    #[test]
    fn a_folder_of_two_spaces_goes_to_the_first_given() {
        let spaces = [
            with_projects("Personal", &["/repo"]),
            with_projects("Team", &["/repo"]),
        ];
        assert_eq!(working_in(&spaces, "/repo/a").as_deref(), Some("Personal"));
        let spaces = [
            with_projects("Team", &["/repo"]),
            with_projects("Personal", &["/repo"]),
        ];
        assert_eq!(working_in(&spaces, "/repo/a").as_deref(), Some("Team"));
        // Capture writes to both: the same rule, every space of the nearest folder.
        assert_eq!(project_destinations(&spaces, Path::new("/repo")).len(), 2);
    }

    #[test]
    fn patterns_follow_the_specification() {
        assert!(glob("node_modules/**", "node_modules"));
        assert!(glob("node_modules/**", "node_modules/a/b"));
        assert!(!glob("node_modules/**", "src/node_modules"));
        assert!(glob("**/node_modules/**", "src/node_modules/x"));
        assert!(glob("*.md", "notes.md"));
        assert!(!glob("*.md", "a/notes.md"));
        assert!(glob("**/*.md", "a/b/notes.md"));
        assert!(glob("**/*.md", "notes.md"));
        assert!(glob("drafts/?", "drafts/x"));
        assert!(!glob("drafts/?", "drafts/xy"));
        assert!(glob("a*b*c", "aXbYc"));
        assert!(!glob("a*b*c", "aXbY"));

        assert!(excluded("vendor/lib", &["vendor"]));
        assert!(excluded("tmp/scratch/deep", &["tmp/*"]));
        assert!(!excluded("src", &["vendor"]));
        assert!(!excluded("", &["**"]));
    }

    #[test]
    fn icons_are_one_emoji() {
        assert!(check_icon("🌱").is_ok());
        assert!(check_icon("👨‍👩‍👧").is_ok());
        assert!(check_icon("1️⃣").is_ok());
        assert!(check_icon("work").is_err());
        assert!(check_icon("x").is_err());
        assert!(check_icon("🌱 🌱").is_err());
        assert!(check_icon("é").is_err());
    }

    fn folder(id: &str, kind: &str, path: &str) -> Folder {
        let by = Provenance::person("Ada");
        Folder {
            id: id.into(),
            kind: kind.into(),
            path: path.into(),
            capture: true,
            rules: empty_object(),
            created_at: knode_format::Timestamp(0),
            created_by: by.clone(),
            updated_at: knode_format::Timestamp(0),
            updated_by: by,
        }
    }

    fn space(name: &str, folders: Vec<Folder>) -> SpaceFolders {
        SpaceFolders {
            space: PathBuf::from(format!("/k/{name}.knode")),
            name: name.into(),
            folders,
            projects: BTreeMap::new(),
            capture: true,
        }
    }

    #[test]
    fn overlapping_project_folders_are_found_once() {
        let spaces = [
            space(
                "Work",
                vec![
                    folder("w1", folder_kinds::PROJECT, "/code/site"),
                    folder("w2", folder_kinds::PROJECT, "/code/site/docs"),
                    folder("w3", folder_kinds::PROJECT, "/code/sitemap"),
                    // Notes and agent folders are not routed by project.
                    folder("w4", folder_kinds::NOTES, "/code/site/notes"),
                ],
            ),
            space(
                "Personal",
                vec![
                    folder("p1", folder_kinds::PROJECT, "/code/site"),
                    folder("p2", folder_kinds::PROJECT, "/code/site/blog"),
                    folder("p3", folder_kinds::PROJECT, "/elsewhere"),
                ],
            ),
        ];
        let found = folder_overlaps(&spaces);
        let pairs: Vec<(OverlapKind, &str, &str)> = found
            .iter()
            .map(|o| (o.kind, o.outer.folder.as_str(), o.inner.folder.as_str()))
            .collect();
        assert_eq!(
            pairs,
            [
                (OverlapKind::Nested, "w1", "w2"),
                (OverlapKind::Same, "w1", "p1"),
                (OverlapKind::Nested, "w1", "p2"),
                (OverlapKind::Nested, "p1", "w2"),
                (OverlapKind::Nested, "p1", "p2"),
            ]
        );
        assert!(found[1].message.contains("captured into both"), "{found:?}");
        assert!(
            found[2]
                .message
                .contains("into \"Personal\" only, not into \"Work\"")
        );
        assert!(found[0].message.contains("both in \"Work\""));
        assert!(folder_overlaps(&spaces[1..]).len() == 1);
        assert!(folder_overlaps(&[]).is_empty());
    }

    #[test]
    fn the_same_folder_written_in_two_ways_overlaps() {
        let dir = tempfile::tempdir().unwrap();
        let site = dir.path().join("Site");
        std::fs::create_dir(&site).unwrap();
        let found = |other: PathBuf| {
            folder_overlaps(&[
                space(
                    "Work",
                    vec![folder("w", folder_kinds::PROJECT, site.to_str().unwrap())],
                ),
                space(
                    "Personal",
                    vec![folder("p", folder_kinds::PROJECT, other.to_str().unwrap())],
                ),
            ])
        };
        assert!(found(dir.path().join("elsewhere")).is_empty());
        #[cfg(unix)]
        {
            let link = dir.path().join("link");
            std::os::unix::fs::symlink(&site, &link).unwrap();
            let same = found(link.clone());
            assert_eq!(same.len(), 1);
            assert_eq!(same[0].kind, OverlapKind::Same);
            assert_eq!(same[0].notice.as_ref().unwrap().key, "folders.same.written");
            assert!(same[0].message.contains("the same folder"), "{same:?}");
            // Before it is added, too.
            let work = space(
                "Work",
                vec![folder("w", folder_kinds::PROJECT, site.to_str().unwrap())],
            );
            let personal = space("Personal", Vec::new());
            let target = personal.space.clone();
            assert_eq!(
                overlaps_when_adding(&[work, personal], &target, &link, true).len(),
                1
            );
        }
        // Where capitals make no difference, they make none here.
        let other_case = dir.path().join("SITE");
        assert_eq!(
            found(other_case.clone()).len(),
            usize::from(other_case.exists())
        );
    }

    #[test]
    fn overlap_messages_say_captured_only_where_capture_is_on() {
        let off = |mut f: Folder| {
            f.capture = false;
            f
        };
        let same = |work: Folder, personal: Folder, personal_on: bool| {
            let mut spaces = [space("Work", vec![work]), space("Personal", vec![personal])];
            spaces[1].capture = personal_on;
            folder_overlaps(&spaces).remove(0).message
        };
        let site = |id: &str| folder(id, folder_kinds::PROJECT, "/code/site");

        let both = same(site("w"), site("p"), true);
        assert!(both.contains("captured into both"), "{both}");
        let folder_off = same(site("w"), off(site("p")), true);
        assert!(!folder_off.contains("captured into both"), "{folder_off}");
        assert!(
            folder_off.contains(
                "captured into \"Work\" only (capture is off for /code/site in \"Personal\")"
            ),
            "{folder_off}"
        );
        let space_off = same(site("w"), site("p"), false);
        assert!(
            space_off.contains("captured into \"Work\" only (capture is off in \"Personal\")"),
            "{space_off}"
        );
        let neither = same(off(site("w")), site("p"), false);
        assert!(neither.contains("captured into neither"), "{neither}");

        // Nested in another space: the inner folder takes them, captured or not.
        let nested = |inner: Folder, inner_on: bool| {
            let mut spaces = [
                space("Work", vec![site("w")]),
                space(
                    "Personal",
                    vec![folder(&inner.id, folder_kinds::PROJECT, "/code/site/blog")]
                        .into_iter()
                        .map(|mut f| {
                            f.capture = inner.capture;
                            f
                        })
                        .collect(),
                ),
            ];
            spaces[1].capture = inner_on;
            folder_overlaps(&spaces).remove(0).message
        };
        let on = nested(site("p"), true);
        assert!(on.contains("captured into \"Personal\" only"), "{on}");
        let inner_off = nested(off(site("p")), true);
        assert!(!inner_off.contains("captured into"), "{inner_off}");
        assert!(
            inner_off.contains("are not captured, since capture is off for /code/site/blog"),
            "{inner_off}"
        );
        let inner_space_off = nested(site("p"), false);
        assert!(
            inner_space_off.contains("since capture is off in \"Personal\""),
            "{inner_space_off}"
        );
    }

    #[test]
    fn a_folder_goes_to_its_nearest_project_folders() {
        let spaces = [
            space(
                "Work",
                vec![
                    folder("w1", folder_kinds::PROJECT, "/code/site"),
                    folder("w2", folder_kinds::PROJECT, "/code/site/docs"),
                ],
            ),
            space(
                "Personal",
                vec![folder("p1", folder_kinds::PROJECT, "/code/site")],
            ),
        ];
        let ids = |path: &str| -> Vec<String> {
            project_destinations(&spaces, Path::new(path))
                .into_iter()
                .map(|f| f.folder)
                .collect()
        };
        assert_eq!(ids("/code/site/docs/api"), ["w2"]);
        assert_eq!(ids("/code/site/src"), ["w1", "p1"]);
        assert_eq!(ids("/code/site"), ["w1", "p1"]);
        assert!(ids("/code/sitemap").is_empty());
        assert!(ids("/other").is_empty());
    }

    #[test]
    fn conversations_join_the_project_of_the_nearest_folder_only() {
        let dir = tempfile::tempdir().unwrap();
        let mut space = Space::create(dir.path().join("Work.knode"), "Work").unwrap();
        let ada = Provenance::person("Ada");
        let folder = |space: &mut Space, path: &str| {
            let spec = FolderSpec {
                id: None,
                kind: folder_kinds::PROJECT.into(),
                path: path.into(),
                capture: true,
                rules: serde_json::json!({}),
            };
            space.add_folder(&spec, &ada).unwrap().project.unwrap().node
        };
        let code = folder(&mut space, "/code");
        let web = folder(&mut space, "/code/web");
        space.delete_node(&web.id, &ada).unwrap();
        let conversation = |space: &mut Space, held_in: &str, session: &str| {
            let node = knode_format::NewNode::note(session, "Hello").with_kind("conversation");
            let id = space.create_node(node, &ada).unwrap().id;
            for (key, value) in [
                (property_keys::CONVERSATION_PROJECT, held_in),
                (property_keys::CONVERSATION_SESSION, session),
            ] {
                space.set_property(&id, key, value, &ada).unwrap();
            }
            id
        };
        let joins = conversation(&mut space, "/code/api", "joins");
        // Its folder has no project: it is not given to the one around it.
        conversation(&mut space, "/code/web/src", "inner");
        // Someone took the same session out of a project in another space.
        conversation(&mut space, "/code/api", "out");
        let out = BTreeSet::from(["out".to_string()]);
        let linked = link_conversations(&mut space, &out, &Provenance::system()).unwrap();
        assert_eq!(linked, [joins]);
        assert_eq!(space.links_from(&joins).unwrap()[0].to, code.id);
    }
}
