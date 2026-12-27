//! `knode import` of every source, told from the path or named with `--from`, from the
//! synthetic files the knode-service tests use. No network: a URL is served from this machine.

mod common;
#[path = "../../knode-service/tests/fixtures/imports.rs"]
mod imports;

use std::fs;
use std::path::Path;

use common::Sandbox;
use imports as fx;
use serde_json::Value;

fn s(path: &Path) -> &str {
    path.to_str().unwrap()
}

#[test]
fn imports_every_source_told_from_its_path() {
    let sb = Sandbox::new();
    sb.ok(&["init", "work"]);
    let files = sb.path("files");
    fs::create_dir_all(&files).unwrap();

    let cases = [
        (fx::ingest("exports/claude"), "Claude export"),
        (fx::pdf(&files), "PDF"),
        (fx::saved_page(&files), "saved web page"),
        (fx::clippings(&files), "Kindle clippings"),
        (fx::notebook(&files), "Kindle notebook"),
        (fx::readwise_csv(&files), "Readwise CSV export"),
        (fx::readwise_markdown(&files), "Readwise Markdown export"),
        (fx::apple_notes(&files), "Apple Notes"),
        (fx::bear_backup(&files), "Bear"),
        (fx::notion_zip(&files), "Notion export"),
        (fx::enex(&files), "Evernote export"),
        (
            fx::ingest("chats/whatsapp-ios/WhatsApp Chat - Book Club"),
            "WhatsApp export",
        ),
        (fx::ingest("chats/telegram-chat"), "Telegram Desktop export"),
        (fx::ingest("chats/slack"), "Slack export"),
    ];
    for (path, format) in &cases {
        let out = sb.ok(&["import", s(path)]);
        assert!(
            out.starts_with(&format!("Imported {} ({format}): ", path.display())),
            "{out}"
        );
    }

    let out = sb.ok(&["import", s(&fx::pdf(&files))]);
    assert!(out.contains(": 0 new, 0 updated, 1 unchanged."), "{out}");
    assert!(out.contains("\n  unchanged: On Rivers"), "{out}");
    let out = sb.ok(&["import", s(&fx::clippings(&files))]);
    assert!(out.contains("0 new"), "{out}");
    let out = sb.ok(&["import", s(&fx::enex(&files))]);
    assert!(out.contains(": 0 new, 0 updated, 2 unchanged."), "{out}");
    let chat = fx::ingest("chats/whatsapp-ios/WhatsApp Chat - Book Club");
    let out = sb.ok(&["import", "--from", "whatsapp", s(&chat)]);
    assert!(out.contains(": 0 new, 0 updated, 1 unchanged."), "{out}");

    // Each kind of node, by the person.
    let space = knode_format::Space::open(sb.space("work")).unwrap();
    let walden = space.find_by_title("Walden").unwrap();
    assert_eq!(walden.len(), 1, "one Walden from Kindle and Readwise");
    let node = space.get_node(&walden[0].id).unwrap().unwrap();
    assert_eq!(node.kind, "source");
    assert_eq!(node.created_by.actor, "tester");
    assert_eq!(space.find_by_title("Garden plan").unwrap().len(), 2);
}

#[test]
fn reading_lists_each_document() {
    let sb = Sandbox::new();
    sb.ok(&["init", "work"]);
    let files = sb.path("files");
    let out = sb.ok(&["import", s(&fx::clippings(&files))]);
    assert!(
        out.contains(": 2 new, 0 updated, 0 unchanged, 2 highlights added."),
        "{out}"
    );
    assert!(out.contains("\n  new: Walden (1 highlight added)"), "{out}");
    assert!(
        out.contains("\n  new: On Liberty (1 highlight added)"),
        "{out}"
    );
    let out = sb.ok(&["import", s(&fx::notebook(&files))]);
    assert!(
        out.contains("\n  updated: Walden (1 highlight added)"),
        "{out}"
    );
}

#[test]
fn from_names_the_source() {
    let sb = Sandbox::new();
    sb.ok(&["init", "work"]);
    let export = sb.path("Notes export");
    fs::create_dir_all(export.join("Work")).unwrap();
    fs::write(export.join("Work/Plan.md"), "# Plan\n\nWater the beds.\n").unwrap();

    // A folder of Markdown is Markdown, unless it is named Apple Notes' export.
    let out = sb.ok(&["import", s(&export), "--from", "apple-notes", "--json"]);
    let report: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(report["source"], "apple-notes");
    assert_eq!(report["created"], 1);
    assert_eq!(report["nodes"][0]["title"], "Plan");
    assert_eq!(report["nodes"][0]["outcome"], "created");
    assert!(report["nodes"][0]["id"].is_string());

    let clippings = sb.path("kindle.txt");
    fs::write(
        &clippings,
        "Walden (Henry David Thoreau)\n- Your Highlight on page 3 | Location 40 | Added on Monday, January 5, 2026 9:15:02 PM\n\nSimplify.\n",
    )
    .unwrap();
    let out = sb.ok(&["import", s(&clippings), "--from", "kindle"]);
    assert!(out.contains("(Kindle clippings): 1 new"), "{out}");

    // A kind that does not fit, or does not exist.
    let err = sb.fails(&["import", s(&export), "--from", "pdf"]);
    assert!(err.contains("is not a PDF file"), "{err}");
    let err = sb.fails(&["import", s(&export), "--from", "onenote"]);
    assert!(err.contains("invalid value 'onenote'"), "{err}");
    assert!(err.contains("apple-notes"), "{err}");

    // Nothing to read.
    let err = sb.fails(&["import"]);
    assert!(err.contains("required"), "{err}");
}

#[test]
fn apple_notes_and_bear_are_read_from_this_mac() {
    let sb = Sandbox::new();
    sb.ok(&["init", "work"]);
    let containers = sb.home().join("Library/Group Containers");
    if cfg!(target_os = "macos") {
        // No Bear here: what is missing is named.
        let err = sb.fails(&["import", "--from", "bear"]);
        assert!(err.contains("does not exist"), "{err}");

        fx::apple_notes(&containers);
        let out = sb.ok(&["import", "--from", "apple-notes"]);
        assert!(out.contains("(Apple Notes): 1 new"), "{out}");
    } else {
        let err = sb.fails(&["import", "--from", "apple-notes"]);
        assert!(err.contains("on a Mac only"), "{err}");
    }
    let err = sb.fails(&["import", "--from", "notion"]);
    assert!(err.contains("name what to import"), "{err}");
}

#[cfg(unix)]
#[test]
fn apple_notes_without_access_says_how_to_give_it() {
    use std::os::unix::fs::PermissionsExt;
    let sb = Sandbox::new();
    sb.ok(&["init", "work"]);
    let container = fx::apple_notes(&sb.path("files"));
    fs::set_permissions(&container, fs::Permissions::from_mode(0o000)).unwrap();
    let out = sb.run(&["import", s(&container), "--from", "apple-notes"]);
    fs::set_permissions(&container, fs::Permissions::from_mode(0o755)).unwrap();
    if out.status.success() {
        // Running as root: permissions do not apply.
        return;
    }
    let err = String::from_utf8(out.stderr).unwrap();
    assert!(err.contains("Full Disk Access"), "{err}");
    assert!(!err.contains("(code "), "{err}");
}

#[test]
fn a_url_given_is_fetched() {
    let sb = Sandbox::new();
    sb.ok(&["init", "work"]);
    let (url, server) = fx::serve_once(fx::ARTICLE);
    let out = sb.ok(&["import", &url, "--json"]);
    assert_eq!(server.join().unwrap(), "GET /essays/on-rivers HTTP/1.1");
    let report: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(report["source"], "web");
    assert_eq!(report["format"], "web page");
    assert_eq!(report["from"], url.as_str());
    assert_eq!(report["created"], 1);

    let err = sb.fails(&["import", "ftp://example.com/page"]);
    assert!(err.contains("does not exist"), "{err}");
    let err = sb.fails(&["import", "https://example.com/", "--from", "pdf"]);
    assert!(err.contains("a URL is a web page"), "{err}");
}

#[cfg(unix)]
#[test]
fn imports_directly_when_the_service_cannot_run() {
    use std::os::unix::fs::PermissionsExt;
    let sb = Sandbox::new();
    sb.ok(&["init", "work"]);
    sb.ok(&["service", "stop"]);
    let enex = fx::enex(&sb.path("files"));
    let home = sb.knode_home();
    fs::set_permissions(&home, fs::Permissions::from_mode(0o500)).unwrap();
    let out = sb.run(&["import", s(&enex)]);
    fs::set_permissions(&home, fs::Permissions::from_mode(0o700)).unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{stderr}");
    assert!(
        stderr.contains("warning: Knode Service cannot run"),
        "{stderr}"
    );
    assert!(stdout.contains("(Evernote export): 2 new"), "{stdout}");
}

#[test]
fn readwise_api_reads_the_token_from_the_credential_store() {
    use std::io::Write;
    use std::process::Stdio;

    let sb = Sandbox::new();
    sb.ok(&["init", "work"]);
    let err = sb.fails(&["import", "--from", "readwise-api"]);
    assert!(err.contains("no Readwise token"), "{err}");

    let mut child = sb
        .cmd()
        .args(["readwise", "token", "set"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"rw-test-token\n")
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    let kept = sb.knode_home().join("agent-keys/_readwise.key");
    assert_eq!(fs::read_to_string(&kept).unwrap().trim(), "rw-test-token");

    let out = sb.ok(&["readwise", "token", "delete"]);
    assert!(out.contains("Forgot"), "{out}");
    assert!(!kept.exists());
}

#[test]
fn preview_needs_no_destination_and_keeps_an_existing_space_unchanged() {
    let sb = Sandbox::new();
    let folder = sb.path("pilot-vault");
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("Plan.md"), "Review [[Missing]].").unwrap();
    let out = sb.ok(&["import", s(&folder), "--preview", "--json"]);
    let report: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(report["simulation_only"], true);
    assert_eq!(report["notes"][0]["unresolved"][0], "Missing");
    sb.ok(&["init", "work"]);
    let before = knode_format::Space::open(sb.space("work"))
        .unwrap()
        .node_count()
        .unwrap();
    let out = sb.ok(&["import", s(&folder), "--preview"]);
    assert!(out.contains("source and destination unchanged"), "{out}");
    assert_eq!(
        knode_format::Space::open(sb.space("work"))
            .unwrap()
            .node_count()
            .unwrap(),
        before
    );
    assert_eq!(
        fs::read_to_string(folder.join("Plan.md")).unwrap(),
        "Review [[Missing]]."
    );
}

#[test]
fn imports_a_chat_and_only_its_new_messages_again() {
    let sb = Sandbox::new();
    sb.ok(&["init", "work"]);
    let chat = fx::ingest("chats/whatsapp-ios/WhatsApp Chat - Book Club");
    let out = sb.ok(&["import", "--from", "whatsapp", s(&chat)]);
    assert!(
        out.contains("(WhatsApp export): 1 new, 0 updated, 0 unchanged, 1 file attached."),
        "{out}"
    );
    assert!(out.contains("\n  new: WhatsApp - Book Club"), "{out}");
    assert!(out.contains("\n8 messages added."), "{out}");
    assert!(
        out.contains("\n2 files named in the chats are not in the export, marked as missing."),
        "{out}"
    );
    let out = sb.ok(&["import", s(&chat), "--json"]);
    let report: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(report["source"], "whatsapp");
    assert_eq!(report["unchanged"], 1);
    assert_eq!(report["created"], 0);

    let space = knode_format::Space::open(sb.space("work")).unwrap();
    let nodes = space.find_by_title("WhatsApp - Book Club").unwrap();
    assert_eq!(nodes.len(), 1);
    let node = space.get_node(&nodes[0].id).unwrap().unwrap();
    assert_eq!(node.kind, "chat");
    assert_eq!(node.created_by.actor, "tester");
    assert!(
        node.body.contains("**Grace** (09:16): Yes!"),
        "{}",
        node.body
    );
}

#[test]
fn a_vault_import_writes_a_report_and_an_export_compares_with_the_vault() {
    let sb = Sandbox::new();
    sb.ok(&["init", "work"]);
    let vault = sb.path("Vault");
    let put = |rel: &str, bytes: &[u8]| {
        let path = vault.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    };
    put(
        "Welcome.md",
        b"See [[Plan]], [[Missing]] and ![[shared.png]] and ![[gone.png]].\n",
    );
    put("Projects/Plan.md", b"---\ntags: [project]\n---\nShip.\n");
    put("assets/shared.png", &[1, 2, 3]);
    put(".obsidian/app.json", b"{}");

    // Not for anything but a folder.
    let file = vault.join("Welcome.md");
    let err = sb.fails(&["import", s(&file), "--report", "r.json"]);
    assert!(err.contains("--report is for a folder"), "{err}");

    let report_file = sb.path("report.json");
    let out = sb.ok(&["import", "--vault", s(&vault), "--report", s(&report_file)]);
    assert!(out.contains("Report: 2 new, 0 updated"), "{out}");
    assert!(
        out.contains("unresolved link in Welcome.md: [[Missing]]"),
        "{out}"
    );
    assert!(
        out.contains("missing attachment in Welcome.md: gone.png"),
        "{out}"
    );
    let report: Value = serde_json::from_str(&fs::read_to_string(&report_file).unwrap()).unwrap();
    assert_eq!(report["version"], 1);
    assert_eq!(report["counts"]["created"], 2);
    let files = report["files"].as_array().unwrap();
    let welcome = files.iter().find(|f| f["path"] == "Welcome.md").unwrap();
    assert_eq!(welcome["status"], "created");
    assert_eq!(welcome["node"].as_str().unwrap().len(), 26);
    let obsidian = files.iter().find(|f| f["path"] == ".obsidian").unwrap();
    assert_eq!(obsidian["status"], "skipped");

    // The report is in --json too.
    let json: Value = serde_json::from_str(&sb.ok(&["import", s(&vault), "--json"])).unwrap();
    assert_eq!(json["report"]["counts"]["unchanged"], 2);

    // Export and compare: the notes keep their text, with an id added.
    let out_dir = sb.path("Export");
    let out = sb.ok(&["export", s(&out_dir), "--compare", s(&vault)]);
    assert!(
        out.contains("0 identical, 2 with only frontmatter changes, 0 changed, 1 moved, 0 missing"),
        "{out}"
    );
    assert!(
        out.contains("Frontmatter keys that differ: id (2)."),
        "{out}"
    );
    assert!(out.contains("assets/shared.png"), "{out}");
    assert!(out.contains("not imported: .obsidian"), "{out}");
    let json: Value =
        serde_json::from_str(&sb.ok(&["export", s(&out_dir), "--compare", s(&vault), "--json"]))
            .unwrap();
    assert_eq!(json["counts"]["metadata"], 2);

    // Never into the vault, inside it or around it: the vault is left as it was.
    let before = fs::read_to_string(vault.join("Welcome.md")).unwrap();
    for (out_dir, says) in [
        (vault.clone(), "the same folder as"),
        (vault.join("Export"), "inside"),
        (sb.path(""), "a folder that contains"),
    ] {
        let err = sb.fails(&["export", s(&out_dir), "--compare", s(&vault)]);
        assert!(err.contains(says), "{err}");
        assert!(err.contains("export to a folder apart from it"), "{err}");
    }
    assert!(!vault.join("Export").exists());
    assert_eq!(
        fs::read_to_string(vault.join("Welcome.md")).unwrap(),
        before
    );
}

#[test]
fn a_note_deleted_in_knode_stays_deleted_unless_asked_for() {
    let sb = Sandbox::new();
    sb.ok(&["init", "work"]);
    let vault = sb.path("Vault");
    fs::create_dir_all(&vault).unwrap();
    fs::write(vault.join("Keep.md"), "Kept.\n").unwrap();
    fs::write(vault.join("Gone.md"), "Deleted in Knode.\n").unwrap();
    sb.ok(&["import", s(&vault)]);
    {
        let mut space = knode_format::Space::open(sb.space("work")).unwrap();
        let gone = space.find_by_title("Gone").unwrap()[0].id;
        space
            .delete_node(&gone, &knode_format::Provenance::person("Ada"))
            .unwrap();
    }

    let out = sb.ok(&["import", s(&vault)]);
    assert!(out.contains("0 new"), "{out}");
    assert!(
        out.contains("deleted in Knode, not imported again: Gone.md"),
        "{out}"
    );
    assert!(out.contains("--include-deleted"), "{out}");
    let json: Value = serde_json::from_str(&sb.ok(&["import", s(&vault), "--json"])).unwrap();
    assert_eq!(json["report"]["counts"]["deleted"], 1);
    let space = knode_format::Space::open(sb.space("work")).unwrap();
    assert!(space.find_by_title("Gone").unwrap().is_empty());
    drop(space);

    let err = sb.fails(&["import", s(&vault.join("Keep.md")), "--include-deleted"]);
    assert!(err.contains("--include-deleted is for a folder"), "{err}");
    let out = sb.ok(&["import", s(&vault), "--include-deleted"]);
    assert!(out.contains("1 new"), "{out}");
    let space = knode_format::Space::open(sb.space("work")).unwrap();
    assert_eq!(space.find_by_title("Gone").unwrap().len(), 1);
}

#[test]
fn claude_code_memory_comes_from_claude_config_dir_into_its_projects() {
    let sb = Sandbox::new();
    sb.ok(&["init", "work"]);
    // The sandbox points CLAUDE_CONFIG_DIR at `claude`.
    let projects = sb.path("claude/projects");
    for (folder, file, text) in [
        (
            "-Users-ada-Work-web-app",
            "build.md",
            "---\nname: Build steps\ndescription: How to build\nmetadata:\n  type: project\n---\n\nRun make.\n",
        ),
        (
            "-Users-ada-Work-web-app",
            "MEMORY.md",
            "- [Build steps](build.md)\n",
        ),
        ("-Users-ada-Elsewhere", "loose.md", "Loose.\n"),
    ] {
        let dir = projects.join(folder).join("memory");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(file), text).unwrap();
    }
    {
        let mut space = knode_format::Space::open(sb.space("work")).unwrap();
        space
            .create_node(
                knode_format::NewNode {
                    kind: "project".into(),
                    title: "web.app".into(),
                    ..Default::default()
                },
                &knode_format::Provenance::person("tester"),
            )
            .unwrap();
    }

    let out = sb.ok(&["import", "--from", "claude-code-memory", "--json"]);
    let report: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(report["source"], "claude-code-memory");
    assert_eq!(report["format"], "Claude Code memory");
    assert_eq!(report["created"], 2, "{out}");
    assert_eq!(report["linked"]["web.app"], 1, "{out}");
    assert_eq!(report["unmatched"][0], "-Users-ada-Elsewhere", "{out}");

    let out = sb.ok(&[
        "import",
        "--from",
        "claude-code-memory",
        s(&sb.path("claude")),
    ]);
    assert!(
        out.contains("(Claude Code memory): 0 new, 0 updated, 2 unchanged."),
        "{out}"
    );
    assert!(out.contains("1 note part of web.app"), "{out}");
    let out = sb.fails(&[
        "import",
        "--from",
        "claude-code-memory",
        s(&sb.path("nowhere")),
    ]);
    assert!(out.contains("does not exist"), "{out}");
}

#[test]
fn a_folder_of_notes_holding_a_chat_export_imports_the_notes() {
    let sb = Sandbox::new();
    sb.ok(&["init", "work"]);
    let vault = sb.path("Vault");
    fs::create_dir_all(vault.join("Notes/Archive")).unwrap();
    for i in 1..=5 {
        fs::write(
            vault.join(format!("Note {i}.md")),
            format!("# Note {i}\n\nBody {i}\n"),
        )
        .unwrap();
    }
    fs::write(
        vault.join("Notes/Archive/WhatsApp Chat with Ada.txt"),
        "3/4/26, 9:15 AM - Ada: Morning!\n3/4/26, 9:16 AM - Mira: Hi\n",
    )
    .unwrap();
    let out = sb.ok(&["import", s(&vault)]);
    assert!(
        out.starts_with(&format!(
            "Imported {} (folder of Markdown files): ",
            vault.display()
        )),
        "{out}"
    );
    assert!(out.contains(": 5 new"), "{out}");
    let inner = vault.join("Notes/Archive/WhatsApp Chat with Ada.txt");
    assert!(
        out.contains(&format!(
            "A WhatsApp export is in this folder and was not imported with the notes: import it \
             with knode import --from whatsapp \"{}\".",
            inner.display()
        )),
        "{out}"
    );
    let space = knode_format::Space::open(sb.space("work")).unwrap();
    assert!(space.find_by_title("WhatsApp - Ada").unwrap().is_empty());
    assert_eq!(space.find_by_title("Note 3").unwrap().len(), 1);
}

#[test]
fn a_folder_of_chat_exports_without_notes_says_to_import_them() {
    let sb = Sandbox::new();
    sb.ok(&["init", "work"]);
    let downloads = sb.path("Telegram Desktop");
    for (folder, id) in [("ChatExport_2026-03-04", 1), ("ChatExport_2026-03-05", 2)] {
        fs::create_dir_all(downloads.join(folder)).unwrap();
        fs::write(
            downloads.join(folder).join("result.json"),
            format!(
                r#"{{"name":"Ada","type":"personal_chat","id":{id},"messages":[{{"id":1,"type":"message","date":"2026-03-04T09:00:00","from":"Ada","text":"hi"}}]}}"#
            ),
        )
        .unwrap();
    }
    let out = sb.fails(&["import", s(&downloads)]);
    assert!(out.contains("has no Markdown (.md) files"), "{out}");
    for folder in ["ChatExport_2026-03-04", "ChatExport_2026-03-05"] {
        assert!(
            out.contains(&format!(
                "knode import --from telegram \"{}\"",
                downloads.join(folder).display()
            )),
            "{out}"
        );
    }
}
