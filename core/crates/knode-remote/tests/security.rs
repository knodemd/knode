//! Attacks on remote access, each from what a stranger, another program of this computer or an
//! approved agent could try. They come from an independent review.
#![cfg(unix)]

mod common;

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::time::{Duration, Instant};

use common::*;
use knode_service::keys::{FileKeyStore, KeyStore, fingerprint, generate_key};
use serde_json::json;

fn funnel_on(f: &Fixture) {
    f.call(
        "remote.turn_on",
        json!({ "port": f.port, "tailscale": ISSUER }),
    )
    .unwrap();
}

fn published(f: &Fixture) -> bool {
    f.dir.path().join("serve.json").exists()
}

/// The person revokes the remote agent in Agents and access, then connects a local agent of
/// that name (`knode connect` makes a new key, as the old one is revoked). What is left of the
/// remote connection must not delete the new key.
#[test]
fn a_dead_connection_deletes_no_key_but_its_own() {
    let f = Fixture::on();
    f.sign_in(&[("Work", "read")]);
    f.sign_in(&[("Work", "read")]);
    let store = FileKeyStore::new(f.dir.path().join("home/agent-keys"));
    let key = generate_key().unwrap();
    store.set("claude", &key).unwrap();
    let add = |name: &str, kind: &str| {
        let print = fingerprint(&key);
        f.call(
            "agents.add",
            json!({ "name": name, "kind": kind, "fingerprint": print, "by": me() }),
        )
    };
    add("claude", "claude").unwrap();
    for agent in ["remote-claude", "remote-claude-2"] {
        f.call("agents.revoke", json!({ "agent": agent, "by": me() }))
            .unwrap();
    }
    // Not even a key filed under the name of the dead one, if it is another key.
    store.set("remote-claude", &key).unwrap();
    // The app lists the connections every 3 seconds; the server sweeps every 60.
    let left = f.call("remote.connections", json!({})).unwrap();
    assert_eq!(left, json!([]));
    assert_eq!(store.get("claude").unwrap(), Some(key.clone()));
    assert_eq!(store.get("remote-claude").unwrap(), Some(key.clone()));
    assert_eq!(store.get("remote-claude-2").unwrap(), None);
    // And nobody here can take a name of theirs, or their kind.
    for (name, kind) in [
        ("remote-claude", "claude"),
        ("remote-new", "claude"),
        ("new", "remote"),
    ] {
        let error = add(name, kind).unwrap_err();
        assert!(error.contains("from elsewhere"), "{error}");
    }
}

/// A remote program calls itself "Cursor". What the person gives to the Cursor on this computer
/// must not be for it.
#[test]
fn a_remote_program_is_never_the_local_agent_of_that_name() {
    let f = Fixture::on();
    let doc = json!({ "client_name": "Cursor", "redirect_uris": [BACK] }).to_string();
    let headers = [("Host", HOST), ("Content-Type", "application/json")];
    let made = f.send("POST", "/register", &headers, &doc).json();
    let id = made["client_id"].as_str().unwrap();
    let browser = f.ask(&[("client_id", id)]);
    let made = f.approve(&browser.code, &[("Work", "read")]).unwrap();
    let code = f.come_back(&browser)["code"].clone();
    let (access, _) = tokens(&f.exchange(&code, &[("client_id", id)]));
    let see = || {
        f.tool(&access, "read_node", json!({ "title": "Personal plan" }))
            .to_string()
            .contains("The Personal secret")
    };
    assert!(!see());
    // `knode connect cursor` uses the key that is there when it is valid (its test is in
    // knode-cli). There is none.
    let store = FileKeyStore::new(f.dir.path().join("home/agent-keys"));
    let agents = f.person.agents().unwrap();
    assert_eq!(made["agent"], "remote-cursor");
    assert_eq!(store.get("cursor").unwrap(), None);
    assert!(agents.iter().all(|a| a.name != "cursor"));
    // So it makes a new one, and what the person gives to it is for the one on this computer.
    let key = generate_key().unwrap();
    f.person
        .add_agent("cursor", "cursor", &fingerprint(&key), &me())
        .unwrap();
    f.person
        .set_grant(
            "cursor",
            f.space("Personal"),
            knode_format::GrantLevel::Read,
            &me(),
        )
        .unwrap();
    assert!(!see(), "the remote program reads Personal");
    // The other way round: the local one is there first, and changes nothing.
    let again = f.ask(&[("client_id", id)]);
    let second = f.approve(&again.code, &[("Work", "read")]).unwrap();
    assert_eq!(second["agent"], "remote-cursor-2");
}

/// Eight addresses fill the 40 places: refusing the requests frees them, and so does time.
#[test]
fn denied_requests_free_their_places() {
    let f = Fixture::on();
    for i in 0..40 {
        let ip = format!("198.51.100.{}", i / 5);
        let a = f.get(&f.authorize_path(&[]), &[("X-Forwarded-For", &ip)]);
        assert_eq!(a.status, 302, "{i}");
    }
    let me = [("X-Forwarded-For", "203.0.113.9")];
    assert_eq!(f.get(&f.authorize_path(&[]), &me).status, 429);
    let waiting = f.call("remote.requests", json!({})).unwrap();
    for request in waiting.as_array().unwrap() {
        f.call("remote.deny", json!({ "request": request["id"] }))
            .unwrap();
    }
    assert_eq!(f.call("remote.requests", json!({})).unwrap(), json!([]));
    assert_eq!(f.get(&f.authorize_path(&[]), &me).status, 302);
    let denied = f.call("remote.deny_all", json!({})).unwrap();
    assert_eq!(denied["denied"], 1);
    for i in 0..40 {
        let ip = format!("192.0.2.{}", i / 5);
        let a = f.get(&f.authorize_path(&[]), &[("X-Forwarded-For", &ip)]);
        assert_eq!(a.status, 302, "{i}");
    }
    assert_eq!(f.get(&f.authorize_path(&[]), &me).status, 429);
    f.pass(10 * 60 * 1000);
    assert_eq!(f.get(&f.authorize_path(&[]), &me).status, 302);
}

/// Slow bodies from a few addresses, more than there are places for: an approved agent is
/// answered, and so is one that renews its tokens.
#[test]
fn strangers_with_slow_forms_do_not_shut_approved_agents_out() {
    let f = Fixture::on();
    let (access, refresh) = f.sign_in(&[("Work", "read")]);
    let mut held = Vec::new();
    for i in 0..128 {
        let mut s = TcpStream::connect(("127.0.0.1", f.port)).unwrap();
        write!(
            s,
            "POST /token HTTP/1.1\r\nHost: {HOST}\r\nX-Forwarded-For: 198.51.100.{}\r\n\
             Content-Type: application/x-www-form-urlencoded\r\nContent-Length: 100\r\n\r\na",
            i / 26
        )
        .unwrap();
        held.push(s);
    }
    std::thread::sleep(Duration::from_millis(500));
    let mut s = TcpStream::connect(("127.0.0.1", f.port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    let _ = write!(
        s,
        "GET /mcp HTTP/1.1\r\nHost: {HOST}\r\nConnection: close\r\nAuthorization: Bearer {access}\r\n\r\n"
    );
    let mut answer = String::new();
    let _ = s.read_to_string(&mut answer);
    assert!(answer.starts_with("HTTP/1.1 405"), "no answer: {answer:?}");
    assert_eq!(f.refresh(&refresh).status, 200);
    // They are not heard for long either.
    let mut last = held.pop().unwrap();
    last.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let mut answer = String::new();
    let _ = last.read_to_string(&mut answer);
    assert!(answer.is_empty() || answer.contains(" 408 "), "{answer}");
}

/// An approved agent that sends a long request slowly keeps its connection, whoever comes.
#[test]
fn strangers_do_not_push_out_a_request_of_an_approved_agent() {
    let f = Fixture::on();
    let (access, _) = f.sign_in(&[("Work", "read")]);
    let body = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {} });
    let body = body.to_string();
    let mut slow = TcpStream::connect(("127.0.0.1", f.port)).unwrap();
    write!(
        slow,
        "POST /mcp HTTP/1.1\r\nHost: {HOST}\r\nConnection: close\r\nAuthorization: Bearer \
         {access}\r\nAccept: application/json, text/event-stream\r\nContent-Type: \
         application/json\r\nMCP-Protocol-Version: 2025-06-18\r\nContent-Length: {}\r\n\r\n",
        body.len()
    )
    .unwrap();
    std::thread::sleep(Duration::from_millis(300));
    let _strangers: Vec<TcpStream> = (0..200)
        .map(|_| TcpStream::connect(("127.0.0.1", f.port)).unwrap())
        .collect();
    std::thread::sleep(Duration::from_millis(500));
    slow.write_all(body.as_bytes()).unwrap();
    slow.set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let mut answer = String::new();
    slow.read_to_string(&mut answer).unwrap();
    assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
}

/// The servers of a provider sign in strangers from the addresses approved agents use.
#[test]
fn an_approved_agent_renews_from_an_address_strangers_used_up() {
    let f = Fixture::on();
    let (_, refresh) = f.sign_in(&[("Work", "read")]);
    let codes: Vec<u16> = (0..60)
        .map(|_| f.refresh(&invented("knr_")).status)
        .collect();
    assert!(codes.contains(&429), "{codes:?}");
    assert_eq!(f.refresh(&refresh).status, 200);
}

/// Another program holds the port when the service starts: nothing public leads to it.
#[test]
fn the_public_address_never_leads_to_another_program_after_a_restart() {
    let mut f = Fixture::off();
    funnel_on(&f);
    // Any local user can do this while the service is stopped, updated or crashed.
    let port = f.port;
    let squatter = std::thread::spawn(move || {
        let until = Instant::now() + Duration::from_secs(10);
        while Instant::now() < until {
            if let Ok(l) = TcpListener::bind(("127.0.0.1", port)) {
                return Some(l);
            }
        }
        None
    });
    // Stops, then starts. The squatter wins or loses the race; when it loses, try again.
    f.restart();
    for _ in 0..20 {
        if squatter.is_finished() {
            break;
        }
        f.restart();
    }
    let status = f.call("remote.status", json!({})).unwrap();
    assert_eq!(
        status["listening"], false,
        "the squatter did not get the port; run again"
    );
    assert!(
        !published(&f),
        "Funnel still leads to the port of another program"
    );
}

#[test]
fn stopping_takes_the_public_port_away() {
    let mut f = Fixture::off();
    funnel_on(&f);
    f.stop();
    assert!(!published(&f));
}

/// Tailscale publishes, and the check after it fails.
#[test]
fn a_failed_check_after_publishing_does_not_leave_it_public() {
    let f = Fixture::off();
    let program = f.dir.path().join("tailscale");
    let real = std::fs::read_to_string(&program).unwrap();
    // The first status after publishing fails once, as when tailscaled is busy.
    let flaky = real.replace(
        "\"funnel status --json\")",
        "\"funnel status --json\")\n    if [ -f \"$here/serve.json\" ] && [ ! -f \"$here/failed\" ]; \
         then touch \"$here/failed\"; exit 1; fi",
    );
    assert_ne!(real, flaky);
    std::fs::write(&program, flaky).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    let on = json!({ "port": f.port, "tailscale": ISSUER });
    f.call("remote.turn_on", on.clone()).unwrap_err();
    assert!(!published(&f));
    // Trying again and turning it off is what a person does; it says off.
    f.call("remote.turn_on", on).unwrap();
    f.call("remote.turn_off", json!({})).unwrap();
    assert!(!published(&f), "off, and still public");
}

/// A damaged file of connections: nothing listens, and `off` works.
#[test]
fn off_works_when_remote_access_could_not_start() {
    let mut f = Fixture::off();
    funnel_on(&f);
    std::fs::write(f.dir.path().join("home/remote-connections.json"), "{").unwrap();
    f.restart();
    let off = f.call("remote.turn_off", json!({}));
    assert!(off.is_ok() && !published(&f), "{off:?}");
    // The file is left as it was, and everything else says what is wrong.
    for method in ["remote.connections", "remote.turn_on"] {
        let error = f.call(method, json!({})).unwrap_err();
        assert!(error.contains("remote-connections.json"), "{error}");
    }
    f.stop();
    let file = f.dir.path().join("home/remote-connections.json");
    assert_eq!(std::fs::read_to_string(file).unwrap(), "{");
}

/// A document that says its program proves itself with a key is not taken as a public one,
/// unless it says that it is that too, as the one of ChatGPT does.
#[test]
fn a_program_that_only_signs_in_with_a_key_is_refused() {
    let f = Fixture::on();
    f.documents.list.lock().unwrap().insert(
        APP.into(),
        json!({ "client_id": APP, "client_name": "Claude", "redirect_uris": [BACK],
            "token_endpoint_auth_method": "private_key_jwt",
            "jwks_uri": "https://claude.example/jwks" })
        .to_string(),
    );
    let started = f.get(&f.authorize_path(&[]), &[]);
    assert_eq!(started.status, 400, "accepted without its key");
    assert!(started.body.contains("private_key_jwt"), "{}", started.body);
    let doc = |more: serde_json::Value| {
        let mut doc = json!({ "client_id": APP, "client_name": "X", "redirect_uris": [BACK],
            "token_endpoint_auth_method": "private_key_jwt" });
        doc.as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        knode_remote::clients::from_document(APP, doc.to_string().as_bytes())
    };
    let methods =
        |list: serde_json::Value| doc(json!({ "token_endpoint_auth_methods_supported": list }));
    assert!(methods(json!(["none", "private_key_jwt"])).is_ok());
    assert!(methods(json!(["private_key_jwt"])).is_err());
    assert!(methods(json!([])).is_err());
    assert!(methods(json!("none")).is_err());
    assert!(methods(json!(["none", "client_secret_basic"])).is_err());
}

/// The spec: a document must not hold a shared secret.
#[test]
fn a_document_with_a_shared_secret_is_refused() {
    let doc = json!({ "client_id": APP, "client_name": "X", "redirect_uris": [BACK],
        "token_endpoint_auth_method": "client_secret_post", "client_secret": "s" });
    assert!(knode_remote::clients::from_document(APP, doc.to_string().as_bytes()).is_err());
    let doc = json!({ "client_id": APP, "client_name": "X", "redirect_uris": [BACK],
        "client_secret": "s" });
    assert!(knode_remote::clients::from_document(APP, doc.to_string().as_bytes()).is_err());
}

/// One code, many exchanges at once: one answer at most, and then nothing works.
#[test]
fn a_code_is_used_once_under_a_race() {
    let f = Fixture::on();
    let code = f.code(&[("Work", "read")]);
    let good: Vec<Answer> = std::thread::scope(|s| {
        let all: Vec<_> = (0..12)
            .map(|_| s.spawn(|| f.exchange(&code, &[])))
            .collect();
        all.into_iter()
            .map(|h| h.join().unwrap())
            .filter(|a| a.status == 200)
            .collect()
    });
    assert_eq!(good.len(), 1);
    let (access, _) = tokens(&good[0]);
    assert_eq!(f.mcp(&access, "tools/list", json!({})).status, 401);
}

/// No stream stays open, so none outlives a revocation; and no resource or prompt exists.
#[test]
fn no_streams_resources_or_prompts() {
    let f = Fixture::on();
    let (access, _) = f.sign_in(&[("Work", "read")]);
    for (method, params) in [
        (
            "subscriptions/listen",
            json!({ "notifications": { "toolsListChanged": true } }),
        ),
        ("resources/list", json!({})),
        ("resources/read", json!({ "uri": "file:///etc/hosts" })),
        ("prompts/list", json!({})),
        ("agents.list", json!({})),
        ("remote.approve", json!({})),
    ] {
        let a = f.mcp(&access, method, params);
        assert!(
            a.header("content-type")
                .is_none_or(|t| !t.contains("event-stream"))
        );
        assert!(
            !a.body.contains("Work") && !a.body.contains("127.0.0.1"),
            "{}",
            a.body
        );
    }
}

/// Every tool that changes something is refused to a reader.
#[test]
fn read_is_only_read_for_every_tool() {
    let f = Fixture::on();
    let (access, _) = f.sign_in(&[("Work", "read")]);
    let count = || f.person.changes(f.space("Work"), 100, None).unwrap().len();
    let before = count();
    let list = f.mcp(&access, "tools/list", json!({})).json();
    for tool in list["result"]["tools"].as_array().unwrap() {
        let name = tool["name"].as_str().unwrap();
        let args = json!({ "node": "Work plan", "from": "Work plan", "to": "Work plan",
            "kind": "related", "title": "Work plan", "body": "changed", "change": 1, "query": "x",
            "name": "a.txt", "content_base64": "YQ==", "action": "set", "label": "l",
            "path": null });
        let a = f.mcp(
            &access,
            "tools/call",
            json!({ "name": name, "arguments": args }),
        );
        assert!(a.status < 500, "{name}: {}", a.body);
    }
    assert_eq!(count(), before);
}

/// Requests a proxy and this server could read differently.
#[test]
fn odd_requests_are_refused() {
    let f = Fixture::on();
    for raw in [
        format!("GET http://{HOST}/mcp HTTP/1.1\r\nHost: {HOST}\r\n\r\n"),
        format!("GET /mcp HTTP/1.1\r\nHost: {HOST}\r\nHost: evil.example\r\n\r\n"),
        "GET /mcp HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n".to_string(),
        format!(
            "POST /token HTTP/1.1\r\nHost: {HOST}\r\nContent-Length: 5\r\nContent-Length: 6\r\n\r\nhello"
        ),
        format!("POST /token HTTP/1.1\r\nHost: {HOST}\r\nTransfer-Encoding: x\r\n\r\nhello"),
    ] {
        let mut s = TcpStream::connect(("127.0.0.1", f.port)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(12))).unwrap();
        s.write_all(raw.as_bytes()).unwrap();
        let mut buffer = [0; 200];
        let n = s.read(&mut buffer).unwrap_or(0);
        let answer = String::from_utf8_lossy(&buffer[..n]).into_owned();
        assert!(
            !answer.contains(" 200") && !answer.contains(" 401"),
            "{raw}: {answer}"
        );
    }
}

/// The spec: a document must hold `client_name`, or it is refused.
#[test]
fn a_document_without_a_name_is_refused() {
    for name in [json!(null), json!(""), json!(" \u{200b}"), json!(7)] {
        let doc = json!({ "client_id": APP, "client_name": name, "redirect_uris": [BACK] });
        assert!(knode_remote::clients::from_document(APP, doc.to_string().as_bytes()).is_err());
    }
}

/// Two approvals at once of programs with one name must make two agents, each with its spaces.
#[test]
fn two_approvals_at_once_make_two_agents() {
    let f = Fixture::on();
    // Ten requests at once is the most one address may start.
    for round in 0..5 {
        let a = f.ask(&[]);
        let b = f.ask(&[]);
        let connect =
            || knode_service::Client::connect(f.dir.path().join("home/service.sock")).unwrap();
        let (one, two) = (connect(), connect());
        let approve = |client: &knode_service::Client, code: &str, space: &str| {
            client
                .call(
                    "remote.approve",
                    json!({ "code": code, "by": me(),
                    "spaces": [{ "space": f.space(space), "level": "read" }] }),
                )
                .map(|v| v["agent"].clone())
        };
        let (x, y) = std::thread::scope(|s| {
            let x = s.spawn(|| approve(&one, &a.code, "Work"));
            let y = s.spawn(|| approve(&two, &b.code, "Personal"));
            (x.join().unwrap(), y.join().unwrap())
        });
        assert_ne!(
            x.unwrap(),
            y.unwrap(),
            "round {round}: one agent for two connections"
        );
        f.come_back(&a);
        f.come_back(&b);
    }
}

/// The other space is not there for any tool that takes a note.
#[test]
fn the_other_space_is_not_there() {
    let f = Fixture::on();
    let (access, _) = f.sign_in(&[("Work", "read")]);
    let mine = f.tool(&access, "read_node", json!({ "title": "Work plan" }));
    assert!(mine.to_string().contains("The Work secret"), "{mine}");
    let other = f.tool(&access, "read_node", json!({ "title": "Personal plan" }));
    assert!(
        !other.to_string().contains("The Personal secret"),
        "{other}"
    );
    let id = f.person.recent(f.space("Personal"), 1).unwrap()[0]
        .id
        .to_string();
    for (tool, args) in [
        ("read_node", json!({ "id": id })),
        ("read_excerpt", json!({ "id": id })),
        ("history", json!({ "node": id })),
    ] {
        let other = f.tool(&access, tool, args);
        assert!(
            tool == "history" || other["isError"] == true,
            "{tool}: {other}"
        );
        assert!(!other.to_string().contains("Personal"), "{tool}: {other}");
        assert!(
            !other.to_string().contains("node.create"),
            "{tool}: {other}"
        );
    }
}

/// An error does not say where the person keeps things: a path has their user name.
#[test]
fn errors_name_no_folder_of_this_computer() {
    let f = Fixture::on();
    let (access, _) = f.sign_in(&[("Work", "read")]);
    let first = f.tool(&access, "recent", json!({}));
    assert_ne!(first["isError"], true, "{first}");
    std::fs::rename(f.space("Work"), f.dir.path().join("gone")).unwrap();
    let place = f.dir.path().display().to_string();
    for (tool, args) in [
        ("recent", json!({})),
        ("search", json!({ "query": "secret" })),
        ("read_node", json!({ "title": "Work plan" })),
    ] {
        let a = f.mcp(
            &access,
            "tools/call",
            json!({ "name": tool, "arguments": args }),
        );
        assert!(!a.body.contains(&place), "{tool}: {}", a.body);
    }
}
