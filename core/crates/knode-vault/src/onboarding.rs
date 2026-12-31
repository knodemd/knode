//! Reviewable, deterministic project onboarding into a new independent space.
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

use knode_format::{Manifest, NewNode, Notice, Provenance, Space};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{Error, ImportReport, Result, io_error};

/// How the person currently works.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    /// A Markdown/Obsidian memory containing several projects.
    Vault,
    /// A single repository/project with agent instructions and documentation.
    Project,
    /// Start with a small empty project context.
    Empty,
}
/// A suggested group. Its stable id is separate from the editable display name.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Group {
    /// Stable grouping key within this plan.
    pub id: String,
    /// Editable project name; equal names deliberately merge groups on import.
    pub name: String,
}
/// A source document whose inclusion and project assignment may be edited.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Document {
    /// Relative source path.
    pub path: String,
    /// Parsed title.
    pub title: String,
    /// Group id, referring to [`Plan::groups`].
    pub project: String,
    /// Whether to import this document.
    pub include: bool,
    /// Source digest; revalidated before writing.
    pub digest: String,
    /// The repository inside the source that tracks this document, when it was proposed
    /// unchecked for that reason, so a review can bring a repository's documents back at once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repository: Option<String>,
}
/// An immutable fingerprint of an eligible source file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceFile {
    /// Relative path.
    pub path: String,
    /// SHA-256 of the source bytes.
    pub digest: String,
}
/// A reviewable proposal. No source content is modified by analysis or import.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Plan {
    /// Plan schema version: 1 with one `source`, 2 with several `mounts`.
    pub version: u32,
    /// Source mode.
    pub mode: Mode,
    /// Canonical source folder, absent for an empty start and when there are `mounts`.
    pub source: Option<PathBuf>,
    /// Several source folders, by the name each has in the plan: the paths below start with it,
    /// as if the folders were inside one source.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub mounts: BTreeMap<String, PathBuf>,
    /// Editable groups, including shared material if present.
    pub groups: Vec<Group>,
    /// Editable assignments and exclusions.
    pub documents: Vec<Document>,
    /// Source snapshot identity, not an atomic filesystem snapshot.
    pub files: Vec<SourceFile>,
    /// Ignored paths, potential incompatibilities and interpretation limits.
    pub warnings: Vec<String>,
    /// The same warnings, in the same order, with keys for apps in other languages.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notices: Vec<Notice>,
}
impl Plan {
    /// Whether this Knode reads the plan: version 1 has no mounts, version 2 has only mounts.
    fn is_known(&self) -> bool {
        match self.version {
            1 => self.mounts.is_empty(),
            2 => !self.mounts.is_empty() && self.source.is_none(),
            _ => false,
        }
    }

    /// The canonical source folders.
    pub fn folders(&self) -> Vec<&Path> {
        self.source
            .iter()
            .chain(self.mounts.values())
            .map(PathBuf::as_path)
            .collect()
    }

    /// Where a path of the plan, a file or a folder, is on disk; `None` when it is in no source.
    pub fn locate(&self, path: &str) -> Option<PathBuf> {
        if let Some(source) = &self.source {
            return Some(source.join(path));
        }
        let (mount, rest) = path.split_once('/').unwrap_or((path, ""));
        let folder = self.mounts.get(mount)?;
        Some(if rest.is_empty() {
            folder.clone()
        } else {
            folder.join(rest)
        })
    }

    /// What analysing the same folders finds now.
    fn again(&self) -> Result<Plan> {
        if self.mounts.is_empty() {
            return analyze(self.source.as_deref(), self.mode);
        }
        analyze_mounts(self.mounts.clone(), self.mode)
    }
}
/// Evidence saved in a new onboarding space; also guards its archive action.
#[derive(Debug, Serialize, Deserialize)]
pub struct Receipt {
    /// Identity of the newly created space.
    pub space_id: String,
    /// Path of the independent imported space.
    pub destination: PathBuf,
    /// The reviewed proposal.
    pub plan: Plan,
    /// The actual importer result.
    pub import: ImportReport,
    /// Generated context note IDs, keyed by reviewed project name.
    pub contexts: BTreeMap<String, String>,
    /// Unresolved links after import, keyed by source path/title: links that found no note and
    /// do not name a document left out in review.
    pub unresolved: BTreeMap<String, Vec<String>>,
    /// Links to documents the reviewed plan left out, keyed like `unresolved`: expected, not
    /// problems, since the person chose to leave those documents out.
    #[serde(default)]
    pub left_out: BTreeMap<String, Vec<String>>,
    /// Source attachment references normalized to node-local names or blob URLs.
    #[serde(default)]
    pub attachment_links: Vec<AttachmentLink>,
    /// Whether the plan was applied into a space that existed before ([`apply_into`]) rather
    /// than into a new one. Archiving such a space also puts aside what it held before.
    #[serde(default)]
    pub applied_into: bool,
}
/// A reviewable attachment-link adaptation; original source files remain unchanged.
#[derive(Debug, Serialize, Deserialize)]
pub struct AttachmentLink {
    /// Original document path.
    pub document: String,
    /// Original attachment path inside the source.
    pub source: String,
    /// Actual attachment name stored on this note.
    pub name: String,
}
const RECEIPT: &str = "onboarding.json";
/// The kind of the node made for each project, `kinds::PROJECT` once that lands in the format.
const PROJECT_KIND: &str = "project";
const OMIT: &[&str] = &[
    "node_modules",
    "target",
    "dist",
    "build",
    "vendor",
    "Pods",
    "__pycache__",
    "venv",
    "coverage",
];
fn invalid(message: impl Into<String>) -> Error {
    Error::Map {
        path: PathBuf::from("onboarding"),
        message: message.into(),
    }
}
fn safe(path: &str) -> bool {
    !path.is_empty()
        && !path.contains('\\')
        && Path::new(path)
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
        && path.split('/').all(|s| !s.starts_with('.'))
}
fn digest(path: &Path) -> Result<String> {
    let mut file = fs::File::open(path).map_err(io_error(path))?;
    let mut hash = Sha256::new();
    let mut buf = [0u8; 65536];
    loop {
        let n = file.read(&mut buf).map_err(io_error(path))?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
    }
    Ok(format!("{:x}", hash.finalize()))
}
/// File extensions that are usually attachments of a note, for warnings about missing ones.
const ASSETS: &[&str] = &[
    "png",
    "jpg",
    "jpeg",
    "gif",
    "webp",
    "svg",
    "bmp",
    "tif",
    "tiff",
    "heic",
    "avif",
    "pdf",
    "mp3",
    "m4a",
    "wav",
    "ogg",
    "flac",
    "mp4",
    "mov",
    "webm",
    "mkv",
    "zip",
    "csv",
    "docx",
    "xlsx",
    "pptx",
    "excalidraw",
];
/// Folders named like this hold one project per subfolder.
const PROJECT_FOLDERS: &[&str] = &["Projects", "projects", "Proyectos", "proyectos"];
const HIDDEN: &str = "hidden files and folders";
const GENERATED: &str = "generated or dependency folders";
const SYMLINKS: &str = "symbolic links";
const SPACES: &str = "nested Knode spaces";
const WORKTREES: &str =
    "git worktrees (another checkout of a repository already in the source, or kept elsewhere)";
const SUBMODULES: &str = "git submodules (the content of another repository)";
const LINKED: &str = "linked git checkouts";
const OVERSIZED: &str = "oversized files";
const CREDENTIALS: &str = "possible credential files";
const NON_UTF8: &str = "files with non-UTF-8 names";

/// What a walk of the source found, before any file is read.
#[derive(Default)]
struct Inventory {
    /// Eligible files, relative paths.
    files: Vec<String>,
    /// Folders below the source that are git repositories of their own.
    repos: BTreeSet<String>,
    /// Excluded paths, by reason.
    excluded: BTreeMap<&'static str, Vec<String>>,
    /// Per-file notes, such as canvases.
    warnings: Vec<Notice>,
}
impl Inventory {
    fn exclude(&mut self, reason: &'static str, path: String) {
        self.excluded.entry(reason).or_default().push(path);
    }
}
/// How a folder relates to git.
enum Git {
    /// Not the top of a checkout.
    None,
    /// The top of a repository with its own `.git` folder.
    Repo,
    /// A checkout whose `.git` is a file pointing elsewhere: a worktree or a submodule.
    Linked(&'static str),
}
fn git(dir: &Path) -> Git {
    let marker = dir.join(".git");
    match fs::symlink_metadata(&marker) {
        Ok(meta) if meta.is_dir() => Git::Repo,
        Ok(meta) if meta.is_file() => {
            let pointer = fs::read_to_string(&marker).unwrap_or_default();
            Git::Linked(if pointer.contains("/worktrees/") {
                WORKTREES
            } else if pointer.contains("/modules/") {
                SUBMODULES
            } else {
                LINKED
            })
        }
        _ => Git::None,
    }
}
fn inventory(root: &Path, prefix: &str, found: &mut Inventory) -> Result<()> {
    for entry in fs::read_dir(root).map_err(io_error(root))? {
        let entry = entry.map_err(io_error(root))?;
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            found.exclude(NON_UTF8, entry.file_name().to_string_lossy().into_owned());
            continue;
        };
        let rel = if prefix.is_empty() {
            name.clone()
        } else {
            format!("{prefix}/{name}")
        };
        let meta = fs::symlink_metadata(entry.path()).map_err(io_error(entry.path()))?;
        if name.starts_with('.') {
            found.exclude(HIDDEN, rel);
            continue;
        }
        if meta.file_type().is_symlink() {
            found.exclude(SYMLINKS, rel);
            continue;
        }
        if meta.is_dir() {
            if OMIT.contains(&name.as_str()) {
                found.exclude(GENERATED, rel);
                continue;
            }
            if name.ends_with(".knode") {
                found.exclude(SPACES, rel);
                continue;
            }
            match git(&entry.path()) {
                Git::Linked(reason) => {
                    found.exclude(reason, rel);
                    continue;
                }
                Git::Repo => {
                    found.repos.insert(rel.clone());
                }
                Git::None => {}
            }
            inventory(&entry.path(), &rel, found)?;
        } else if meta.is_file() {
            if meta.len() > knode_format::MAX_ATTACHMENT_SIZE {
                found.exclude(OVERSIZED, rel);
                continue;
            }
            if ["pem", "key", "p12", "pfx"]
                .iter()
                .any(|ext| name.ends_with(&format!(".{ext}")))
            {
                found.exclude(CREDENTIALS, rel);
                continue;
            }
            if name.ends_with(".canvas") {
                found.warnings.push(Notice::new(
                    "onboarding.canvas",
                    [rel.clone()],
                    format!(
                        "{rel}: Obsidian canvas layout is not converted; review it separately."
                    ),
                ));
            }
            found.files.push(rel);
        }
    }
    Ok(())
}
/// The paths a repository tracks, read from its `.git/index` (versions 2 to 4) without running
/// `git`. `None` when the index is missing or cannot be read: callers then treat nothing as
/// tracked, as before. A repository whose `.git` is a file (a worktree or a submodule) has no
/// index there, so this returns `None` and its documents stay checked.
fn tracked(repo: &Path) -> Option<BTreeSet<String>> {
    let data = fs::read(repo.join(".git").join("index")).ok()?;
    let config = fs::read_to_string(repo.join(".git").join("config")).unwrap_or_default();
    let hash = if config.replace(' ', "").contains("objectformat=sha256") {
        32
    } else {
        20
    };
    let u32_at = |at: usize| -> Option<u32> {
        Some(u32::from_be_bytes(data.get(at..at + 4)?.try_into().ok()?))
    };
    if data.get(0..4)? != b"DIRC" {
        return None;
    }
    let version = u32_at(4)?;
    if !(2..=4).contains(&version) {
        return None;
    }
    let count = u32_at(8)? as usize;
    let mut paths = BTreeSet::new();
    let mut previous: Vec<u8> = Vec::new();
    let mut at = 12;
    for _ in 0..count {
        let start = at;
        // ctime, mtime, dev, ino, mode, uid, gid, size, then the object id and the flags.
        let mode = u32_at(start + 24)?;
        let flags_at = start + 40 + hash;
        let flags = u16::from_be_bytes(data.get(flags_at..flags_at + 2)?.try_into().ok()?);
        at = flags_at + 2;
        if version >= 3 && flags & 0x4000 != 0 {
            at += 2;
        }
        let name = if version == 4 {
            // Prefix compression: drop N bytes of the previous name, then a NUL-ended suffix.
            let mut byte = *data.get(at)?;
            at += 1;
            let mut strip = usize::from(byte & 0x7f);
            while byte & 0x80 != 0 {
                byte = *data.get(at)?;
                at += 1;
                strip = ((strip + 1) << 7) | usize::from(byte & 0x7f);
            }
            let end = at + data.get(at..)?.iter().position(|b| *b == 0)?;
            let mut name = previous.get(..previous.len().checked_sub(strip)?)?.to_vec();
            name.extend_from_slice(&data[at..end]);
            at = end + 1;
            name
        } else {
            let end = at + data.get(at..)?.iter().position(|b| *b == 0)?;
            let name = data[at..end].to_vec();
            // Entries are padded with 1 to 8 NULs to a multiple of eight bytes.
            at = start + ((end - start + 8) & !7);
            name
        };
        // Sparse directory entries (mode 040000) stand for a whole folder; skip them.
        if mode & 0o170000 != 0o040000 {
            paths.insert(String::from_utf8(name.clone()).ok()?);
        }
        previous = name;
    }
    Some(paths)
}
/// The nearest repository below the source that holds `path`, as a folder relative to it.
fn repo_of<'a>(path: &str, repos: &'a BTreeSet<String>) -> Option<&'a str> {
    let mut folder = path;
    while let Some((parent, _)) = folder.rsplit_once('/') {
        if let Some(repo) = repos.get(parent) {
            return Some(repo);
        }
        folder = parent;
    }
    None
}
/// The stable name of an exclusion reason, for the key of its notice.
fn reason_key(reason: &str) -> &'static str {
    match reason {
        HIDDEN => "hidden",
        GENERATED => "generated",
        SYMLINKS => "symlinks",
        SPACES => "spaces",
        WORKTREES => "worktrees",
        SUBMODULES => "submodules",
        LINKED => "linked",
        OVERSIZED => "oversized",
        CREDENTIALS => "credentials",
        NON_UTF8 => "non_utf8",
        _ => "other",
    }
}
/// A notice about `count` things with a few `shown`. When `left` of them are not shown its key
/// ends in `.more` and `left` is its last argument.
fn listed(key: &str, count: usize, shown: String, left: usize, message: String) -> Notice {
    let mut args = vec![count.to_string(), shown];
    let mut key = key.to_owned();
    if left > 0 {
        key.push_str(".more");
        args.push(left.to_string());
    }
    Notice::new(key, args, message)
}
/// One line per exclusion reason, with a few examples, instead of one line per path.
fn summarize(excluded: &BTreeMap<&'static str, Vec<String>>) -> Vec<Notice> {
    excluded
        .iter()
        .map(|(reason, paths)| {
            let shown: Vec<_> = paths.iter().take(3).map(String::as_str).collect();
            let left = paths.len().saturating_sub(shown.len());
            let more = if left > 0 {
                format!(" and {left} more")
            } else {
                String::new()
            };
            let message = format!(
                "Excluded {} {reason}: {}{more}.",
                paths.len(),
                shown.join(", ")
            );
            listed(
                &format!("onboarding.excluded.{}", reason_key(reason)),
                paths.len(),
                shown.join(", "),
                left,
                message,
            )
        })
        .collect()
}
/// Top-level folders that hold repositories in two or more of their subfolders, such as a folder
/// per organization, with those subfolders: each becomes a project of its own, inside the
/// top-level one. Other subfolders, such as notes about the whole, stay with the top-level folder.
fn umbrellas(repos: &BTreeSet<String>) -> BTreeMap<String, BTreeSet<String>> {
    let mut children: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for repo in repos {
        let mut parts = repo.split('/');
        if let (Some(top), Some(child)) = (parts.next(), parts.next()) {
            children
                .entry(top.to_owned())
                .or_default()
                .insert(child.to_owned());
        }
    }
    children.retain(|top, inside| inside.len() >= 2 && !repos.contains(top));
    children
}
/// The suggested group of a document: its top-level folder, or a project subfolder of a folder of
/// projects. Files at the top of the source are shared.
fn group_for(path: &str, mode: Mode, umbrellas: &BTreeMap<String, BTreeSet<String>>) -> String {
    if mode == Mode::Project {
        return "project".into();
    }
    let parts: Vec<_> = path.split('/').collect();
    match parts.as_slice() {
        [] | [_] => "shared".into(),
        [top, child, _, ..]
            if PROJECT_FOLDERS.contains(top)
                || umbrellas.get(*top).is_some_and(|c| c.contains(*child)) =>
        {
            format!("{top}/{child}")
        }
        [top, ..] => (*top).to_owned(),
    }
}
/// The destinations a note links to, decoded and without `#heading`, skipping web addresses.
fn references(body: &str) -> Vec<(String, bool)> {
    use pulldown_cmark::{Event, LinkType, Parser, Tag};
    Parser::new_ext(body, knode_md::options())
        .filter_map(|event| match event {
            Event::Start(
                Tag::Link {
                    link_type,
                    dest_url,
                    ..
                }
                | Tag::Image {
                    link_type,
                    dest_url,
                    ..
                },
            ) => {
                let wiki = matches!(link_type, LinkType::WikiLink { .. });
                let dest = if wiki {
                    knode_md::unescaped(&dest_url)
                } else {
                    &dest_url
                };
                Some((dest.to_owned(), wiki))
            }
            _ => None,
        })
        .filter(|(dest, _)| !dest.contains("://") && !dest.starts_with("mailto:"))
        .collect()
}
fn target_of(written: &str) -> String {
    let decoded = percent_encoding::percent_decode_str(written).decode_utf8_lossy();
    decoded.split('#').next().unwrap_or(&decoded).to_owned()
}
fn is_asset(target: &str) -> bool {
    Path::new(target)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| ASSETS.contains(&e.to_lowercase().as_str()))
}
/// The source file an attachment reference names: next to the note, from the source root, or
/// the only file anywhere with that name. Ambiguous names are not guessed.
fn resolve_asset(parent: &str, target: &str, assets: &BTreeSet<&str>) -> Option<String> {
    relative_asset(parent, target)
        .filter(|p| assets.contains(p.as_str()))
        .or_else(|| relative_asset("", target).filter(|p| assets.contains(p.as_str())))
        .or_else(|| {
            if target.contains('/') {
                return None;
            }
            let matches: Vec<_> = assets
                .iter()
                .filter(|p| p.rsplit('/').next() == Some(target))
                .collect();
            (matches.len() == 1).then(|| matches[0].to_string())
        })
}
/// Analyze locally. Project guesses follow folders and repositories, not inferred meanings or
/// decisions. Only Markdown files and the files they reference are read.
pub fn analyze(source: Option<&Path>, mode: Mode) -> Result<Plan> {
    let source = match (source, mode) {
        (None, Mode::Empty) => None,
        (Some(path), m) if m != Mode::Empty => Some(path.canonicalize().map_err(io_error(path))?),
        _ => return Err(invalid("Choose a source folder, or choose an empty start.")),
    };
    propose(source, BTreeMap::new(), mode)
}
/// Analyze several separate folders as one source, each a top-level folder named after it. One
/// folder is analyzed as [`analyze`] does. A folder given twice counts once; one inside another is
/// refused, as its notes would come twice.
pub fn analyze_folders(folders: &[PathBuf], mode: Mode) -> Result<Plan> {
    if mode == Mode::Empty || folders.len() < 2 {
        return analyze(folders.first().map(PathBuf::as_path), mode);
    }
    let mut roots: Vec<PathBuf> = Vec::new();
    for folder in folders {
        let folder = folder.canonicalize().map_err(io_error(folder))?;
        if !folder.is_dir() {
            return Err(invalid(format!("{} is not a folder.", folder.display())));
        }
        if !roots.contains(&folder) {
            roots.push(folder);
        }
    }
    for outer in &roots {
        if let Some(inner) = roots.iter().find(|r| *r != outer && r.starts_with(outer)) {
            return Err(invalid(format!(
                "{} is inside {}, so its notes would come twice. Choose only one of them.",
                inner.display(),
                outer.display()
            )));
        }
    }
    if let [only] = roots.as_slice() {
        return analyze(Some(only), mode);
    }
    let mut mounts = BTreeMap::new();
    for folder in roots {
        let name = folder
            .file_name()
            .map(|n| {
                n.to_string_lossy()
                    .trim_start_matches('.')
                    .replace('\\', "-")
            })
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| "Folder".into());
        // Two names that differ only in case would be one folder where the notes are staged, and
        // `project` and `shared` are groups with a meaning of their own.
        let taken = |n: &str| {
            [PROJECT_KIND, "shared"].contains(&n)
                || mounts
                    .keys()
                    .any(|k: &String| k.to_lowercase() == n.to_lowercase())
        };
        let unique = std::iter::once(name.clone())
            .chain((2..).map(|i| format!("{name} {i}")))
            .find(|n| !taken(n))
            .unwrap_or(name);
        mounts.insert(unique, folder);
    }
    analyze_mounts(mounts, mode)
}
fn analyze_mounts(mounts: BTreeMap<String, PathBuf>, mode: Mode) -> Result<Plan> {
    if mode == Mode::Empty || mounts.keys().any(|name| name.contains('/') || !safe(name)) {
        return Err(invalid("Invalid source folders."));
    }
    propose(None, mounts, mode)
}
fn propose(source: Option<PathBuf>, mounts: BTreeMap<String, PathBuf>, mode: Mode) -> Result<Plan> {
    let mut plan = Plan {
        version: if mounts.is_empty() { 1 } else { 2 },
        mode,
        source,
        mounts,
        groups: vec![],
        documents: vec![],
        files: vec![],
        warnings: vec![],
        notices: vec![],
    };
    let mut notices = vec![Notice::new(
        "onboarding.limits",
        [],
        "Folder-based suggestions only: no AI summaries or inferred decisions. Review assignments. Sources stay unchanged; changes in Knode are not synchronized back. Plugin behavior is not migrated. Review documents for private information before connecting an external agent.",
    )];
    if plan.source.is_some() || !plan.mounts.is_empty() {
        let mut found = Inventory::default();
        if let Some(root) = &plan.source {
            inventory(root, "", &mut found)?;
        }
        for (name, folder) in &plan.mounts {
            if matches!(git(folder), Git::Repo) {
                found.repos.insert(name.clone());
            }
            inventory(folder, name, &mut found)?;
        }
        found.files.sort();
        // Every path found is in one of the folders just walked.
        let locate = |path: &str| {
            plan.locate(path)
                .ok_or_else(|| invalid(format!("{path} is in no source folder.")))
        };
        let source_name = plan
            .source
            .as_deref()
            .and_then(Path::file_name)
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        // Several folders are several projects, also when each is one project.
        let grouping = if plan.mounts.is_empty() {
            mode
        } else {
            Mode::Vault
        };
        let (mut files, mut documents) = (Vec::new(), Vec::new());
        let umbrellas = umbrellas(&found.repos);
        let (notes, others): (Vec<_>, Vec<_>) =
            found.files.iter().partition(|p| p.ends_with(".md"));
        let others: BTreeSet<&str> = others.into_iter().map(String::as_str).collect();
        let mut groups = BTreeMap::new();
        let mut referenced = BTreeSet::new();
        let mut missing = Vec::new();
        // In a vault, documentation tracked by a repository inside it lives with its code: an
        // imported copy would go stale and crowd the person's own notes. Propose it unchecked.
        let mut indexes: BTreeMap<&str, Option<BTreeSet<String>>> = BTreeMap::new();
        let mut unchecked = Vec::new();
        for path in notes {
            let full = locate(path)?;
            let digest = digest(&full)?;
            files.push(SourceFile {
                path: path.clone(),
                digest: digest.clone(),
            });
            let text = match fs::read_to_string(&full) {
                Ok(t) => t,
                Err(e) => {
                    found.warnings.push(Notice::new(
                        "onboarding.not_utf8",
                        [path.clone()],
                        format!("{path}: not imported as UTF-8 Markdown ({e})."),
                    ));
                    continue;
                }
            };
            let note = crate::import::parse(path, &text);
            let id = group_for(path, grouping, &umbrellas);
            let name = match id.as_str() {
                "project" => source_name.clone(),
                "shared" => "Shared context".into(),
                _ => id.rsplit('/').next().unwrap_or(&id).to_owned(),
            };
            groups.insert(id.clone(), name);
            if text.contains("```dataview") || text.contains("```tasks") || text.contains("<%") {
                found.warnings.push(Notice::new(
                    "onboarding.plugin_code",
                    [path.clone()],
                    format!(
                        "{path}: possible plugin/template code is preserved as text, not executed."
                    ),
                ));
            }
            let parent = path.rsplit_once('/').map_or("", |(p, _)| p);
            for (written, _) in references(&note.body) {
                let target = target_of(&written);
                if target.is_empty() || target.to_lowercase().ends_with(".md") {
                    continue;
                }
                if !is_asset(&target) {
                    continue;
                }
                referenced.insert(target.rsplit('/').next().unwrap_or(&target).to_owned());
                if resolve_asset(parent, &target, &others).is_none() {
                    missing.push(format!("{path} → {target}"));
                }
            }
            let repository = if mode == Mode::Vault {
                repo_of(path, &found.repos).filter(|repo| {
                    indexes
                        .entry(repo)
                        .or_insert_with(|| tracked(&plan.locate(repo)?))
                        .as_ref()
                        .is_some_and(|paths| paths.contains(&path[repo.len() + 1..]))
                })
            } else {
                None
            };
            if repository.is_some() {
                unchecked.push(path.as_str());
            }
            documents.push(Document {
                path: path.clone(),
                title: note.title,
                project: id,
                include: repository.is_none(),
                digest,
                repository: repository.map(str::to_owned),
            });
        }
        if !unchecked.is_empty() {
            let shown: Vec<_> = unchecked.iter().take(3).copied().collect();
            let more = unchecked.len() - shown.len();
            let message = format!(
                "Unchecked {} tracked by git in the repositories inside this folder ({}{}): what lives with its code is read there by agents, and a copy here would not follow its changes. Check any you want to bring anyway.",
                plural(unchecked.len(), "document"),
                shown.join(", "),
                if more > 0 {
                    format!(" and {more} more")
                } else {
                    String::new()
                }
            );
            notices.push(listed(
                "onboarding.tracked",
                unchecked.len(),
                shown.join(", "),
                unchecked.len() - shown.len(),
                message,
            ));
        }
        // Only files a note may reference are copied and fingerprinted: every file with a
        // referenced name, so a name that is unique in the source stays unique here.
        for path in others {
            if referenced.contains(path.rsplit('/').next().unwrap_or(path)) {
                files.push(SourceFile {
                    path: path.to_owned(),
                    digest: digest(&locate(path)?)?,
                });
            }
        }
        files.sort_by(|a, b| a.path.cmp(&b.path));
        plan.files = files;
        plan.documents = documents;
        // A folder of projects is a group too, so its projects have somewhere to belong.
        let nested: BTreeSet<_> = groups
            .keys()
            .filter_map(|id| id.split_once('/').map(|(top, _)| top.to_owned()))
            .filter(|top| umbrellas.contains_key(top))
            .collect();
        for top in nested {
            groups.entry(top.clone()).or_insert(top);
        }
        if !missing.is_empty() {
            let shown: Vec<_> = missing.iter().take(5).map(String::as_str).collect();
            let more = missing.len() - shown.len();
            let message = format!(
                "{} not found in the source, or matching several files, left as written: {}{}.",
                plural(missing.len(), "attachment reference"),
                shown.join("; "),
                if more > 0 {
                    format!(" and {more} more")
                } else {
                    String::new()
                }
            );
            notices.push(listed(
                "onboarding.missing_attachments",
                missing.len(),
                shown.join("; "),
                more,
                message,
            ));
        }
        notices.extend(summarize(&found.excluded));
        plan.groups = unique_names(groups);
        if mode == Mode::Project && plan.groups.is_empty() && plan.mounts.is_empty() {
            plan.groups.push(Group {
                id: "project".into(),
                name: source_name,
            });
        }
        found.warnings.sort_by(|a, b| a.message.cmp(&b.message));
        found.warnings.dedup();
        notices.extend(found.warnings);
    } else {
        plan.groups.push(Group {
            id: "project".into(),
            name: "My project".into(),
        });
    }
    plan.warnings = notices.iter().map(|n| n.message.clone()).collect();
    plan.notices = notices;
    Ok(plan)
}

/// The other guides for agents: what comes after bringing the notes in. [`agent_guide`] is the
/// first one.
pub const GUIDES: [(&str, &str); 4] = [
    ("connectors", include_str!("guides/connectors.md")),
    ("devices", include_str!("guides/devices.md")),
    ("remote", include_str!("guides/remote.md")),
    ("tidy", include_str!("guides/tidy.md")),
];

/// The guide about `topic`, one of [`GUIDES`].
pub fn guide(topic: &str) -> Option<&'static str> {
    GUIDES
        .iter()
        .find(|(name, _)| *name == topic)
        .map(|(_, text)| *text)
}

/// The step-by-step guide an agent follows to bring a person's notes into Knode: `knode onboard
/// guide`. Agents decide what needs judgment (which notes are the person's, which projects keep
/// their files); the deterministic parts stay in [`analyze`] and [`apply`].
/// With several `sources`, the commands name each one.
pub fn agent_guide(sources: &[PathBuf]) -> String {
    let guide = include_str!("guides/start.md");
    match sources {
        [path] => guide.replace("{source}", &path.display().to_string()),
        [_, ..] => guide
            .replace("Source folder: {source}", "Source folders: {source}")
            .replace("--source \"{source}\"", &source_flags(sources))
            .replace("{source}", &list(sources)),
        [] => guide
            .replace(
                "Source folder: {source}",
                "Source folder: not given yet. Ask the person which folder their notes are in, and use it where the commands below say `<source>`.",
            )
            .replace("{source}", "<source>"),
    }
}

fn source_flags(sources: &[PathBuf]) -> String {
    let flags: Vec<_> = sources
        .iter()
        .map(|s| format!("--source \"{}\"", s.display()))
        .collect();
    flags.join(" ")
}

fn list(sources: &[PathBuf]) -> String {
    let names: Vec<_> = sources.iter().map(|s| s.display().to_string()).collect();
    names.join(", ")
}

/// How many notes made by people a space needs to count as set up, without a receipt or a
/// project. A note or two can be a test, not a memory.
pub const SET_UP_NOTES: usize = 3;

/// How many of the newest nodes made by people [`is_set_up`] looks at. A space with this many
/// counts as set up whatever they are.
const SET_UP_LOOK: usize = 100;

/// The title prefix of example content, such as a welcome note, which does not count.
const EXAMPLE_PREFIX: &str = "Example:";

/// Whether a space has been set up, so an agent connected to it should not offer to set Knode up
/// on its own. Leans towards yes: a space is not set up only when it has no onboarding receipt,
/// no project and fewer than [`SET_UP_NOTES`] notes created by a person, not counting
/// conversations captured from agents or example content (titles starting with `Example:`).
/// Notes agents wrote do not count either: they are what an agent saved, not the person's notes.
pub fn is_set_up(space: &Space) -> Result<bool> {
    if space.path().join(RECEIPT).exists() || !space.projects()?.is_empty() {
        return Ok(true);
    }
    let made = space.created_by(knode_format::ActorKind::Person, SET_UP_LOOK)?;
    if made.len() >= SET_UP_LOOK {
        return Ok(true);
    }
    let notes = made
        .iter()
        .filter(|n| n.kind != knode_format::kinds::CONVERSATION)
        .filter(|n| !n.title.starts_with(EXAMPLE_PREFIX))
        .count();
    Ok(notes >= SET_UP_NOTES)
}

/// Whether an agent connected to the space has nothing to offer: the space is set up
/// ([`is_set_up`]), or the person already chose whether it keeps their agents' conversations,
/// which is the first thing a setup asks. Someone who chose to start empty is not asked again in
/// every new session. [`apply_into`] does not look at this: they can bring their notes later.
pub fn setup_was_answered(space: &Space) -> Result<bool> {
    Ok(space
        .setting(knode_format::setting_keys::CAPTURE_ENABLED)?
        .is_some()
        || is_set_up(space)?)
}

/// The short prompt a person pastes into an agent to start: it points the agent at the guide.
pub fn agent_prompt(sources: &[PathBuf]) -> String {
    // A folder chosen in a panel can end with `/`; the commands read better without it.
    let sources: Vec<PathBuf> = sources.iter().map(|p| p.components().collect()).collect();
    match sources.as_slice() {
        [_, ..] => format!(
            "Bring my notes from {} into Knode, the local memory my agents share. Run `knode onboard guide {}` and follow it step by step. Ask me only what the guide says to ask, and answer in my language.",
            list(&sources),
            source_flags(&sources)
        ),
        [] => "Bring my notes into Knode, the local memory my agents share. Ask me which folder they are in, then run `knode onboard guide --source \"<that folder>\"` and follow it step by step. Ask me only what the guide says to ask, and answer in my language.".to_owned(),
    }
}

/// A path or link target as compared with left-out documents: lowercase, without `.md`, a
/// leading `./` or `../` steps, or a `#heading`.
fn link_key(target: &str) -> String {
    let mut key = target
        .split('#')
        .next()
        .unwrap_or(target)
        .trim()
        .to_lowercase();
    while let Some(rest) = key.strip_prefix("../").or_else(|| key.strip_prefix("./")) {
        key = rest.to_owned();
    }
    key.strip_suffix(".md").map(str::to_owned).unwrap_or(key)
}

/// Whether an unresolved link names a document the plan left out: by its whole path, an ending of
/// it, or its file name.
fn names_left_out(target: &str, skipped: &[String]) -> bool {
    let wanted = link_key(target);
    !wanted.is_empty()
        && skipped
            .iter()
            .any(|path| *path == wanted || path.ends_with(&format!("/{wanted}")))
}

/// Groups with the same suggested name would merge on import, since equal names merge on
/// purpose: tell them apart by their parent folder instead.
fn unique_names(groups: BTreeMap<String, String>) -> Vec<Group> {
    let mut count: BTreeMap<&str, usize> = BTreeMap::new();
    for name in groups.values() {
        *count.entry(name).or_default() += 1;
    }
    groups
        .iter()
        .map(|(id, name)| {
            let name = match id.rsplit_once('/') {
                Some((parent, _)) if count[name.as_str()] > 1 => format!("{name} ({parent})"),
                _ => name.clone(),
            };
            Group {
                id: id.clone(),
                name,
            }
        })
        .collect()
}
/// Create an independent space after validating the reviewed plan against the current source.
/// Existing destinations and destinations inside the source are refused. No agents are connected.
pub fn apply(plan: &Plan, destination: &Path, name: &str, by: &Provenance) -> Result<Receipt> {
    if !plan.is_known()
        || name.trim().is_empty()
        || destination.extension().and_then(|s| s.to_str()) != Some("knode")
    {
        return Err(invalid(
            "A plan of version 1 or 2, a space name and a new .knode destination are required.",
        ));
    }
    let parent = destination
        .parent()
        .ok_or_else(|| invalid("Choose a destination folder."))?
        .canonicalize()
        .map_err(io_error(destination))?;
    let destination = parent.join(
        destination
            .file_name()
            .ok_or_else(|| invalid("Invalid destination."))?,
    );
    if fs::symlink_metadata(&destination).is_ok() {
        return Err(invalid(
            "Destination already exists. Choose a new space; existing spaces are never overwritten.",
        ));
    }
    let groups = checked_groups(plan)?;
    if plan.folders().iter().any(|f| parent.starts_with(f)) {
        return Err(invalid("Choose a destination outside the source folder."));
    }
    let staging = tempfile::Builder::new()
        .prefix(".knode-onboarding-")
        .tempdir_in(&parent)
        .map_err(io_error(&parent))?;
    let input = stage(plan, staging.path())?;
    let staged = staging.path().join("Import.knode");
    let mut space = Space::create(&staged, name)?;
    space.set_setting("capture.enabled", Some("false"), by)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&staged, fs::Permissions::from_mode(0o700))
            .map_err(io_error(&staged))?;
    }
    let receipt = fill(
        &mut space,
        plan,
        &groups,
        &input,
        &destination,
        &BTreeSet::new(),
        by,
    )?;
    fs::write(
        staged.join(RECEIPT),
        serde_json::to_vec_pretty(&receipt).map_err(|e| invalid(e.to_string()))?,
    )
    .map_err(io_error(&staged))?;
    drop(space);
    // Reserve the name atomically; rename only replaces this empty reservation. On failure,
    // remove_dir never removes someone else's nonempty directory.
    fs::create_dir(&destination).map_err(io_error(&destination))?;
    if let Err(e) = fs::rename(&staged, &destination) {
        let _ = fs::remove_dir(&destination);
        return Err(io_error(&destination)(e));
    }
    Ok(receipt)
}

/// Apply the reviewed plan into `space`, a space that exists but is not set up yet
/// ([`is_set_up`]), such as the new default space an agent is already connected to, instead of
/// into a new one. What it already holds (captured conversations, a note or two) stays.
///
/// The same checks as [`apply`] run first, and the whole plan is rehearsed in a throwaway space
/// before anything is written here, so a plan that [`apply`] would refuse writes nothing into
/// this space. The receipt is written into the space like [`apply`] writes it, so the space
/// counts as set up afterwards and applying again is refused. Capture is turned off as
/// [`apply`] leaves a new space.
pub fn apply_into(plan: &Plan, space: &mut Space, by: &Provenance) -> Result<Receipt> {
    if !plan.is_known() {
        return Err(invalid("A plan of version 1 or 2 is required."));
    }
    if is_set_up(space)? {
        return Err(invalid(format!(
            "{} is already set up (it has an onboarding receipt, projects or notes of its own), so onboarding does not write into it. Apply into a new space with --destination instead.",
            space.manifest().name
        )));
    }
    let path = space
        .path()
        .canonicalize()
        .map_err(io_error(space.path()))?;
    let parent = path
        .parent()
        .ok_or_else(|| invalid("The space has no parent folder."))?
        .to_path_buf();
    let groups = checked_groups(plan)?;
    if plan.folders().iter().any(|f| path.starts_with(f)) {
        return Err(invalid(
            "This space is inside the source folder. Apply into a space outside it.",
        ));
    }
    let staging = tempfile::Builder::new()
        .prefix(".knode-onboarding-")
        .tempdir_in(&parent)
        .map_err(io_error(&parent))?;
    let input = stage(plan, staging.path())?;
    // Rehearse the whole plan in a throwaway space: what would make `apply` publish nothing
    // must leave this space untouched too.
    let rehearsed = {
        let staged = staging.path().join("Rehearsal.knode");
        let mut rehearsal = Space::create(&staged, &space.manifest().name)?;
        fill(
            &mut rehearsal,
            plan,
            &groups,
            &input,
            &path,
            &BTreeSet::new(),
            by,
        )?;
        let count = usize::try_from(rehearsal.node_count()?).unwrap_or(usize::MAX);
        let mut rehearsed = Vec::new();
        for node in rehearsal.recent(count)? {
            let file = rehearsal.property(&node.id, crate::property_keys::PATH)?;
            rehearsed.push((node, file));
        }
        rehearsed
    };
    // The importer writes over a node of this space when a note has its id, the id an earlier
    // Knode recorded for it (`markdown.id`), or, without an id, its path (`markdown.path`). The
    // rehearsal cannot see those matches, so refuse any of them here, before any write.
    for (node, file) in &rehearsed {
        let id = node.id.to_string();
        let taken = space.get_node(&node.id)?.is_some()
            || !space
                .find_by_property(crate::property_keys::ID, &id)?
                .is_empty();
        if taken {
            return Err(invalid(format!(
                "The note \"{}\" has the id of a note already in this space. Nothing was written; exclude it or repair its id before importing.",
                node.title
            )));
        }
        if let Some(file) = file
            && !space
                .find_by_property(crate::property_keys::PATH, file)?
                .is_empty()
        {
            return Err(invalid(format!(
                "The note \"{}\" ({file}) was already imported into this space from a file with the same path. Nothing was written; exclude it before importing.",
                node.title
            )));
        }
    }
    let count = usize::try_from(space.node_count()?).unwrap_or(usize::MAX);
    let before: BTreeSet<_> = space.recent(count)?.into_iter().map(|n| n.id).collect();
    let mut receipt = fill(space, plan, &groups, &input, &path, &before, by)?;
    receipt.applied_into = true;
    let written = path.join(RECEIPT);
    fs::write(
        &written,
        serde_json::to_vec_pretty(&receipt).map_err(|e| invalid(e.to_string()))?,
    )
    .map_err(io_error(&written))?;
    // Only once the import succeeded: a failed one leaves the person's capture setting alone.
    space.set_setting("capture.enabled", Some("false"), by)?;
    Ok(receipt)
}

/// The plan's groups, id to trimmed name, after checking the groups and the documents.
fn checked_groups(plan: &Plan) -> Result<BTreeMap<String, String>> {
    let groups: BTreeMap<_, _> = plan
        .groups
        .iter()
        .map(|g| (g.id.clone(), g.name.trim().to_owned()))
        .collect();
    if groups.len() != plan.groups.len()
        || groups.is_empty()
        || groups.values().any(|n| n.is_empty())
    {
        return Err(invalid(
            "Every group needs a unique id and a nonempty name.",
        ));
    }
    let mut paths = BTreeSet::new();
    for doc in &plan.documents {
        if !safe(&doc.path) || !paths.insert(doc.path.clone()) || !groups.contains_key(&doc.project)
        {
            return Err(invalid(
                "Invalid document path, duplicate document or missing project assignment.",
            ));
        }
    }
    Ok(groups)
}

/// Checks the plan against the source as it is now and copies the files it imports into
/// `staging/input`, checking each copy. Returns the copy, which is what gets imported.
fn stage(plan: &Plan, staging: &Path) -> Result<PathBuf> {
    let has_source = plan.source.is_some() || !plan.mounts.is_empty();
    if has_source {
        let current = plan.again()?;
        if current.files != plan.files || current.documents.len() != plan.documents.len() {
            return Err(invalid(
                "Source changed since analysis. Analyze again before importing.",
            ));
        }
        for doc in &plan.documents {
            if !current
                .documents
                .iter()
                .any(|n| n.path == doc.path && n.digest == doc.digest)
            {
                return Err(invalid("Source document plan changed. Analyze again."));
            }
        }
    } else if plan.mode != Mode::Empty || !plan.documents.is_empty() || !plan.files.is_empty() {
        return Err(invalid("Invalid empty-start plan."));
    }
    let input = staging.join("input");
    fs::create_dir(&input).map_err(io_error(&input))?;
    if has_source {
        let selected: BTreeSet<_> = plan
            .documents
            .iter()
            .filter(|n| n.include)
            .map(|n| n.path.as_str())
            .collect();
        for file in &plan.files {
            if !safe(&file.path) {
                return Err(invalid("Unsafe source path."));
            }
            if file.path.ends_with(".md") && !selected.contains(file.path.as_str()) {
                continue;
            }
            let source_file = plan
                .locate(&file.path)
                .ok_or_else(|| invalid("Unsafe source path."))?;
            if fs::symlink_metadata(&source_file)
                .map_err(io_error(&source_file))?
                .file_type()
                .is_symlink()
                || digest(&source_file)? != file.digest
            {
                return Err(invalid("Source changed during import. Analyze again."));
            }
            let out = input.join(&file.path);
            fs::create_dir_all(out.parent().unwrap()).map_err(io_error(&out))?;
            fs::copy(&source_file, &out).map_err(io_error(&source_file))?;
            // The importer keeps the dates of the files it reads: give the copy the source's.
            if let Ok(modified) = fs::metadata(&source_file).and_then(|m| m.modified()) {
                let _ = fs::File::options()
                    .write(true)
                    .open(&out)
                    .and_then(|f| f.set_modified(modified));
            }
            if digest(&out)? != file.digest {
                return Err(invalid("Source changed while copying. Analyze again."));
            }
        }
    }
    if has_source && plan.again()?.files != plan.files {
        return Err(invalid(
            "Source changed while copying. Analyze again; no space was published.",
        ));
    }
    Ok(input)
}

/// Imports the staged `input` into `space` and makes the plan's project nodes, returning the
/// receipt to write. `before` holds the nodes the space had already, which are left alone and
/// are not counted as imported.
fn fill(
    space: &mut Space,
    plan: &Plan,
    groups: &BTreeMap<String, String>,
    input: &Path,
    destination: &Path,
    before: &BTreeSet<knode_format::NodeId>,
    by: &Provenance,
) -> Result<Receipt> {
    let mut import = crate::import(space, input, by)?;
    let attachment_links = attach_source_references(space, input, plan, &mut import, before, by)?;
    if !import.skipped.is_empty() {
        return Err(invalid(format!(
            "Import could not preserve {}. Nothing was published. Review source warnings and excluded documents.",
            plural(import.skipped.len(), "item")
        )));
    }
    let nodes: Vec<_> = space
        .recent(usize::try_from(space.node_count()?).unwrap_or(usize::MAX))?
        .into_iter()
        .filter(|n| !before.contains(&n.id))
        .collect();
    if nodes.len() != plan.documents.iter().filter(|d| d.include).count() {
        return Err(invalid(
            "Source note IDs would merge documents. Nothing was published; exclude duplicates or repair their IDs before importing.",
        ));
    }
    let mut contexts = BTreeMap::new();
    let mut unresolved = BTreeMap::new();
    // A group inside another (a project in a folder of projects) belongs to its parent's index.
    let parents: BTreeMap<String, String> = groups
        .iter()
        .filter_map(|(id, name)| {
            let (parent, _) = id.rsplit_once('/')?;
            let parent = groups.get(parent)?;
            (parent != name).then(|| (name.clone(), parent.clone()))
        })
        .collect();
    let mut owner: BTreeMap<knode_format::NodeId, String> = BTreeMap::new();
    let mut members: BTreeMap<String, Vec<(&Document, knode_format::NodeId)>> = BTreeMap::new();
    for doc in plan.documents.iter().filter(|d| d.include) {
        let project = &groups[&doc.project];
        for node in space.find_by_property(crate::property_keys::PATH, &doc.path)? {
            if before.contains(&node.id) {
                continue;
            }
            owner.insert(node.id, project.clone());
            members
                .entry(project.clone())
                .or_default()
                .push((doc, node.id));
        }
    }
    // Links between notes of different projects say how the projects relate.
    let mut related: BTreeMap<(String, String), usize> = BTreeMap::new();
    for (from, project) in &owner {
        for link in space.links_from(from)? {
            if let Some(other) = owner.get(&link.to)
                && other != project
            {
                let pair = if project < other {
                    (project.clone(), other.clone())
                } else {
                    (other.clone(), project.clone())
                };
                *related.entry(pair).or_default() += 1;
            }
        }
    }
    // A group whose notes link to a large share of the others, such as a folder of maps or
    // dashboards, is an index of everything rather than a related project: leave its pairs out.
    let total = groups.values().collect::<BTreeSet<_>>().len();
    let mut reach: BTreeMap<&str, usize> = BTreeMap::new();
    for (a, b) in related.keys() {
        *reach.entry(a).or_default() += 1;
        *reach.entry(b).or_default() += 1;
    }
    let hubs: BTreeSet<String> = reach
        .into_iter()
        .filter(|(_, n)| *n >= 5 && *n * 5 >= total)
        .map(|(name, _)| name.to_owned())
        .collect();
    related.retain(|(a, b), _| !hubs.contains(a) && !hubs.contains(b));
    let names: BTreeSet<_> = groups.values().cloned().collect();
    for project in &names {
        let has_children = parents.values().any(|p| p == project);
        if !members.contains_key(project) && !has_children && plan.mode == Mode::Vault {
            continue;
        }
        // A node of kind `project` (format kind `project`): the app and MCP list it as one, so
        // it keeps the project's own name even when a note has the same title.
        let context = space.create_node(
            NewNode {
                kind: PROJECT_KIND.into(),
                title: project.clone(),
                ..Default::default()
            },
            by,
        )?;
        space.set_property(&context.id, "onboarding.generated", "project-context", by)?;
        contexts.insert(project.clone(), context.id);
    }
    for (project, id) in &contexts {
        let mine = members.get(project).map(Vec::as_slice).unwrap_or_default();
        let folders: BTreeSet<_> = mine.iter().map(|(doc, _)| doc.project.as_str()).collect();
        let mut body = format!("# {project}\n\n");
        if mine.is_empty() {
            body.push_str("A folder of projects. ");
        } else {
            body.push_str(&format!(
                "Index of the {} imported from {}. ",
                plural(mine.len(), "note"),
                folders
                    .iter()
                    .map(|f| if *f == "shared" || *f == "project" {
                        "the top of the source".to_owned()
                    } else {
                        format!("`{}/`", f.replace('`', " "))
                    })
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        body.push_str("Onboarding made this project from the folder structure; edit this text freely. Each imported note is part of it.\n");
        if !mine.is_empty() {
            let mut key: Vec<_> = mine.iter().collect();
            key.sort_by_key(|(doc, _)| {
                (
                    doc.path.matches('/').count(),
                    importance(&doc.path),
                    &doc.path,
                )
            });
            body.push_str("\n## Start here\n\n");
            for (doc, node) in key.iter().take(8) {
                body.push_str(&format!(
                    "- [[{node}|{}]] — `{}`\n",
                    doc.title.replace([']', '|'], " "),
                    doc.path.replace('`', " ")
                ));
            }
        }
        let children: Vec<_> = parents
            .iter()
            .filter(|(_, parent)| *parent == project)
            .filter_map(|(child, _)| contexts.get(child).map(|c| (child, c)))
            .collect();
        if !children.is_empty() {
            body.push_str("\n## Projects inside\n\n");
            for (child, child_id) in &children {
                body.push_str(&format!(
                    "- [[{child_id}|{}]]\n",
                    child.replace([']', '|'], " ")
                ));
            }
        }
        let mut near: Vec<_> = related
            .iter()
            .filter_map(|((a, b), n)| {
                let other = if a == project {
                    b
                } else if b == project {
                    a
                } else {
                    return None;
                };
                Some((*n, other, contexts.get(other)?))
            })
            .collect();
        near.sort_by(|x, y| y.0.cmp(&x.0).then(x.1.cmp(y.1)));
        if !near.is_empty() {
            body.push_str("\n## Related\n\n");
            for (n, other, other_id) in near.iter().take(12) {
                let s = if *n == 1 { "" } else { "s" };
                body.push_str(&format!(
                    "- [[{other_id}|{}]] — {n} link{s} between their notes\n",
                    other.replace([']', '|'], " ")
                ));
            }
        }
        space.update_node(
            id,
            knode_format::NodeUpdate {
                body: Some(body),
                ..Default::default()
            },
            by,
        )?;
        for (_, node) in mine {
            space.link(node, id, "part-of", by)?;
        }
        if let Some(parent) = parents.get(project).and_then(|p| contexts.get(p)) {
            space.link(id, parent, "part-of", by)?;
        }
    }
    for (a, b) in related.keys() {
        if let (Some(a), Some(b)) = (contexts.get(a), contexts.get(b)) {
            space.link(a, b, knode_format::link_kinds::RELATED, by)?;
        }
    }
    let contexts: BTreeMap<String, String> = contexts
        .into_iter()
        .map(|(name, id)| (name, id.to_string()))
        .collect();
    let skipped: Vec<String> = plan
        .documents
        .iter()
        .filter(|d| !d.include)
        .map(|d| link_key(&d.path))
        .collect();
    let mut left_out = BTreeMap::new();
    for node in nodes {
        let pending = space.unresolved_links(&node.id)?;
        if !pending.is_empty() {
            let key = space
                .property(&node.id, crate::property_keys::PATH)?
                .unwrap_or(node.title);
            let (expected, missing): (Vec<_>, Vec<_>) = pending
                .into_iter()
                .partition(|target| names_left_out(target, &skipped));
            if !missing.is_empty() {
                unresolved.insert(key.clone(), missing);
            }
            if !expected.is_empty() {
                left_out.insert(key, expected);
            }
        }
    }
    Ok(Receipt {
        space_id: space.manifest().id.clone(),
        destination: destination.to_path_buf(),
        plan: plan.clone(),
        import,
        contexts,
        unresolved,
        left_out,
        attachment_links,
        applied_into: false,
    })
}
/// Notes to list first in a project's index: its readme, status and agent instructions.
fn importance(path: &str) -> usize {
    let stem = path
        .rsplit('/')
        .next()
        .unwrap_or(path)
        .trim_end_matches(".md")
        .to_lowercase();
    [
        "readme", "estado", "status", "index", "overview", "claude", "agents", "roadmap",
    ]
    .iter()
    .position(|k| *k == stem)
    .unwrap_or(usize::MAX)
}
fn relative_asset(parent: &str, target: &str) -> Option<String> {
    if target.starts_with('/') || target.contains('\\') {
        return None;
    }
    let joined = if parent.is_empty() {
        target.to_owned()
    } else {
        format!("{parent}/{target}")
    };
    let mut parts = Vec::new();
    for part in joined.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            value => parts.push(value),
        }
    }
    let path = parts.join("/");
    safe(&path).then_some(path)
}
fn attach_source_references(
    space: &mut Space,
    input: &Path,
    plan: &Plan,
    report: &mut ImportReport,
    before: &BTreeSet<knode_format::NodeId>,
    by: &Provenance,
) -> Result<Vec<AttachmentLink>> {
    let assets: BTreeSet<_> = plan
        .files
        .iter()
        .filter(|f| !f.path.to_lowercase().ends_with(".md"))
        .map(|f| f.path.as_str())
        .collect();
    let mut adapted = Vec::new();
    let mut used = BTreeSet::new();
    for doc in plan.documents.iter().filter(|d| d.include) {
        let parent = doc.path.rsplit_once('/').map_or("", |(p, _)| p);
        for summary in space.find_by_property(crate::property_keys::PATH, &doc.path)? {
            if before.contains(&summary.id) {
                continue;
            }
            let Some(node) = space.get_node(&summary.id)? else {
                continue;
            };
            let mut body = node.body.clone();
            for (written, wiki) in references(&node.body) {
                let target = target_of(&written);
                let target = target.as_str();
                // Attachments only: links to code or other text files stay as written.
                if !is_asset(target) {
                    continue;
                }
                if wiki && !space.find_by_title(target)?.is_empty() {
                    continue;
                }
                let source = resolve_asset(parent, target, &assets);
                let Some(source) = source else {
                    continue;
                };
                let attachment = space.attach_file(&node.id, input.join(&source), by)?;
                if wiki {
                    body = knode_md::rename_links(&body, target, &attachment.name);
                } else {
                    body = crate::attachments::files_to_blob_urls(
                        &body,
                        &BTreeMap::from([(written, attachment.hash.clone())]),
                    );
                }
                used.insert(source.clone());
                adapted.push(AttachmentLink {
                    document: doc.path.clone(),
                    source,
                    name: attachment.name,
                });
            }
            if body != node.body {
                space.update_node(
                    &node.id,
                    knode_format::NodeUpdate {
                        body: Some(body),
                        ..Default::default()
                    },
                    by,
                )?;
            }
        }
    }
    report.attachments.retain(|path| !used.contains(path));
    for path in used {
        if !report.attached.contains(&path) {
            report.attached.push(path);
        }
    }
    report.attached.sort();
    Ok(adapted)
}

/// The name of a space without the `-archive-<stamp>` its archive added, so a recovered space
/// archived again is `Work-archive-<new stamp>`, not `Work-archive-<old>-archive-<new>`.
fn unarchived_stem(stem: &str) -> &str {
    match stem.rsplit_once("-archive-") {
        Some((base, stamp)) if !stamp.is_empty() && stamp.bytes().all(|b| b.is_ascii_digit()) => {
            unarchived_stem(base)
        }
        _ => stem,
    }
}

/// Archive, never delete, an onboarding-created package. Close all service/editor handles first.
/// Reopen the returned .knode path to recover it; sources are never touched.
pub fn archive(path: &Path) -> Result<PathBuf> {
    let path = path.canonicalize().map_err(io_error(path))?;
    let receipt: Receipt =
        serde_json::from_slice(&fs::read(path.join(RECEIPT)).map_err(io_error(&path))?)
            .map_err(|e| invalid(e.to_string()))?;
    let manifest = Manifest::read(&path)?;
    if receipt.space_id != manifest.id {
        return Err(invalid("Import receipt does not match this space."));
    }
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|e| invalid(e.to_string()))?
        .as_nanos();
    let target = path.with_file_name(format!(
        "{}-archive-{stamp}.knode",
        unarchived_stem(&path.file_stem().unwrap().to_string_lossy())
    ));
    if target.exists() {
        return Err(invalid("Archive destination already exists."));
    }
    fs::rename(&path, &target).map_err(io_error(&path))?;
    Ok(target)
}

fn plural(n: usize, noun: &str) -> String {
    if n == 1 {
        format!("1 {noun}")
    } else {
        format!("{n} {noun}s")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use knode_format::NodeId;
    #[test]
    fn review_merge_exclude_import_and_archive_preserve_originals() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("vault");
        fs::create_dir_all(root.join("A")).unwrap();
        fs::create_dir_all(root.join("B")).unwrap();
        fs::create_dir_all(root.join("node_modules/pkg")).unwrap();
        fs::write(
            root.join("A/Plan.md"),
            "See [[Other]], [[../Skip.md]] and [[Nowhere]].",
        )
        .unwrap();
        fs::write(root.join("B/Other.md"), "original").unwrap();
        fs::write(root.join("Skip.md"), "excluded").unwrap();
        fs::write(root.join("node_modules/pkg/README.md"), "dependency").unwrap();
        let mut plan = analyze(Some(&root), Mode::Vault).unwrap();
        assert_eq!(plan.documents.len(), 3);
        for group in &mut plan.groups {
            group.name = "Merged project".into();
        }
        plan.documents
            .iter_mut()
            .find(|d| d.path == "Skip.md")
            .unwrap()
            .include = false;
        let dest = dir.path().join("Work.knode");
        let receipt = apply(&plan, &dest, "Work", &Provenance::person("Tester")).unwrap();
        assert_eq!(receipt.contexts.len(), 1);
        // A link to a document left out in review is expected; one to nothing is reported.
        // Relative links wait under the path they name (format, relative links): `Skip`.
        assert_eq!(receipt.left_out["A/Plan.md"], ["Skip"]);
        assert_eq!(receipt.unresolved["A/Plan.md"], ["Nowhere"]);
        let space = Space::open(&dest).unwrap();
        assert_eq!(space.node_count().unwrap(), 3);
        assert_eq!(
            space.setting("capture.enabled").unwrap().as_deref(),
            Some("false")
        );
        assert_eq!(
            space
                .links_from(&space.find_by_title("Plan").unwrap()[0].id)
                .unwrap()
                .len(),
            2
        );
        let from = space.find_by_title("Plan").unwrap()[0].id;
        assert!(matches!(
            space.resolve_link(&from, "B/Other#Section").unwrap(),
            Some(knode_format::LinkTarget::Node(_))
        ));
        drop(space);
        assert_eq!(
            fs::read_to_string(root.join("B/Other.md")).unwrap(),
            "original"
        );
        assert!(apply(&plan, &dest, "Work", &Provenance::system()).is_err());
        let archived = archive(&dest).unwrap();
        assert!(!dest.exists());
        assert!(archived.exists());
        assert_eq!(Space::open(&archived).unwrap().node_count().unwrap(), 3);
        // Archived again after recovery, the name keeps one archive stamp.
        let again = archive(&archived).unwrap();
        let name = again.file_name().unwrap().to_string_lossy().into_owned();
        assert!(
            name.starts_with("Work-archive-") && name.matches("-archive-").count() == 1,
            "{name}"
        );
    }
    #[test]
    fn rejects_stale_plans_and_source_destinations_without_partial_spaces() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("A.md"), "old").unwrap();
        let plan = analyze(Some(dir.path()), Mode::Project).unwrap();
        let dest = dir.path().join("Nested.knode");
        assert!(apply(&plan, &dest, "Nested", &Provenance::system()).is_err());
        assert!(!dest.exists());
        fs::write(dir.path().join("A.md"), "changed").unwrap();
        let parent = tempfile::tempdir().unwrap();
        let dest = parent.path().join("Work.knode");
        assert!(apply(&plan, &dest, "Work", &Provenance::system()).is_err());
        assert!(!dest.exists());
    }
    #[test]
    fn shared_relative_and_colliding_assets_are_kept_without_changing_source() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("vault");
        for folder in ["Notes", "assets/one", "assets/two"] {
            fs::create_dir_all(source.join(folder)).unwrap();
        }
        fs::write(
            source.join("assets/one/photo.png"),
            b"first synthetic image",
        )
        .unwrap();
        fs::write(
            source.join("assets/two/photo.png"),
            b"second synthetic image",
        )
        .unwrap();
        fs::write(source.join("assets/unique.pdf"), b"synthetic pdf").unwrap();
        let original = "![[assets/one/photo.png|caption]] ![[assets/two/photo.png]] ![reading](../assets/unique.pdf) `![[assets/one/photo.png]]`";
        fs::write(source.join("Notes/Plan.md"), original).unwrap();
        let plan = analyze(Some(&source), Mode::Vault).unwrap();
        let destination = dir.path().join("Assets.knode");
        let receipt = apply(&plan, &destination, "Assets", &Provenance::person("Tester")).unwrap();
        assert_eq!(receipt.import.attached.len(), 3);
        let space = Space::open(&destination).unwrap();
        let id = space.find_by_title("Plan").unwrap()[0].id;
        assert_eq!(space.attachments(&id).unwrap().len(), 3);
        let body = space.get_node(&id).unwrap().unwrap().body;
        assert!(body.contains("![[photo.png|caption]]"));
        assert!(body.contains("![[photo 2.png]]"));
        assert!(body.contains("knode:blob/"));
        assert!(body.contains("`![[assets/one/photo.png]]`"));
        assert_eq!(
            fs::read_to_string(source.join("Notes/Plan.md")).unwrap(),
            original
        );
    }

    #[test]
    fn repositories_split_folders_of_projects_and_skip_other_checkouts() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("vault");
        let write = |path: &str, text: &str| {
            let path = root.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        };
        // A folder of two repositories, with notes about the whole and two linked checkouts.
        write("Org/notes/Plan.md", "The plan for the organization.");
        write("Org/alpha/README.md", "Alpha builds on [[Beta notes]].");
        write("Org/beta/Beta notes.md", "Beta.");
        fs::create_dir_all(root.join("Org/alpha/.git")).unwrap();
        fs::create_dir_all(root.join("Org/beta/.git")).unwrap();
        write(
            "Org/beta-wt/.git",
            "gitdir: /elsewhere/.git/worktrees/beta-wt\n",
        );
        write("Org/beta-wt/Beta notes.md", "Beta.");
        write("Org/alpha/brand/.git", "gitdir: ../.git/modules/brand\n");
        write("Org/alpha/brand/README.md", "Shared brand.");
        // An attachment, a link to code and a file nothing references.
        write(
            "Solo/README.md",
            "![shot](shot.png) and [the code](main.rs).",
        );
        write("Solo/shot.png", "synthetic image");
        write("Solo/main.rs", "fn main() {}");
        write("Solo/unused.png", "unused image");
        // A folder of maps linking every project is an index, not a related project.
        let mut maps = String::new();
        for i in 1..=5 {
            write(&format!("P{i}/Note {i}.md"), "A project.");
            maps.push_str(&format!("[[Note {i}]] "));
        }
        write("Maps/All.md", &maps);
        let plan = analyze(Some(&root), Mode::Vault).unwrap();
        let ids: BTreeSet<_> = plan.groups.iter().map(|g| g.id.as_str()).collect();
        for id in ["Org", "Org/alpha", "Org/beta", "Solo", "Maps"] {
            assert!(ids.contains(id), "{id} in {ids:?}");
        }
        assert!(!ids.contains("Org/notes"));
        assert!(
            plan.documents
                .iter()
                .all(|d| !d.path.contains("beta-wt") && !d.path.contains("brand"))
        );
        let files: BTreeSet<_> = plan.files.iter().map(|f| f.path.as_str()).collect();
        assert!(files.contains("Solo/shot.png"));
        for key in [
            "onboarding.excluded.worktrees",
            "onboarding.excluded.submodules",
        ] {
            assert!(plan.notices.iter().any(|n| n.key == key), "{key}");
        }
        // A plan saved by an older Knode has no notices.
        let mut old = serde_json::to_value(&plan).unwrap();
        old.as_object_mut().unwrap().remove("notices");
        assert!(
            serde_json::from_value::<Plan>(old)
                .unwrap()
                .notices
                .is_empty()
        );
        assert!(!files.contains("Solo/unused.png") && !files.contains("Solo/main.rs"));
        assert!(
            plan.warnings
                .iter()
                .any(|w| w.starts_with("Excluded 1 git worktrees"))
        );
        assert!(
            plan.warnings
                .iter()
                .any(|w| w.starts_with("Excluded 1 git submodules"))
        );

        let dest = dir.path().join("Org.knode");
        let receipt = apply(&plan, &dest, "Org", &Provenance::person("Tester")).unwrap();
        let space = Space::open(&dest).unwrap();
        let context = |name: &str| NodeId::parse(&receipt.contexts[name]).unwrap();
        let parts = space.links_from(&context("alpha")).unwrap();
        assert!(
            parts
                .iter()
                .any(|l| l.kind == "part-of" && l.to == context("Org"))
        );
        let related: Vec<_> = receipt
            .contexts
            .values()
            .flat_map(|id| space.links_from(&NodeId::parse(id).unwrap()).unwrap())
            .filter(|l| l.kind == knode_format::link_kinds::RELATED)
            .collect();
        assert_eq!(related.len(), 1);
        let pair = BTreeSet::from([related[0].from, related[0].to]);
        assert_eq!(pair, BTreeSet::from([context("alpha"), context("beta")]));
        let readme = space
            .find_by_property(crate::property_keys::PATH, "Solo/README.md")
            .unwrap();
        assert_eq!(space.attachments(&readme[0].id).unwrap().len(), 1);
        assert_eq!(
            space.get_node(&context("Org")).unwrap().unwrap().kind,
            "project"
        );
        let body = space.get_node(&context("Org")).unwrap().unwrap().body;
        assert!(body.contains("## Projects inside") && !body.contains("To be filled"));
    }

    /// Runs `git` in `dir`; false when git is not installed, so the test can skip.
    fn run_git(dir: &Path, args: &[&str]) -> bool {
        std::process::Command::new("git")
            .args([
                "-c",
                "user.name=Tester",
                "-c",
                "user.email=tester@example.invalid",
            ])
            .args(args)
            .current_dir(dir)
            .output()
            .is_ok_and(|o| o.status.success())
    }

    #[test]
    fn vault_repositories_propose_their_tracked_documents_unchecked() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("vault");
        let write = |path: &str, text: &str| {
            let path = root.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        };
        write("Ideas.md", "My own note.");
        write("Org/alpha/README.md", "Tracked readme.");
        write("Org/alpha/docs/Guide.md", "Tracked guide.");
        write("Org/alpha/Status.md", "Untracked status note.");
        write("Org/beta/README.md", "Tracked with index version 4.");
        write("Org/beta/notes/Log.md", "Ignored log.");
        write("Org/beta/.gitignore", "notes/\n");
        // A repository whose index cannot be read keeps its documents checked.
        write("Org/gamma/README.md", "No index.");
        fs::create_dir_all(root.join("Org/gamma/.git")).unwrap();
        // The vault's own repository tracks the person's notes: they stay checked.
        if !run_git(&root, &["init", "-q"]) {
            eprintln!("git is not installed; skipping");
            return;
        }
        run_git(&root, &["add", "Ideas.md"]);
        let alpha = root.join("Org/alpha");
        run_git(&alpha, &["init", "-q"]);
        run_git(&alpha, &["add", "README.md", "docs/Guide.md"]);
        let beta = root.join("Org/beta");
        run_git(&beta, &["init", "-q"]);
        run_git(&beta, &["add", "README.md", ".gitignore"]);
        assert!(run_git(&beta, &["update-index", "--index-version", "4"]));
        let index = fs::read(beta.join(".git/index")).unwrap();
        assert_eq!(index[4..8], 4u32.to_be_bytes());
        assert_eq!(
            tracked(&beta).unwrap(),
            BTreeSet::from([".gitignore".to_owned(), "README.md".to_owned()])
        );

        let plan = analyze(Some(&root), Mode::Vault).unwrap();
        let include: BTreeMap<_, _> = plan
            .documents
            .iter()
            .map(|d| (d.path.as_str(), d.include))
            .collect();
        assert_eq!(
            include,
            BTreeMap::from([
                ("Ideas.md", true),
                ("Org/alpha/README.md", false),
                ("Org/alpha/Status.md", true),
                ("Org/alpha/docs/Guide.md", false),
                ("Org/beta/README.md", false),
                ("Org/beta/notes/Log.md", true),
                ("Org/gamma/README.md", true),
            ])
        );
        assert!(
            plan.warnings
                .iter()
                .any(|w| w.starts_with("Unchecked 3 documents tracked by git"))
        );
        let said: Vec<_> = plan.notices.iter().map(|n| n.message.clone()).collect();
        assert_eq!(said, plan.warnings);
        assert_eq!(plan.notices[0].key, "onboarding.limits");
        let tracked = plan.notices.iter().find(|n| n.key == "onboarding.tracked");
        assert_eq!(tracked.unwrap().args[0], "3");
        let repository: BTreeMap<_, _> = plan
            .documents
            .iter()
            .map(|d| (d.path.as_str(), d.repository.as_deref()))
            .collect();
        assert_eq!(repository["Org/alpha/docs/Guide.md"], Some("Org/alpha"));
        assert_eq!(repository["Org/beta/README.md"], Some("Org/beta"));
        assert_eq!(repository["Org/alpha/Status.md"], None);
        assert_eq!(repository["Ideas.md"], None);
        // A single project brings its own documentation, tracked or not.
        let project = analyze(Some(&alpha), Mode::Project).unwrap();
        assert!(project.documents.iter().all(|d| d.include));
    }

    #[test]
    fn the_agent_guide_asks_once_covers_an_existing_space_and_reports_tokens() {
        let guide = agent_guide(&[PathBuf::from("/Users/ada/Notes")]);
        assert!(guide.contains("in one batch"));
        assert!(guide.contains("## If they already have a space"));
        assert!(guide.contains("merge or replace"));
        assert!(guide.contains("knode onboard archive --target <old space>"));
        assert!(guide.contains("connect the agents to it"));
        assert!(guide.contains("how many tokens the onboarding used"));

        // "Ask in step 3 whether to merge or replace" has its question in step 3's list.
        let step3 = guide_section(&guide, "## 3. Ask the person once");
        assert!(step3.contains("whether to merge or replace it"), "{step3}");
        // Starting from nothing brings Claude Code's memory with its importer when there is one.
        let nothing = guide_section(&guide, "## Starting from nothing");
        assert!(
            nothing
                .contains("import --from claude-code-memory` when `knode import --help` lists it"),
            "{nothing}"
        );
        // The folder names of `~/.claude/projects/` keep only ASCII letters and digits.
        let step0 = guide_section(&guide, "## 0. Find out where the person starts")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        assert!(
            step0.contains("every character that is not an ASCII letter or digit"),
            "{step0}"
        );
    }

    #[test]
    fn the_agent_guide_and_prompt_name_the_source() {
        let source = Path::new("/Users/ada/Notes");
        let guide = agent_guide(&[source.to_path_buf()]);
        assert!(guide.contains("Source folder: /Users/ada/Notes"));
        assert!(guide.contains("knode onboard analyze --mode vault --source \"/Users/ada/Notes\""));
        assert!(!guide.contains("{source}"));
        let prompt = agent_prompt(&[source.to_path_buf()]);
        assert!(prompt.contains("knode onboard guide --source \"/Users/ada/Notes\""));
        assert!(agent_prompt(&[]).contains("Ask me which folder"));
        assert!(
            agent_prompt(&[PathBuf::from("/Users/ada/Notes/")])
                .contains("--source \"/Users/ada/Notes\"")
        );
        let unknown = agent_guide(&[]);
        assert!(
            unknown.contains("Ask the person which folder")
                && unknown.contains("--source \"<source>\"")
        );
    }

    /// The section of the guide that starts with `heading`, up to the next `## ` heading.
    fn guide_section(guide: &str, heading: &str) -> String {
        let start = guide.find(heading).expect(heading);
        let rest = &guide[start + heading.len()..];
        let end = rest.find("\n## ").unwrap_or(rest.len());
        rest[..end].to_owned()
    }

    #[test]
    fn starting_from_nothing_sets_up_the_space_the_agent_is_connected_to() {
        let guide = agent_guide(&[]);
        let section = guide_section(&guide, "## Starting from nothing");
        let first = section
            .split("\n2. ")
            .next()
            .unwrap()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        assert!(
            first.contains("Set up the space you are connected to"),
            "{first}"
        );
        assert!(first.contains("do not create another one"), "{first}");
        // `knode init` only when there is no space at all, after being told to use the one
        // connected.
        let init = first.find("knode init").unwrap();
        let only = first.find("Only when there is no space at all").unwrap();
        assert!(only < init, "{first}");
    }

    #[test]
    fn starting_from_nothing_sets_capture_first_and_from_now_on() {
        let guide = agent_guide(&[]);
        let section = guide_section(&guide, "## Starting from nothing")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        // A new space waits for setup instead of capturing from the start, and capture is set
        // before folders and notes end that wait.
        assert!(!section.contains("from the start"), "{section}");
        assert!(
            section.contains("captures nothing until it is set up"),
            "{section}"
        );
        let capture = section.find("knode spaces capture").unwrap();
        let folders = section.find("folders add").unwrap();
        assert!(capture < folders, "{section}");
        assert!(
            section.contains("from now on (earlier ones stay out)"),
            "{section}"
        );
        // The question the person answers matches what `capture on` does.
        let step3 = guide_section(&guide, "## 3. Ask the person once");
        assert!(step3.contains("from now on"), "{step3}");
    }

    #[test]
    fn a_space_is_set_up_by_a_receipt_a_project_or_a_few_notes_of_a_person() {
        use knode_format::kinds;
        let dir = tempfile::tempdir().unwrap();
        let mut space = Space::create(dir.path().join("Fresh.knode"), "Fresh").unwrap();
        assert!(!is_set_up(&space).unwrap());

        // Conversations, what agents wrote and examples do not count.
        let agent = Provenance::agent("claude-code");
        let person = Provenance::person("Ada");
        let mut chat = NewNode::note("A session", "");
        chat.kind = kinds::CONVERSATION.into();
        space.create_node(chat, &agent).unwrap();
        for i in 0..5 {
            let note = NewNode::note(format!("Saved {i}"), "");
            space.create_node(note, &agent).unwrap();
        }
        let welcome = NewNode::note("Example: Welcome to Knode", "");
        space.create_node(welcome, &person).unwrap();
        for i in 0..SET_UP_NOTES - 1 {
            let note = NewNode::note(format!("Mine {i}"), "");
            space.create_node(note, &person).unwrap();
        }
        assert!(!is_set_up(&space).unwrap());

        // A few notes of the person do.
        space
            .create_node(NewNode::note("One more", ""), &person)
            .unwrap();
        assert!(is_set_up(&space).unwrap());

        // So does a project, made by anyone.
        let mut space = Space::create(dir.path().join("Project.knode"), "Project").unwrap();
        let mut project = NewNode::note("Web", "");
        project.kind = kinds::PROJECT.into();
        space.create_node(project, &agent).unwrap();
        assert!(is_set_up(&space).unwrap());

        // And the receipt of an onboarding.
        let space = Space::create(dir.path().join("Onboarded.knode"), "Onboarded").unwrap();
        fs::write(space.path().join(RECEIPT), "{}").unwrap();
        assert!(is_set_up(&space).unwrap());
    }

    #[test]
    fn applies_into_a_space_that_is_not_set_up_and_keeps_what_it_held() {
        use knode_format::kinds;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("vault");
        fs::create_dir_all(root.join("Web")).unwrap();
        fs::create_dir_all(root.join("Book")).unwrap();
        fs::write(root.join("Web/Plan.md"), "See [[Draft]].").unwrap();
        fs::write(root.join("Book/Draft.md"), "chapter one").unwrap();
        let plan = analyze(Some(&root), Mode::Vault).unwrap();

        // A fresh default space holding conversations captured before onboarding.
        let path = dir.path().join("Memory.knode");
        let mut space = Space::create(&path, "Memory").unwrap();
        let agent = Provenance::agent("claude-code");
        let mut chat = NewNode::note("A session", "captured");
        chat.kind = kinds::CONVERSATION.into();
        let chat = space.create_node(chat, &agent).unwrap();
        let person = Provenance::person("Ada");
        // Choosing about capture answers the offer of a setup, and a plan can still come in.
        assert!(!setup_was_answered(&space).unwrap());
        space
            .set_setting(
                knode_format::setting_keys::CAPTURE_ENABLED,
                Some("off"),
                &person,
            )
            .unwrap();
        assert!(setup_was_answered(&space).unwrap());
        assert!(!is_set_up(&space).unwrap());
        let receipt = apply_into(&plan, &mut space, &person).unwrap();

        assert!(receipt.applied_into);
        assert_eq!(receipt.space_id, space.manifest().id);
        assert_eq!(receipt.destination, path.canonicalize().unwrap());
        assert_eq!(receipt.contexts.len(), 2);
        assert!(path.join(RECEIPT).exists());
        // The conversation stays, next to the two notes and their two projects.
        assert_eq!(space.node_count().unwrap(), 5);
        assert_eq!(space.get_node(&chat.id).unwrap().unwrap().body, "captured");
        assert_eq!(space.projects().unwrap().len(), 2);
        let plan_note = space.find_by_title("Plan").unwrap()[0].id;
        let web = NodeId::parse(&receipt.contexts["Web"]).unwrap();
        assert!(
            space
                .links_from(&plan_note)
                .unwrap()
                .iter()
                .any(|l| l.to == web && l.kind == "part-of")
        );
        assert_eq!(
            space.setting("capture.enabled").unwrap().as_deref(),
            Some("false")
        );
        // Nothing is left next to the space, and the source is unchanged.
        let left: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with(".knode-onboarding-"))
            .collect();
        assert!(left.is_empty(), "{left:?}");
        assert_eq!(
            fs::read_to_string(root.join("Book/Draft.md")).unwrap(),
            "chapter one"
        );

        // Now it is set up: applying again is refused and writes nothing.
        assert!(is_set_up(&space).unwrap());
        let again = apply_into(&plan, &mut space, &person).unwrap_err();
        assert!(again.to_string().contains("already set up"), "{again}");
        assert_eq!(space.node_count().unwrap(), 5);

        // Archive still puts it aside, with what it held before.
        drop(space);
        let archived = archive(&path).unwrap();
        assert!(!path.exists());
        assert_eq!(Space::open(&archived).unwrap().node_count().unwrap(), 5);
    }

    #[test]
    fn applying_into_a_set_up_space_or_over_its_notes_writes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("vault");
        fs::create_dir_all(&root).unwrap();
        let person = Provenance::person("Ada");

        // A space with notes of its person is someone's memory already.
        fs::write(root.join("Plan.md"), "plan").unwrap();
        let plan = analyze(Some(&root), Mode::Project).unwrap();
        let mut space = Space::create(dir.path().join("Used.knode"), "Used").unwrap();
        for i in 0..SET_UP_NOTES {
            space
                .create_node(NewNode::note(format!("Mine {i}"), ""), &person)
                .unwrap();
        }
        let refused = apply_into(&plan, &mut space, &person).unwrap_err();
        assert!(refused.to_string().contains("already set up"), "{refused}");
        assert_eq!(space.node_count().unwrap(), SET_UP_NOTES as u64);
        assert!(!space.path().join(RECEIPT).exists());

        // A note of the source with the id of one already in the space is refused before any
        // write, rather than overwriting it.
        let mut space = Space::create(dir.path().join("Fresh.knode"), "Fresh").unwrap();
        let taken = space
            .create_node(NewNode::note("Taken", "mine"), &Provenance::agent("codex"))
            .unwrap();
        fs::write(
            root.join("Plan.md"),
            format!("---\nid: {}\ntitle: Plan\n---\nplan", taken.id),
        )
        .unwrap();
        let plan = analyze(Some(&root), Mode::Project).unwrap();
        let refused = apply_into(&plan, &mut space, &person).unwrap_err();
        assert!(refused.to_string().contains("id of a note"), "{refused}");
        assert_eq!(space.node_count().unwrap(), 1);
        assert_eq!(space.get_node(&taken.id).unwrap().unwrap().body, "mine");
        assert!(!space.path().join(RECEIPT).exists());
        assert_eq!(space.setting("capture.enabled").unwrap(), None);
    }

    #[test]
    fn applying_into_a_space_that_already_imported_the_same_file_writes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let person = Provenance::person("Ada");

        // `Plan.md` was imported into the space before, by hand; the source has a `Plan.md`
        // without an id, which the importer would match by its path and overwrite.
        let earlier = dir.path().join("earlier");
        fs::create_dir_all(&earlier).unwrap();
        fs::write(earlier.join("Plan.md"), "the plan I kept").unwrap();
        let mut space = Space::create(dir.path().join("Memory.knode"), "Memory").unwrap();
        crate::import(&mut space, &earlier, &person).unwrap();
        space
            .set_setting("capture.enabled", Some("true"), &person)
            .unwrap();
        assert!(!is_set_up(&space).unwrap());
        let kept = space
            .find_by_property(crate::property_keys::PATH, "Plan.md")
            .unwrap();
        assert_eq!(kept.len(), 1);
        let count = space.node_count().unwrap();

        let root = dir.path().join("vault");
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("Plan.md"), "a newer plan").unwrap();
        let plan = analyze(Some(&root), Mode::Project).unwrap();
        let refused = apply_into(&plan, &mut space, &person).unwrap_err();
        assert!(refused.to_string().contains("same path"), "{refused}");
        assert_eq!(space.node_count().unwrap(), count);
        assert_eq!(
            space.get_node(&kept[0].id).unwrap().unwrap().body,
            "the plan I kept"
        );
        assert!(!space.path().join(RECEIPT).exists());
        assert_eq!(
            space.setting("capture.enabled").unwrap().as_deref(),
            Some("true")
        );

        // Nor a note carrying the id an earlier Knode recorded for a node (`markdown.id`).
        let mut space = Space::create(dir.path().join("Legacy.knode"), "Legacy").unwrap();
        let old = space
            .create_node(NewNode::note("Old plan", "mine"), &person)
            .unwrap();
        let legacy = knode_format::NodeId::parse("01K83N6V4W5D2XQJ0Y7RZ9T1AB").unwrap();
        space
            .set_property(
                &old.id,
                crate::property_keys::ID,
                &legacy.to_string(),
                &person,
            )
            .unwrap();
        fs::write(
            root.join("Plan.md"),
            format!("---\nid: {legacy}\ntitle: Plan\n---\nplan"),
        )
        .unwrap();
        let plan = analyze(Some(&root), Mode::Project).unwrap();
        let refused = apply_into(&plan, &mut space, &person).unwrap_err();
        assert!(refused.to_string().contains("id of a note"), "{refused}");
        assert_eq!(space.node_count().unwrap(), 1);
        assert_eq!(space.get_node(&old.id).unwrap().unwrap().body, "mine");
        assert!(!space.path().join(RECEIPT).exists());
        assert_eq!(space.setting("capture.enabled").unwrap(), None);
    }

    #[test]
    fn project_without_markdown_starts_with_one_editable_context() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("repo");
        fs::create_dir(&source).unwrap();
        fs::write(source.join("main.rs"), "fn main() {}").unwrap();
        let plan = analyze(Some(&source), Mode::Project).unwrap();
        assert_eq!(plan.groups.len(), 1);
        let receipt = apply(
            &plan,
            &dir.path().join("Project.knode"),
            "Project",
            &Provenance::person("Tester"),
        )
        .unwrap();
        assert_eq!(receipt.contexts.len(), 1);
    }

    #[test]
    fn several_separate_folders_become_one_space() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().canonicalize().unwrap();
        for (path, text) in [
            ("Documents/Client A/Brief.md", "See ![[logo.png]]."),
            ("dev/app/README.md", "The app."),
            ("other/app/Notes.md", "Another app, see [[Brief]]."),
        ] {
            let path = base.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        fs::write(
            base.join("Documents/Client A/logo.png"),
            b"\x89PNG\r\n\x1a\n",
        )
        .unwrap();
        let folders = [
            base.join("Documents/Client A"),
            base.join("dev/app"),
            base.join("other/app"),
            base.join("dev/app"),
        ];
        let plan = analyze_folders(&folders, Mode::Vault).unwrap();
        assert_eq!(plan.version, 2);
        assert_eq!(plan.source, None);
        let mounts: Vec<_> = plan.mounts.keys().map(String::as_str).collect();
        assert_eq!(mounts, ["Client A", "app", "app 2"]);
        let paths: Vec<_> = plan.documents.iter().map(|d| d.path.as_str()).collect();
        assert_eq!(
            paths,
            ["Client A/Brief.md", "app 2/Notes.md", "app/README.md"]
        );
        assert_eq!(plan.locate("app 2"), Some(base.join("other/app")));
        assert_eq!(plan.locate("elsewhere/x.md"), None);

        // As the app sends it back.
        let plan: Plan = serde_json::from_str(&serde_json::to_string(&plan).unwrap()).unwrap();
        let ada = Provenance::person("Ada");
        let inside = base.join("dev/app/Work.knode");
        assert!(apply(&plan, &inside, "Work", &ada).is_err());
        let dest = base.join("Work.knode");
        let receipt = apply(&plan, &dest, "Work", &ada).unwrap();
        assert_eq!(
            receipt.contexts.keys().collect::<Vec<_>>(),
            ["Client A", "app", "app 2"]
        );
        assert!(receipt.unresolved.is_empty(), "{:?}", receipt.unresolved);
        assert_eq!(receipt.attachment_links[0].source, "Client A/logo.png");
        // A change in any of the folders since the analysis stops the import.
        fs::write(base.join("other/app/Notes.md"), "Changed.").unwrap();
        let again = apply(&plan, &base.join("Again.knode"), "Again", &ada);
        assert!(again.unwrap_err().to_string().contains("changed"));
        // A folder inside another would bring its notes twice.
        let nested = [base.join("dev"), base.join("dev/app")];
        let error = analyze_folders(&nested, Mode::Vault).unwrap_err();
        assert!(error.to_string().contains("is inside"));
    }

    #[test]
    fn a_plan_of_one_folder_stays_version_1_and_old_plans_are_read() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("notes");
        fs::create_dir_all(root.join("A")).unwrap();
        fs::write(root.join("A/Plan.md"), "x").unwrap();
        let plan = analyze_folders(&[root], Mode::Vault).unwrap();
        assert_eq!(plan.version, 1);
        let json = serde_json::to_value(&plan).unwrap();
        assert!(json.get("mounts").is_none(), "as before: {json}");
        let old: Plan = serde_json::from_value(json).unwrap();
        let dest = dir.path().join("Old.knode");
        apply(&old, &dest, "Old", &Provenance::person("Ada")).unwrap();
    }

    #[test]
    fn the_guide_and_the_prompt_name_every_folder() {
        let folders = [PathBuf::from("/work/a"), PathBuf::from("/work/b c")];
        let prompt = agent_prompt(&folders);
        assert!(prompt.contains("knode onboard guide --source \"/work/a\" --source \"/work/b c\""));
        let guide = agent_guide(&folders);
        assert!(guide.contains("Source folders: /work/a, /work/b c"));
        assert!(guide.contains("--mode vault --source \"/work/a\" --source \"/work/b c\""));
        assert!(!guide.contains("{source}"));
    }

    #[test]
    fn a_folder_named_project_or_shared_is_a_project_like_the_others() {
        for odd in ["project", "shared"] {
            let dir = tempfile::tempdir().unwrap();
            let base = dir.path().canonicalize().unwrap();
            for file in [format!("a/{odd}/One.md"), "b/other/Two.md".to_string()] {
                let file = base.join(file);
                fs::create_dir_all(file.parent().unwrap()).unwrap();
                fs::write(file, "x").unwrap();
            }
            let folders = [base.join("a").join(odd), base.join("b/other")];
            let plan = analyze_folders(&folders, Mode::Vault).unwrap();
            let names: Vec<_> = plan.groups.iter().map(|g| g.name.clone()).collect();
            assert_eq!(names.len(), 2);
            assert!(names.contains(&format!("{odd} 2")), "{names:?}");
            assert!(names.contains(&"other".to_string()), "{names:?}");
            let target = base.join("W.knode");
            apply(&plan, &target, "W", &Provenance::person("Ada")).unwrap();
            let space = Space::open(&target).unwrap();
            for name in names {
                let found = space.find_by_title(&name).unwrap();
                assert!(
                    found.iter().any(|n| n.kind == "project"),
                    "{name}: {found:?}"
                );
            }
        }
    }
}
