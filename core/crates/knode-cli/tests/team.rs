//! `knode team` and `knode share` through a real `knode-cloud` server. Skipped, with a message,
//! when `KNODE_CLOUD_BIN` does not say where the server is.

#[allow(dead_code)]
#[path = "../../knode-sync/tests/common/cloud.rs"]
mod cloud;
mod common;

use std::io::Write;
use std::process::{Output, Stdio};
use std::time::{Duration, Instant};

use cloud::{Server, program};
use common::Sandbox;

fn accept(sb: &Sandbox, args: &[&str], link: &str) -> Output {
    let mut child = sb
        .cmd()
        .args(["team", "accept"])
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // It may say no before it asks.
    let _ = writeln!(child.stdin.take().unwrap(), "{link}");
    child.wait_with_output().unwrap()
}

fn until(what: &str, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        let waited = start.elapsed();
        assert!(waited < Duration::from_secs(40), "waited for {what}");
        std::thread::sleep(Duration::from_millis(200));
    }
}

#[test]
fn a_space_with_other_people_from_the_terminal() {
    let Some(program) = program() else { return };
    let (ada, grace) = (Sandbox::new(), Sandbox::new());
    let server = Server::start(&program, &ada.path("server"));
    ada.ok(&["init", "garden"]);
    let note = ada.path("Plums.md");
    std::fs::write(&note, "Ripe in July").unwrap();
    ada.ok(&["import", note.to_str().unwrap()]);
    ada.ok(&["sync", "setup", "--server", &server.url(), "--name", "Ada"]);
    ada.ok(&["sync", "add", "garden"]);
    until("the first round", || {
        ada.ok(&["sync", "status"]).contains("up to date")
    });

    let out = ada.ok(&["team", "invite", "garden", "--role", "reader"]);
    let link = out.lines().next().unwrap().to_owned();
    assert!(link.starts_with(&format!("{}/i/", server.url())), "{out}");
    assert!(ada.ok(&["team", "invites", "garden"]).contains("reader"));
    let no_name = accept(&grace, &[], &link);
    assert!(String::from_utf8_lossy(&no_name.stderr).contains("--name"));
    let out = accept(&grace, &["--name", "Grace"], &link);
    let said = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(out.status.success(), "{out:?}");
    assert!(said.contains("knode sync phrase") && said.contains("invitation of Ada as reader"));
    until("being let in", || {
        grace.ok(&["sync", "spaces"]).contains("not on this device")
    });
    let got = grace.ok(&["sync", "get", "garden"]);
    // What comes from elsewhere is never the default space until the person says so.
    assert!(got.contains("knode spaces default"), "{got}");
    assert!(grace.fails(&["search", "july"]).contains("no space to use"));
    grace.ok(&["spaces", "default", "garden"]);
    until("the note", || {
        grace.ok(&["search", "july"]).contains("Plums")
    });
    until("the role", || {
        grace.ok(&["sync", "status"]).contains("not change it")
    });
    let people = ada.ok(&["team", "people", "garden"]);
    assert!(
        people.contains("Grace  reader") && people.contains("Ada  owner  you"),
        "{people}"
    );
    // More for someone needs the code they see on their own device.
    let status = grace.ok(&["sync", "status", "--json"]);
    let status: serde_json::Value = serde_json::from_str(&status).unwrap();
    let code = status["code"].as_str().unwrap();
    assert!(
        people.contains(code) && said.contains(code),
        "{people} {said}"
    );
    let role = ["team", "role", "garden", "grace", "admin"];
    assert!(ada.fails(&role).contains("--code"));
    let other = [&role[..], &["--code", "aaaa-bbbb-cccc-dddd"]].concat();
    assert!(ada.fails(&other).contains("nothing was done"));
    assert!(
        ada.fails(&["team", "pass", "garden", "grace"])
            .contains("--code")
    );
    assert!(
        ada.fails(&["team", "let-in", "garden", "grace"])
            .contains("--role")
    );
    ada.ok(&[&role[..], &["--code", code]].concat());
    until("the role", || {
        !grace.ok(&["sync", "status"]).contains("not change it")
    });
    ada.ok(&["team", "role", "garden", "grace", "reader"]);
    ada.ok(&["team", "new-key", "garden"]);
    // She was an admin for a moment.
    until("the role back", || {
        grace.ok(&["sync", "status"]).contains("not change it")
    });
    let text = grace.path("Pears.md");
    std::fs::write(&text, "Not here").unwrap();
    let refused = grace.fails(&["import", text.to_str().unwrap()]);
    assert!(refused.contains("ask its owner"), "{refused}");

    ada.ok(&["team", "role", "garden", "grace", "editor"]);
    until("the role", || {
        !grace.ok(&["sync", "status"]).contains("not change it")
    });
    std::fs::write(&text, "Yes, here").unwrap();
    grace.ok(&["import", text.to_str().unwrap()]);
    until("her note", || ada.ok(&["search", "here"]).contains("Pears"));
    let history = ada.ok(&["history"]);
    assert!(history.contains("by Grace"), "{history}");

    let out = ada.ok(&["share", "note", "Plums", "--days", "2"]);
    assert!(out.contains("/s/"), "{out}");
    let list = ada.ok(&["share", "list"]);
    assert!(list.contains("Plums"), "{list}");
    let id_of = |list: &str, what: &str| {
        let line = list.lines().find(|line| line.contains(what)).unwrap();
        line.split_whitespace().next().unwrap().to_owned()
    };
    ada.ok(&["share", "stop", &id_of(&list, "Plums")]);
    assert!(ada.ok(&["share", "list"]).contains("No link"));

    // A whole space says what goes before it goes.
    let asks = ada.fails(&["share", "space"]);
    assert!(asks.contains("--yes"), "{asks}");
    assert!(ada.ok(&["share", "list"]).contains("No link"));
    let not = ada.fails(&["share", "space", "--project", "Plums", "--yes"]);
    assert!(not.contains("not a project"), "{not}");
    // A saved page is a document that came from elsewhere.
    let page = ada.path("page.html");
    let body = "The balance of the account is private. ".repeat(20);
    let html = format!(
        "<html><head><title>Bank statement</title></head><body><article><h1>Bank statement</h1><p>{body}</p></article></body></html>"
    );
    std::fs::write(&page, html).unwrap();
    ada.ok(&["import", page.to_str().unwrap(), "--from", "web"]);
    let out = ada.ok(&["share", "space", "--yes"]);
    assert!(
        out.contains("The link shows") && out.contains("/s/"),
        "{out}"
    );
    assert!(out.contains("1 more stay out: imported documents"), "{out}");
    assert!(!out.contains("Bank statement"), "{out}");
    assert!(out.contains("also with the role of reader"), "{out}");
    let list = ada.ok(&["--space", "garden", "share", "list"]);
    let id = id_of(&list, "all its notes");
    let all = ada.ok(&["share", "space", "--everything", "--yes"]);
    assert!(
        all.contains("1 imported document (\"Bank statement\")"),
        "{all}"
    );
    // Deleting a note says which links go on showing it.
    let deleted = ada.ok(&["delete", "Pears", "--yes"]);
    assert!(deleted.contains("2 links still show it"), "{deleted}");
    assert!(
        deleted.contains(&format!("knode share stop {id}")),
        "{deleted}"
    );
    let list = ada.ok(&["share", "list"]);
    assert!(list.contains("not here any more"), "{list}");
    ada.ok(&["share", "stop", &id]);
    let long = ada.path("Diary.md");
    std::fs::write(&long, "word ".repeat(200_001)).unwrap();
    ada.ok(&["import", long.to_str().unwrap()]);
    let refused = ada.fails(&["share", "space", "--yes"]);
    assert!(
        refused.contains("\"Diary\" is too long for a link"),
        "{refused}"
    );
    ada.ok(&["delete", "Diary", "--yes"]);
    let storage = ada.ok(&["spaces", "storage", "garden"]);
    assert!(storage.contains("sets you no limit"), "{storage}");

    let last = ada.fails(&["team", "leave", "garden"]);
    assert!(last.contains("owner"), "{last}");
    ada.fails(&["team", "remove", "garden", "Hal"]);
    let left = ada.ok(&["team", "remove", "garden", "Grace"]);
    assert!(!left.contains("Grace  editor"), "{left}");
    until("the end", || {
        grace.ok(&["sync", "status"]).contains("taken out of it")
    });
    assert!(grace.ok(&["search", "july"]).contains("Plums"));
    assert!(ada.ok(&["sync", "devices"]).contains("this one"));
}

#[test]
fn two_carriers_and_ways_out_from_the_terminal() {
    let Some(program) = program() else { return };
    let (ada, grace) = (Sandbox::new(), Sandbox::new());
    let server = Server::start(&program, &ada.path("server"));
    let url = server.url();
    let folder = ada.path("disk");
    std::fs::create_dir(&folder).unwrap();
    let folder = std::fs::canonicalize(folder).unwrap();
    let folder = folder.to_str().unwrap();
    ada.ok(&["init", "garden"]);
    ada.ok(&["init", "journal"]);
    ada.ok(&["sync", "setup", "--folder", folder]);
    ada.ok(&["sync", "setup", "--server", &url, "--name", "Ada"]);
    let which = ada.fails(&["sync", "add", "garden"]);
    assert!(which.contains("which carrier"), "{which}");
    ada.ok(&["sync", "add", "garden", "--carrier", &url]);
    ada.ok(&["sync", "add", "journal", "--carrier", folder]);
    until("both", || {
        let status = ada.ok(&["sync", "status"]);
        assert!(status.contains(&url) && status.contains(folder), "{status}");
        status.matches("up to date").count() == 2
    });
    let elsewhere = ada.fails(&["sync", "add", "garden", "--carrier", folder]);
    assert!(elsewhere.contains("one carrier"), "{elsewhere}");
    ada.fails(&["sync", "remove-carrier", "https://example.com"]);

    let invite = || {
        let out = ada.ok(&["team", "invite", "garden", "--role", "reader"]);
        out.lines().next().unwrap().to_owned()
    };
    // A link with another end proves nothing, so Ada decides.
    let link = invite();
    let (open, _) = link.rsplit_once('.').unwrap();
    let bare = format!("{open}.{}", "A".repeat(43));
    assert!(accept(&grace, &["--name", "Grace"], &bare).status.success());
    until("her to wait", || {
        ada.ok(&["team", "people", "garden"]).contains("Grace")
    });
    let left = ada.ok(&["team", "refuse", "garden", "Grace"]);
    assert!(!left.contains("  Grace"), "{left}");
    let told = grace.ok(&["sync", "spaces"]);
    assert!(told.contains("did not let you in"), "{told}");

    assert!(accept(&grace, &[], &invite()).status.success());
    until("being let in", || {
        grace.ok(&["sync", "spaces"]).contains("not on this device")
    });
    grace.ok(&["sync", "get", "garden"]);

    // What cannot be undone is for a person at a terminal, not for a script or an agent.
    for args in [&["delete-account"][..], &["delete-space", "garden"]] {
        let args = [&["sync"], args].concat();
        assert!(ada.fails(&args).contains("in a terminal"));
    }
    assert!(ada.ok(&["team", "people", "garden"]).contains("Grace"));

    ada.ok(&["sync", "remove-carrier", &url]);
    let status = ada.ok(&["sync", "status"]);
    assert!(
        status.contains(folder) && !status.contains(&url),
        "{status}"
    );
    ada.ok(&["sync", "remove-carrier", folder]);
    assert!(!ada.ok(&["sync", "status"]).contains(folder));
}

/// Links are listed with the server away, and turning sync off never hides that they go on.
#[test]
fn links_when_the_server_is_away_and_when_sync_ends() {
    let Some(program) = program() else { return };
    let ada = Sandbox::new();
    let mut server = Server::start(&program, &ada.path("server"));
    ada.ok(&["init", "garden"]);
    let note = ada.path("Plums.md");
    std::fs::write(&note, "Ripe in July").unwrap();
    ada.ok(&["import", note.to_str().unwrap()]);
    let setup = ["sync", "setup", "--server", &server.url(), "--name", "Ada"];
    ada.ok(&setup);
    ada.ok(&["share", "note", "Plums"]);
    ada.ok(&["share", "note", "Plums"]);

    server.kill();
    let list = ada.ok(&["share", "list"]);
    assert!(
        list.contains("could not be asked") && list.matches("Plums").count() == 2,
        "{list}"
    );
    let kept = ada.fails(&["sync", "stop", "--end-links"]);
    assert!(kept.contains("sync goes on as it was"), "{kept}");
    assert!(ada.ok(&["sync", "status"]).contains(&server.url()));

    server.run();
    let out = ada.ok(&["sync", "stop", "--end-links"]);
    assert!(
        out.contains("2 read-only links made on this device"),
        "{out}"
    );
    assert!(out.contains("Nobody can open them any more"), "{out}");
    assert!(
        !out.contains("cannot be ended from here any more. Joining"),
        "{out}"
    );

    let setup = [&setup[..5], &["Ada again"]].concat();
    ada.ok(&setup);
    ada.ok(&["share", "note", "Plums"]);
    let out = ada.ok(&["sync", "remove-carrier", &server.url()]);
    assert!(out.contains("--end-links ends them first"), "{out}");
    assert!(out.contains("1 read-only link goes on working"), "{out}");
}
