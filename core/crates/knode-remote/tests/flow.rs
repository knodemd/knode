//! Remote access from the outside: the whole flow over HTTP, and everything it refuses.
#![cfg(unix)]

mod common;

use common::*;
use knode_format::GrantLevel;
use serde_json::{Value, json};

const MINUTE: i64 = 60_000;

fn text(result: &Value) -> String {
    result["content"][0]["text"].as_str().unwrap().to_string()
}

#[test]
fn an_agent_finds_its_way_signs_in_and_works() {
    let f = Fixture::on();

    // Told where to sign in, and nothing else.
    let refused = f.send("POST", "/mcp", &[("Host", HOST)], "{}");
    assert_eq!(refused.status, 401);
    let challenge = refused.header("www-authenticate").unwrap();
    assert_eq!(
        challenge,
        format!(
            "Bearer resource_metadata=\"{ISSUER}/.well-known/oauth-protected-resource/mcp\", \
             scope=\"knode\""
        )
    );
    let resource = f
        .get("/.well-known/oauth-protected-resource/mcp", &[])
        .json();
    assert_eq!(resource["resource"], RESOURCE);
    assert_eq!(resource["authorization_servers"], json!([ISSUER]));
    let server = f.get("/.well-known/oauth-authorization-server", &[]).json();
    assert_eq!(server["issuer"], ISSUER);
    assert_eq!(server["code_challenge_methods_supported"], json!(["S256"]));
    assert_eq!(server["client_id_metadata_document_supported"], true);
    assert_eq!(
        server["authorization_response_iss_parameter_supported"],
        true
    );
    assert_eq!(
        server["token_endpoint_auth_methods_supported"],
        json!(["none"])
    );

    // The person sees the request without its code, and types the one of the browser.
    let browser = f.ask(&[]);
    let waiting = f.call("remote.requests", json!({})).unwrap();
    assert_eq!(waiting[0]["name"], "Claude");
    assert_eq!(waiting[0]["site"], "claude.example");
    assert_eq!(waiting[0]["returns_to"], "claude.example");
    assert!(!waiting.to_string().contains(&browser.code));
    let found = f
        .call(
            "remote.find",
            json!({ "code": browser.code.to_lowercase() }),
        )
        .unwrap();
    assert_eq!(found["id"], waiting[0]["id"]);
    let made = f.approve(&browser.code, &[("Work", "write")]).unwrap();
    assert_eq!(made["agent"], "remote-claude");
    assert_eq!(made["finished"], false);

    let back = f.come_back(&browser);
    assert_eq!(back["state"], "a b&c");
    assert_eq!(back["iss"], ISSUER);
    let answer = f.exchange(&back["code"], &[]);
    assert_eq!(answer.header("cache-control"), Some("no-store"));
    assert_eq!(answer.json()["token_type"], "Bearer");
    let (access, _) = tokens(&answer);

    // The tools of `knode mcp`, with the agent's own spaces and name.
    let tools = f.mcp(&access, "tools/list", json!({})).json();
    let names: Vec<&str> = tools["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, knode_mcp::tools::TOOL_NAMES);
    let found = text(&f.tool(&access, "search", json!({ "query": "secret" })));
    assert!(
        found.contains("Work plan") && !found.contains("Personal"),
        "{found}"
    );
    let wrote = f.tool(
        &access,
        "write_node",
        json!({ "title": "From afar", "body": "Written on a phone." }),
    );
    assert_ne!(wrote["isError"], true, "{wrote}");
    let changes = f.person.changes(f.space("Work"), 1, None).unwrap();
    assert_eq!(changes[0].changed_by.actor, "remote-claude");

    // Counted as used, and shown to the person.
    let list = f.call("remote.connections", json!({})).unwrap();
    assert_eq!(list[0]["finished"], true);
    assert!(list[0]["last_used_at"].is_i64());
    assert_eq!(list[0]["spaces"][0]["level"], "write");
}

#[test]
fn older_clients_that_start_with_initialize_work_too() {
    let f = Fixture::on();
    let (access, _) = f.sign_in(&[("Work", "read")]);
    let bearer = format!("Bearer {access}");
    let headers = [
        ("Host", HOST),
        ("Authorization", bearer.as_str()),
        ("Content-Type", "application/json"),
        ("Accept", "application/json, text/event-stream"),
    ];
    let hello = json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
        "protocolVersion": "2025-11-25", "capabilities": {},
        "clientInfo": { "name": "claude-code", "version": "1" } } });
    let answer = f.send("POST", "/mcp", &headers, &hello.to_string());
    assert_eq!(answer.status, 200, "{}", answer.body);
    assert_eq!(answer.header("mcp-session-id"), None);
    let result = &answer.json()["result"];
    assert_eq!(result["protocolVersion"], "2025-11-25");
    // Whatever it calls itself, it is not next to the person's terminal.
    assert!(!result["instructions"].to_string().contains("setup_guide"));
    let ready = json!({ "jsonrpc": "2.0", "method": "notifications/initialized" });
    assert_eq!(
        f.send("POST", "/mcp", &headers, &ready.to_string()).status,
        202
    );
    let mut later = headers.to_vec();
    later.push(("MCP-Protocol-Version", "2025-11-25"));
    let list = json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" });
    let answer = f.send("POST", "/mcp", &later, &list.to_string());
    assert!(
        answer.json()["result"]["tools"].is_array(),
        "{}",
        answer.body
    );
    // No stream and no session to end.
    assert_eq!(f.send("GET", "/mcp", &headers, "").status, 405);
    assert_eq!(f.send("DELETE", "/mcp", &headers, "").status, 405);
}

#[test]
fn programs_that_register_themselves_can_sign_in() {
    let f = Fixture::on();
    let json_headers = [("Host", HOST), ("Content-Type", "application/json")];
    let doc = json!({ "client_name": "Inspector", "redirect_uris": ["http://localhost/callback"] });
    let registered = f.send("POST", "/register", &json_headers, &doc.to_string());
    assert_eq!(registered.status, 201, "{}", registered.body);
    let id = registered.json()["client_id"].as_str().unwrap().to_string();
    assert_eq!(registered.json()["token_endpoint_auth_method"], "none");

    // A native app listens on whatever port it got.
    let native = "http://localhost:3118/callback";
    let browser = f.ask(&[("client_id", &id), ("redirect_uri", native)]);
    let waiting = f.call("remote.requests", json!({})).unwrap();
    assert_eq!(waiting[0]["site"], Value::Null);
    assert_eq!(waiting[0]["returns_to_this_computer"], true);
    f.approve(&browser.code, &[("Work", "read")]).unwrap();
    let code = f.come_back(&browser)["code"].clone();
    let answer = f.exchange(&code, &[("client_id", &id), ("redirect_uri", native)]);
    assert_eq!(answer.status, 200, "{}", answer.body);

    for bad in [
        json!({ "redirect_uris": ["http://example.com/cb"] }),
        json!({ "redirect_uris": ["javascript:alert(1)"] }),
        json!({}),
    ] {
        let answer = f.send("POST", "/register", &json_headers, &bad.to_string());
        assert_eq!(answer.status, 400);
        assert_eq!(answer.json()["error"], "invalid_client_metadata");
    }
}

#[test]
fn a_mistake_about_the_program_never_leaves_the_page() {
    let f = Fixture::on();
    for change in [
        ("redirect_uri", "https://evil.example/cb"),
        (
            "redirect_uri",
            "https://claude.example/api/mcp/auth_callback/",
        ),
        ("redirect_uri", ""),
        ("client_id", "https://unknown.example/client"),
        ("client_id", "https://127.0.0.1/client"),
        ("client_id", "nobody"),
        ("client_id", ""),
    ] {
        let answer = f.get(&f.authorize_path(&[change]), &[]);
        assert_eq!(answer.status, 400, "{change:?}");
        assert_eq!(answer.header("location"), None, "{change:?}");
        assert_eq!(answer.header("set-cookie"), None);
    }
    // Known mistakes of a known program go back to it, with who says so.
    for (change, error) in [
        (("response_type", "token"), "unsupported_response_type"),
        (("code_challenge", ""), "invalid_request"),
        (("code_challenge_method", "plain"), "invalid_request"),
        (("code_challenge_method", ""), "invalid_request"),
        (("resource", "https://other.example/mcp"), "invalid_target"),
    ] {
        let caller = [("X-Forwarded-For", "5.6.7.8")];
        let answer = f.get(&f.authorize_path(&[change]), &caller);
        assert_eq!(answer.status, 302, "{change:?}");
        let to = answer.header("location").unwrap();
        assert!(to.starts_with(BACK), "{to}");
        let back = read_query(to);
        assert_eq!(back["error"], error);
        assert_eq!(back["iss"], ISSUER);
        assert_eq!(back["state"], "a b&c");
    }
    assert_eq!(f.call("remote.requests", json!({})).unwrap(), json!([]));
}

#[test]
fn a_stranger_gets_nothing_from_a_request() {
    let f = Fixture::on();
    let browser = f.ask(&[]);

    // The page cannot be framed, runs nothing, and is not remembered.
    let page = f.get(&browser.wait, &[("Cookie", &browser.cookie)]);
    let policy = page.header("content-security-policy").unwrap();
    assert!(policy.contains("frame-ancestors 'none'") && policy.contains("default-src 'none'"));
    assert_eq!(page.header("x-frame-options"), Some("DENY"));
    assert_eq!(page.header("cache-control"), Some("no-store"));
    assert_eq!(page.header("referrer-policy"), Some("no-referrer"));
    assert!(!page.body.contains("<script") && !page.body.contains("<form"));
    let started = f.get(&f.authorize_path(&[]), &[]);
    let cookie = started.header("set-cookie").unwrap();
    for part in ["__Host-", "Secure", "HttpOnly", "SameSite=Lax", "Path=/"] {
        assert!(cookie.contains(part), "{cookie}");
    }
    // Inside a frame or an image of another site it does not even start.
    for to in ["iframe", "image"] {
        let framed = f.get(&f.authorize_path(&[]), &[("Sec-Fetch-Dest", to)]);
        assert_eq!(framed.status, 400);
    }

    // Another browser with the address of the page sees nothing, before or after.
    let other = browser.cookie.replace('=', "=x");
    for cookie in ["", other.as_str()] {
        let answer = f.get(&browser.wait, &[("Cookie", cookie)]);
        assert_eq!(answer.status, 410);
        assert!(!answer.body.contains(&browser.code));
    }
    // Knowing that a request waits is not enough to approve it.
    let error = f.approve("AAA-AAA", &[("Work", "read")]).unwrap_err();
    assert!(error.contains("No request shows that code"), "{error}");
    f.approve(&browser.code, &[("Work", "read")]).unwrap();
    assert_eq!(f.get(&browser.wait, &[]).status, 410);
    // Approved once, and answered once.
    assert!(f.approve(&browser.code, &[("Work", "read")]).is_err());
    assert!(f.come_back(&browser).contains_key("code"));
    let again = f.get(&browser.wait, &[("Cookie", &browser.cookie)]);
    assert_eq!(again.status, 410);
}

#[test]
fn a_request_can_be_denied_and_does_not_wait_for_ever() {
    let f = Fixture::on();
    let browser = f.ask(&[]);
    let id = f.call("remote.requests", json!({})).unwrap()[0]["id"].clone();
    f.call("remote.deny", json!({ "request": id })).unwrap();
    let back = f.come_back(&browser);
    assert_eq!(back["error"], "access_denied");
    assert_eq!(back["iss"], ISSUER);
    assert!(!back.contains_key("code"));

    let late = f.ask(&[]);
    f.pass(10 * MINUTE);
    assert!(f.approve(&late.code, &[("Work", "read")]).is_err());
    let gone = f.get(&late.wait, &[("Cookie", &late.cookie)]);
    assert_eq!(gone.status, 410);
    assert_eq!(f.call("agents.list", json!({})).unwrap(), json!([]));
}

#[test]
fn approving_needs_real_spaces_and_leaves_nothing_behind_when_it_fails() {
    let f = Fixture::on();
    let browser = f.ask(&[]);
    assert!(f.approve(&browser.code, &[]).is_err());
    assert!(f.approve(&browser.code, &[("Work", "none")]).is_err());
    assert!(
        f.approve(&browser.code, &[("Work", "read"), ("Nowhere", "read")])
            .is_err()
    );
    let agents = f.person.agents().unwrap();
    assert!(agents.iter().all(|a| !a.has_valid_key()));
    let work = f.space("Work");
    assert!(
        agents
            .iter()
            .flat_map(|a| &a.spaces)
            .filter(|g| g.space == work)
            .all(|g| g.level == Some(GrantLevel::None))
    );
    // It still waits, and a name is never given to a second agent.
    let made = f.approve(&browser.code, &[("Work", "read")]).unwrap();
    assert_eq!(made["agent"], "remote-claude-2");
}

#[test]
fn a_code_is_for_one_program_one_verifier_one_address_and_one_use() {
    let f = Fixture::on();
    let code = f.code(&[("Work", "read")]);
    for (change, error) in [
        (("code_verifier", "a".repeat(43)), "invalid_grant"),
        (("code_verifier", CHALLENGE.to_string()), "invalid_grant"),
        (("code_verifier", "short".to_string()), "invalid_grant"),
        (("code_verifier", String::new()), "invalid_request"),
        (
            ("client_id", "https://other.example/x".into()),
            "invalid_grant",
        ),
        (
            ("redirect_uri", "https://claude.example/x".into()),
            "invalid_grant",
        ),
        (
            ("resource", "https://other.example/mcp".into()),
            "invalid_target",
        ),
        (("code", invented("knc_")), "invalid_grant"),
        (("grant_type", "password".into()), "unsupported_grant_type"),
    ] {
        let answer = f.exchange(&code, &[(change.0, &change.1)]);
        assert_eq!(answer.status, 400, "{change:?}");
        assert_eq!(answer.json()["error"], error, "{change:?}");
    }
    let (access, refresh) = tokens(&f.exchange(&code, &[]));
    assert_eq!(f.mcp(&access, "tools/list", json!({})).status, 200);

    // Used twice: whoever holds the tokens is out, and the agent with them.
    let again = f.exchange(&code, &[]);
    assert_eq!(again.json()["error"], "invalid_grant");
    assert_eq!(f.mcp(&access, "tools/list", json!({})).status, 401);
    assert_eq!(f.refresh(&refresh).status, 400);
    assert!(!f.person.agents().unwrap()[0].has_valid_key());
    assert_eq!(f.call("remote.connections", json!({})).unwrap(), json!([]));
}

#[test]
fn a_code_expires() {
    let f = Fixture::on();
    let code = f.code(&[("Work", "read")]);
    f.pass(MINUTE);
    assert_eq!(f.exchange(&code, &[]).json()["error"], "invalid_grant");
}

#[test]
fn tokens_expire_rotate_and_end_the_connection_when_reused() {
    let f = Fixture::on();
    let (access, refresh) = f.sign_in(&[("Work", "read")]);
    f.pass(30 * MINUTE);
    let expired = f.mcp(&access, "tools/list", json!({}));
    assert_eq!(expired.status, 401);
    assert!(
        expired
            .header("www-authenticate")
            .unwrap()
            .contains("error=\"invalid_token\"")
    );
    let (access2, refresh2) = tokens(&f.refresh(&refresh));
    assert_ne!(refresh, refresh2);
    assert_eq!(f.mcp(&access2, "tools/list", json!({})).status, 200);
    // An access token does not refresh, and a refresh token does not open.
    assert_eq!(f.refresh(&access2).status, 400);
    assert_eq!(f.mcp(&refresh2, "tools/list", json!({})).status, 401);
    // The old one again: somebody has a copy.
    assert_eq!(f.refresh(&refresh).json()["error"], "invalid_grant");
    assert_eq!(f.mcp(&access2, "tools/list", json!({})).status, 401);
    assert_eq!(f.refresh(&refresh2).status, 400);
    assert!(!f.person.agents().unwrap()[0].has_valid_key());

    let (_, old) = f.sign_in(&[("Work", "read")]);
    f.pass(61 * 24 * 60 * MINUTE);
    assert_eq!(f.refresh(&old).json()["error"], "invalid_grant");
}

#[test]
fn revoking_takes_effect_at_once_wherever_it_is_done() {
    let f = Fixture::on();
    let ok = |token: &str| f.mcp(token, "tools/list", json!({})).status == 200;

    // From remote access.
    let (first, refresh) = f.sign_in(&[("Work", "read")]);
    assert!(ok(&first));
    f.call(
        "remote.revoke",
        json!({ "connection": "remote-claude", "by": me() }),
    )
    .unwrap();
    assert!(!ok(&first));
    assert_eq!(f.refresh(&refresh).status, 400);
    assert!(!f.dir.path().join("home/agent-keys/claude").exists());

    // From the list of agents, like any agent.
    let (second, refresh) = f.sign_in(&[("Work", "read")]);
    assert!(ok(&second));
    f.person.revoke_agent("remote-claude-2", &me()).unwrap();
    assert!(!ok(&second));
    assert_eq!(f.call("remote.connections", json!({})).unwrap(), json!([]));
    assert_eq!(f.refresh(&refresh).status, 400);

    // By the program itself.
    let (third, refresh) = f.sign_in(&[("Work", "read")]);
    assert_eq!(f.post_form("/revoke", &[("token", &refresh)]).status, 200);
    assert!(!ok(&third));
    assert!(
        f.person
            .agents()
            .unwrap()
            .iter()
            .all(|a| !a.has_valid_key())
    );
    let (fourth, refresh) = f.sign_in(&[("Work", "read")]);
    f.post_form("/revoke", &[("token", &fourth)]);
    assert!(!ok(&fourth));
    assert_eq!(f.refresh(&refresh).status, 200);
    let unknown = f.post_form("/revoke", &[("token", &invented("knr_"))]);
    assert_eq!(unknown.status, 200);

    // Taking the space away is enough to see nothing.
    let (fifth, _) = f.sign_in(&[("Work", "read")]);
    f.person
        .set_grant("remote-claude-5", f.space("Work"), GrantLevel::None, &me())
        .unwrap();
    let blind = f.mcp(
        &fifth,
        "tools/call",
        json!({ "name": "recent", "arguments": {} }),
    );
    assert_eq!(blind.status, 403);
    assert!(!blind.body.contains("plan"));
}

#[test]
fn the_service_checks_every_call_as_for_any_agent() {
    let f = Fixture::on();
    let (access, _) = f.sign_in(&[("Work", "read")]);
    let note = json!({ "title": "No", "body": "No." });
    let refused = f.tool(&access, "write_node", note.clone());
    assert_eq!(refused["isError"], true, "{refused}");
    // The other space is not empty: it is not there. What its own space holds is.
    let read = |title: &str| f.tool(&access, "read_node", json!({ "title": title }));
    let found = read("Work plan");
    assert!(found.to_string().contains("The Work secret"), "{found}");
    let missing = read("Personal plan");
    assert_eq!(missing["isError"], true, "{missing}");
    assert!(!missing.to_string().contains("The Personal secret"));
    for (tool, arguments) in [
        ("recent", json!({})),
        ("projects", json!({})),
        ("search", json!({ "query": "secret" })),
    ] {
        let answer = f.tool(&access, tool, arguments);
        let nodes = answer["structuredContent"].to_string();
        assert!(!nodes.contains("Personal"), "{tool}: {answer}");
    }
    let titles: Vec<String> = f
        .person
        .recent(f.space("Work"), 10)
        .unwrap()
        .into_iter()
        .map(|n| n.title)
        .collect();
    assert_eq!(titles, ["Work plan"]);
    // A change of level counts on the next call.
    f.person
        .set_grant("remote-claude", f.space("Work"), GrantLevel::Write, &me())
        .unwrap();
    assert_ne!(f.tool(&access, "write_node", note)["isError"], true);
    // Files and commands of this computer are not for an agent elsewhere.
    let file = f.tool(
        &access,
        "attach_file",
        json!({ "node": "Work plan", "path": "/etc/hosts" }),
    );
    assert!(text(&file).contains("remote agent"), "{file}");
    assert_eq!(f.tool(&access, "setup_guide", json!({}))["isError"], true);
}

#[test]
fn an_agent_cannot_manage_remote_access() {
    let f = Fixture::on();
    f.sign_in(&[("Work", "write")]);
    let key = std::fs::read_dir(f.dir.path().join("home/agent-keys"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let key = std::fs::read_to_string(key).unwrap();
    let agent =
        knode_service::Client::connect_as_agent(f.dir.path().join("home/service.sock"), key.trim())
            .unwrap();
    for method in [
        "remote.status",
        "remote.requests",
        "remote.find",
        "remote.approve",
        "remote.connections",
        "remote.turn_on",
        "remote.turn_off",
        "remote.revoke",
        "remote.plan",
        "remote.deny",
    ] {
        match agent.call(method, json!({})) {
            Err(knode_service::Error::Rpc(e)) => assert_eq!(e.kind(), Some("forbidden")),
            other => panic!("{method}: {other:?}"),
        }
    }
}

#[test]
fn nothing_answers_without_a_token_or_to_another_name() {
    let f = Fixture::on();
    let body = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }).to_string();
    for value in [
        String::new(),
        "Bearer".into(),
        "Bearer ".into(),
        "Basic YTpi".into(),
        format!("Bearer {}", invented("kna_")),
    ] {
        let headers = [("Host", HOST), ("Authorization", value.as_str())];
        let answer = f.send("POST", "/mcp", &headers, &body);
        assert_eq!(answer.status, 401, "{value}");
        for hint in ["Work", "Personal", "search", "/Users", "home"] {
            assert!(!answer.body.contains(hint), "{}", answer.body);
        }
    }
    // A token in the address is not one.
    let (access, _) = f.sign_in(&[("Work", "read")]);
    let path = format!("/mcp?access_token={access}");
    assert_eq!(f.send("POST", &path, &[("Host", HOST)], &body).status, 401);

    // DNS rebinding: a page whose name points here names itself, not Knode.
    let local = format!("127.0.0.1:{}", f.port);
    let bearer = format!("Bearer {access}");
    for host in [
        "evil.example",
        "localhost",
        local.as_str(),
        "mac.example.ts.net:8443",
    ] {
        for path in ["/mcp", "/token", "/.well-known/oauth-authorization-server"] {
            let headers = [("Host", host), ("Authorization", bearer.as_str())];
            assert_eq!(f.send("POST", path, &headers, &body).status, 403, "{host}");
        }
    }
    let twice = [("Host", HOST), ("Host", "evil.example")];
    assert!(matches!(
        f.send("GET", "/mcp", &twice, "").status,
        400 | 403
    ));

    // Another site in a browser.
    for origin in ["https://evil.example", "null", "http://mac.example.ts.net"] {
        for path in ["/mcp", "/token", "/register", "/revoke", "/authorize"] {
            let headers = [
                ("Host", HOST),
                ("Origin", origin),
                ("Authorization", bearer.as_str()),
            ];
            let answer = f.send("POST", path, &headers, &body);
            assert_eq!(answer.status, 403, "{origin} {path}");
            assert_eq!(answer.header("access-control-allow-origin"), None);
        }
    }
    for path in [
        "/",
        "/admin",
        "/mcp/",
        "/mcp/x",
        "/authorize/",
        "/service.sock",
    ] {
        assert_eq!(f.get(path, &[]).status, 404, "{path}");
    }
}

#[test]
fn a_token_is_only_for_the_address_it_was_given_for() {
    let f = Fixture::on();
    let (access, refresh) = f.sign_in(&[("Work", "read")]);
    f.turn_on("https://other.example.com");
    let bearer = format!("Bearer {access}");
    let headers = [("Host", "other.example.com"), ("Authorization", &*bearer)];
    assert_eq!(f.send("POST", "/mcp", &headers, "{}").status, 401);
    let form = query(&[
        ("grant_type", "refresh_token"),
        ("refresh_token", &refresh),
        ("client_id", APP),
        ("resource", "https://other.example.com/mcp"),
    ]);
    let headers = [
        ("Host", "other.example.com"),
        ("Content-Type", "application/x-www-form-urlencoded"),
    ];
    let answer = f.send("POST", "/token", &headers, &form);
    assert_eq!(answer.json()["error"], "invalid_target");
}

#[test]
fn too_much_is_refused() {
    let f = Fixture::on();
    // Large requests to sign in, before and after they are read.
    let form = [
        ("Host", HOST),
        ("Content-Type", "application/x-www-form-urlencoded"),
    ];
    let big = format!("grant_type={}", "a".repeat(20_000));
    assert_eq!(f.send("POST", "/token", &form, &big).status, 413);
    let (access, _) = f.sign_in(&[("Work", "read")]);
    let bearer = format!("Bearer {access}");
    let headers = [
        ("Host", HOST),
        ("Authorization", bearer.as_str()),
        ("Content-Type", "application/json"),
        ("Accept", "application/json, text/event-stream"),
    ];
    let big = "a".repeat(9 * 1024 * 1024);
    assert_eq!(f.send("POST", "/mcp", &headers, &big).status, 413);

    // One stranger cannot fill the list, and does not stop another caller.
    let from = |ip| ("X-Forwarded-For", ip);
    let statuses: Vec<u16> = (0..12)
        .map(|_| f.get(&f.authorize_path(&[]), &[from("1.2.3.4")]).status)
        .collect();
    assert_eq!(statuses.iter().filter(|s| **s == 302).count(), 5);
    assert!(statuses.contains(&429));
    let spoofed = f.get(&f.authorize_path(&[]), &[from("9.9.9.9, 1.2.3.4")]);
    assert_eq!(spoofed.status, 429);
    let other = f.get(&f.authorize_path(&[]), &[from("5.6.7.8")]);
    assert_eq!(other.status, 302);
    // The document was read once.
    let reads = f.documents.reads.load(std::sync::atomic::Ordering::SeqCst);
    assert_eq!(reads, 1);

    // One agent asking without end is slowed down.
    let statuses: Vec<u16> = (0..80)
        .map(|_| f.mcp(&access, "tools/list", json!({})).status)
        .collect();
    assert!(statuses.contains(&429));
}

#[test]
fn connections_outlive_the_service_and_secrets_are_not_on_disk() {
    let mut f = Fixture::on();
    let (access, refresh) = f.sign_in(&[("Work", "read")]);
    f.restart();
    assert_eq!(f.mcp(&access, "tools/list", json!({})).status, 200);
    let (access2, refresh2) = tokens(&f.refresh(&refresh));
    f.tool(&access2, "search", json!({ "query": "secret" }));
    let home = f.dir.path().join("home");
    let mut seen = 0;
    for entry in std::fs::read_dir(&home).unwrap() {
        let path = entry.unwrap().path();
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        seen += 1;
        let text = String::from_utf8_lossy(&bytes);
        for secret in [&access, &refresh, &access2, &refresh2] {
            assert!(!text.contains(secret.as_str()), "{}", path.display());
        }
        assert!(!text.contains("The Work secret"), "{}", path.display());
    }
    assert!(seen >= 3);
    use std::os::unix::fs::PermissionsExt;
    for file in ["remote.json", "remote-connections.json"] {
        let mode = home.join(file).metadata().unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600, "{file}");
    }
}

#[test]
fn a_connection_that_never_finished_is_cleaned_up() {
    let mut f = Fixture::on();
    let browser = f.ask(&[]);
    f.approve(&browser.code, &[("Work", "read")]).unwrap();
    f.pass(12 * MINUTE);
    // The sweep runs when it starts to listen, and every minute.
    f.restart();
    for _ in 0..100 {
        if f.call("remote.connections", json!({})).unwrap() == json!([]) {
            assert!(!f.person.agents().unwrap()[0].has_valid_key());
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    panic!("the connection is still there");
}
