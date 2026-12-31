//! `knode connect` for every agent whose settings file it edits, in a sandboxed home and XDG
//! config folder: the real settings of the person running the tests are never read or touched.

mod common;

use std::fs;
use std::path::{Path, PathBuf};

use common::Sandbox;
use serde_json::{Value, json};

/// Where Electron editors keep their data in the sandbox.
fn app_data(sb: &Sandbox) -> PathBuf {
    if cfg!(target_os = "macos") {
        sb.home().join("Library/Application Support")
    } else {
        sb.path("config")
    }
}

fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn read_json(path: &Path) -> Value {
    serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap()
}

/// Reads JSON with comments and trailing commas.
fn read_jsonc(path: &Path) -> Value {
    let text = fs::read_to_string(path).unwrap();
    jsonc_parser::cst::CstRootNode::parse(&text, &Default::default())
        .unwrap()
        .value()
        .and_then(|v| v.to_serde_value())
        .unwrap()
}

fn args(agent: &str) -> Value {
    json!(["mcp", "--agent", agent])
}

/// Connects `agent` with `--print` (which must change nothing), then for real, then again
/// (which must change nothing either). Returns the output of the real run.
fn connect_checked(sb: &Sandbox, agent: &str, files: &[&Path]) -> String {
    let before: Vec<Option<String>> = files.iter().map(|f| fs::read_to_string(f).ok()).collect();
    let out = sb.ok(&["connect", agent, "--print"]);
    assert!(out.contains("Would write"), "{out}");
    let after: Vec<Option<String>> = files.iter().map(|f| fs::read_to_string(f).ok()).collect();
    assert_eq!(before, after, "--print changed a file");

    let out = sb.ok(&["connect", agent]);
    for (file, before) in files.iter().zip(&before) {
        assert!(
            out.contains(&format!("in {}", file.display())),
            "{agent}: {out}"
        );
        let mut backup = file.as_os_str().to_owned();
        backup.push(".knode-backup");
        let backup = PathBuf::from(backup);
        match before {
            Some(text) => assert_eq!(&fs::read_to_string(&backup).unwrap(), text),
            None => assert!(!backup.exists()),
        }
    }
    let written: Vec<String> = files
        .iter()
        .map(|f| fs::read_to_string(f).unwrap())
        .collect();
    let again = sb.ok(&["connect", agent]);
    assert!(!again.contains("Gave"), "{again}");
    assert!(again.contains("Knode is already in"), "{again}");
    let still: Vec<String> = files
        .iter()
        .map(|f| fs::read_to_string(f).unwrap())
        .collect();
    assert_eq!(written, still, "connecting twice changed a file");
    out
}

#[test]
fn cursor() {
    let sb = Sandbox::new();
    sb.ok(&["init", "work"]);
    let file = sb.home().join(".cursor/mcp.json");
    write(
        &file,
        r#"{"mcpServers": {"other": {"command": "x"}, "knode": {"command": "/old"}}}"#,
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
    }
    let out = connect_checked(&sb, "cursor", &[&file]);
    assert!(out.contains("Restart Cursor to use it."), "{out}");
    let value = read_json(&file);
    assert_eq!(value["mcpServers"]["other"]["command"], "x");
    assert_eq!(value["mcpServers"]["knode"]["type"], "stdio");
    assert_eq!(value["mcpServers"]["knode"]["args"], args("cursor"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    // Cursor reads plain JSON: a file with comments is refused and left alone.
    write(&file, "// mine\n{}");
    let err = sb.fails(&["connect", "cursor"]);
    assert!(err.contains("it has comments"), "{err}");
    assert_eq!(fs::read_to_string(&file).unwrap(), "// mine\n{}");
}

#[test]
fn windsurf_uses_every_folder_it_has() {
    let sb = Sandbox::new();
    let current = sb.path("config/devin/mcp_config.json");
    let legacy = sb.home().join(".codeium/windsurf/mcp_config.json");

    // Nothing there yet: the location in the current docs.
    let out = sb.ok(&["connect", "windsurf"]);
    assert!(out.contains("Refresh the MCP servers in Cascade"), "{out}");
    assert_eq!(
        read_json(&current)["mcpServers"]["knode"]["args"],
        args("windsurf")
    );
    assert!(!legacy.exists());

    // An older Windsurf as well: both.
    write(&legacy, r#"{"mcpServers": {}}"#);
    connect_checked(&sb, "windsurf", &[&legacy]);
    assert_eq!(
        read_json(&legacy)["mcpServers"]["knode"]["args"],
        args("windsurf")
    );
}

#[test]
fn cline_in_every_editor_and_its_cli() {
    let sb = Sandbox::new();
    // Not installed anywhere: refused before the agent gets a key.
    let err = sb.fails(&["connect", "cline"]);
    assert!(err.contains("Cline was not found"), "{err}");
    assert!(!sb.knode_home().join("agent-keys/cline.key").exists());

    let storage = |host: &str| {
        app_data(&sb)
            .join(host)
            .join("User/globalStorage/saoudrizwan.claude-dev")
    };
    fs::create_dir_all(storage("Code")).unwrap();
    let cursor = storage("Cursor").join("settings/cline_mcp_settings.json");
    write(
        &cursor,
        "{\n  \"mcpServers\": {\n    \"x\": {\"command\": \"y\", \"disabled\": true}\n  }\n}\n",
    );
    fs::create_dir_all(sb.home().join(".cline")).unwrap();
    let code = storage("Code").join("settings/cline_mcp_settings.json");
    let cli = sb
        .home()
        .join(".cline/data/settings/cline_mcp_settings.json");
    let out = connect_checked(&sb, "cline", &[&code, &cursor, &cli]);
    assert!(out.contains("Added Knode to Cline in VS Code"), "{out}");
    assert!(out.contains("Added Knode to Cline in Cursor"), "{out}");
    assert!(out.contains("Added Knode to Cline CLI"), "{out}");
    for file in [&code, &cursor, &cli] {
        let knode = &read_json(file)["mcpServers"]["knode"];
        assert_eq!(knode["args"], args("cline"));
        assert_eq!(knode["disabled"], false);
    }
    assert_eq!(read_json(&cursor)["mcpServers"]["x"]["disabled"], true);
}

#[test]
fn roo_code() {
    let sb = Sandbox::new();
    let err = sb.fails(&["connect", "roo-code"]);
    assert!(err.contains("Roo Code was not found"), "{err}");
    let dir = app_data(&sb).join("VSCodium/User/globalStorage/rooveterinaryinc.roo-cline");
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join("settings/mcp_settings.json");
    let out = connect_checked(&sb, "roo", &[&file]);
    assert!(out.contains("Roo Code in VSCodium"), "{out}");
    assert_eq!(
        read_json(&file)["mcpServers"]["knode"],
        json!({
            "command": read_json(&file)["mcpServers"]["knode"]["command"],
            "args": args("roo-code"),
        })
    );
}

#[test]
fn copilot_cli() {
    let sb = Sandbox::new();
    let file = sb.home().join(".copilot/mcp-config.json");
    connect_checked(&sb, "copilot-cli", &[&file]);
    let knode = &read_json(&file)["mcpServers"]["knode"];
    assert_eq!(knode["type"], "local");
    assert_eq!(knode["args"], args("copilot-cli"));
    assert_eq!(knode["tools"], json!(["*"]));
}

#[test]
fn opencode_keeps_comments() {
    let sb = Sandbox::new();
    let file = sb.path("config/opencode/opencode.jsonc");
    write(
        &file,
        "{\n  // my model\n  \"model\": \"anthropic/claude\",\n  \"mcp\": {},\n}\n",
    );
    connect_checked(&sb, "opencode", &[&file]);
    let text = fs::read_to_string(&file).unwrap();
    assert!(
        text.starts_with("{\n  // my model\n  \"model\": \"anthropic/claude\",\n"),
        "{text}"
    );
    let knode = &read_jsonc(&file)["mcp"]["knode"];
    assert_eq!(knode["type"], "local");
    assert_eq!(knode["enabled"], true);
    let command = knode["command"].as_array().unwrap();
    assert!(command[0].as_str().unwrap().ends_with("knode"));
    assert_eq!(json!(command[1..]), args("opencode"));
    assert!(!sb.path("config/opencode/opencode.json").exists());
}

#[test]
fn amp() {
    let sb = Sandbox::new();
    let file = sb.home().join(".config/amp/settings.json");
    write(&file, "{\n  \"amp.notifications.enabled\": false\n}\n");
    connect_checked(&sb, "amp", &[&file]);
    let value = read_json(&file);
    assert_eq!(value["amp.notifications.enabled"], false);
    assert_eq!(value["amp.mcpServers"]["knode"]["args"], args("amp"));
}

#[test]
fn vscode_keeps_comments() {
    let sb = Sandbox::new();
    let file = app_data(&sb).join("Code/User/mcp.json");
    write(
        &file,
        "{\n  // servers I use\n  \"servers\": {\n    \"other\": { \"type\": \"stdio\", \"command\": \"x\" } // mine\n  }\n}\n",
    );
    let insiders = app_data(&sb).join("Code - Insiders/User");
    fs::create_dir_all(&insiders).unwrap();
    let insiders = insiders.join("mcp.json");
    let out = connect_checked(&sb, "vscode", &[&file, &insiders]);
    assert!(out.contains("Reload VS Code to use it."), "{out}");
    let text = fs::read_to_string(&file).unwrap();
    assert!(text.contains("// servers I use"), "{text}");
    assert!(text.contains("// mine"), "{text}");
    for file in [&file, &insiders] {
        let knode = &read_jsonc(file)["servers"]["knode"];
        assert_eq!(knode["type"], "stdio");
        assert_eq!(knode["args"], args("vscode"));
    }
}

#[test]
fn zed_keeps_comments() {
    let sb = Sandbox::new();
    let file = if cfg!(target_os = "macos") {
        sb.home().join(".config/zed/settings.json")
    } else {
        sb.path("config/zed/settings.json")
    };
    let original =
        "// Zed settings\n{\n  \"theme\": \"One Dark\", // mine\n  \"ui_font_size\": 16,\n}\n";
    write(&file, original);
    connect_checked(&sb, "zed", &[&file]);
    let text = fs::read_to_string(&file).unwrap();
    assert!(
        text.starts_with("// Zed settings\n{\n  \"theme\": \"One Dark\", // mine\n"),
        "{text}"
    );
    let knode = &read_jsonc(&file)["context_servers"]["knode"];
    assert_eq!(knode["args"], args("zed"));
    assert_eq!(knode["env"], json!({}));

    // Something no JSON reader accepts is refused, and the file is left alone.
    write(&file, "{ 'theme': 'One Dark' }");
    let err = sb.fails(&["connect", "zed"]);
    assert!(err.contains("not valid JSON"), "{err}");
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        "{ 'theme': 'One Dark' }"
    );
}

#[test]
fn aider_gets_guidance_and_no_key() {
    let sb = Sandbox::new();
    let out = sb.ok(&["connect", "aider"]);
    assert!(out.contains("Aider has no MCP client"), "{out}");
    assert!(out.contains("knode markdown folder"), "{out}");
    assert!(out.contains("/run knode search"), "{out}");
    assert!(!sb.knode_home().join("agent-keys").exists());
    assert!(!sb.knode_home().join("agents.json").exists());
}

#[test]
fn t3_keeps_the_other_settings() {
    let sb = Sandbox::new();
    let file = sb.home().join(".t3/userdata/settings.json");
    write(
        &file,
        "{\n  // mine\n  \"disabledSkills\": [\"grill-me\"],\n  \"mcpServers\": {\n    \"playwright\": { \"command\": \"npx\" },\n  },\n}\n",
    );
    let out = connect_checked(&sb, "t3", &[&file]);
    assert!(out.contains("picks it up by itself"), "{out}");
    let text = fs::read_to_string(&file).unwrap();
    assert!(text.starts_with("{\n  // mine\n"), "{text}");
    let value = read_jsonc(&file);
    assert_eq!(value["disabledSkills"], json!(["grill-me"]));
    assert_eq!(value["mcpServers"]["playwright"]["command"], "npx");
    let knode = &value["mcpServers"]["knode"];
    assert!(knode["command"].as_str().unwrap().ends_with("knode"));
    assert_eq!(knode["args"], args("t3"));
}

#[test]
fn t3_refuses_a_file_it_cannot_read_and_gives_no_key() {
    let sb = Sandbox::new();
    let file = sb.home().join(".t3/userdata/settings.json");
    write(&file, "{\"mcpServers\": {");
    let err = sb.fails(&["connect", "t3"]);
    assert!(err.contains("not valid JSON"), "{err}");
    assert_eq!(fs::read_to_string(&file).unwrap(), "{\"mcpServers\": {");
    assert!(!sb.knode_home().join("agent-keys").exists());
}

/// T3 Code writes the servers in a longer form whenever it saves its settings.
#[test]
fn t3_is_still_connected_after_t3_saves_its_settings() {
    let sb = Sandbox::new();
    sb.ok(&["init", "personal"]);
    sb.ok(&["init", "work"]);
    let work = sb.space("work");
    let work = work.to_str().unwrap();
    let file = sb.home().join(".t3/userdata/settings.json");
    sb.ok(&["connect", "t3", "--space", work]);
    let entry = read_json(&file)["mcpServers"]["knode"].clone();
    assert_eq!(
        entry["args"],
        json!(["mcp", "--agent", "t3", "--space", work])
    );
    let save = |enabled: bool| {
        let saved = json!({"mcpServers": {"knode": {"enabled": enabled, "transport": {
            "type": "stdio", "command": entry["command"], "args": entry["args"], "env": []
        }}}});
        write(&file, &saved.to_string());
        saved
    };

    let saved = save(true);
    let list: Value = serde_json::from_str(&sb.ok(&["connect", "--list", "--json"])).unwrap();
    let t3 = list["agents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["agent"] == "t3")
        .unwrap();
    assert_eq!(t3["detected"], true);
    assert_eq!(t3["connected"], true);
    sb.ok(&["connect", "t3", "--check", "--space", work]);
    // The space it is fixed to is kept, and nothing is written.
    let out = sb.ok(&["connect", "t3"]);
    assert!(out.contains("stays fixed to"), "{out}");
    assert!(out.contains("already in T3 Code"), "{out}");
    assert_eq!(read_json(&file), saved);

    // Switched off in T3 Code: connecting again switches it on, still fixed to its space.
    save(false);
    sb.ok(&["connect", "t3"]);
    assert_eq!(read_json(&file)["mcpServers"]["knode"], entry);
}

#[test]
fn t3_follows_its_home_variable() {
    let sb = Sandbox::new();
    for (home, dir) in [
        ("~/t3 data", sb.home().join("t3 data")),
        (sb.path("t3").to_str().unwrap(), sb.path("t3")),
    ] {
        let out = sb
            .cmd()
            .env("T3CODE_HOME", home)
            .args(["connect", "t3"])
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        let value = read_json(&dir.join("userdata/settings.json"));
        assert_eq!(value["mcpServers"]["knode"]["args"], args("t3"));
    }
    assert!(!sb.home().join(".t3").exists());
}

#[test]
fn list_shows_every_agent_and_what_is_here() {
    let sb = Sandbox::new();
    fs::create_dir_all(sb.home().join(".cursor")).unwrap();
    write(
        &sb.path("config/opencode/opencode.json"),
        r#"{"mcp": {"knode": {"type": "local", "command": ["knode"]}}}"#,
    );
    let out = sb.ok(&["connect", "--list"]);
    for agent in [
        "claude-code",
        "codex",
        "gemini",
        "claude-desktop",
        "cursor",
        "windsurf",
        "cline",
        "roo-code",
        "copilot-cli",
        "opencode",
        "amp",
        "aider",
        "vscode",
        "zed",
        "t3",
    ] {
        assert!(
            out.lines().any(|l| l.starts_with(&format!("{agent} "))),
            "{agent}: {out}"
        );
    }
    let row = |agent: &str| {
        out.lines()
            .find(|l| l.starts_with(&format!("{agent} ")))
            .unwrap()
            .to_string()
    };
    assert!(row("cursor").contains(" yes "), "{out}");
    assert!(row("cursor").contains("~/.cursor/mcp.json"), "{out}");
    assert!(row("zed").contains(" no "), "{out}");
    assert!(row("opencode").contains("(has Knode)"), "{out}");
    assert!(row("cline").contains("not installed"), "{out}");
    // Listing starts nothing and changes nothing.
    assert!(!sb.knode_home().exists());
    assert!(!sb.home().join(".cursor/mcp.json").exists());

    let err = sb.fails(&["connect"]);
    assert!(err.contains("<AGENT>"), "{err}");
}

#[test]
fn list_json_says_which_agents_are_here_and_connected() {
    let sb = Sandbox::new();
    fs::create_dir_all(sb.home().join(".cursor")).unwrap();
    write(
        &sb.path("config/opencode/opencode.json"),
        r#"{"mcp": {"knode": {"type": "local", "command": ["/bin/knode", "mcp", "--agent", "opencode"]}}}"#,
    );
    write(
        &sb.path("codex/config.toml"),
        "[mcp_servers.knode]\ncommand = \"/bin/knode\"\nargs = [\"mcp\", \"--agent\", \"codex\"]\n",
    );
    // Set up before agent keys: Knode is there, but not as the agent.
    write(
        &sb.path("claude/.claude.json"),
        r#"{"mcpServers": {"knode": {"command": "/bin/knode", "args": ["mcp"]}}}"#,
    );
    let out: Value = serde_json::from_str(&sb.ok(&["connect", "--list", "--json"])).unwrap();
    let agents = out["agents"].as_array().unwrap();
    let order: Vec<&str> = agents
        .iter()
        .map(|a| a["agent"].as_str().unwrap())
        .collect();
    assert_eq!(&order[..2], ["claude-code", "codex"]);
    assert_eq!(order.len(), 15);
    let row = |agent: &str| agents.iter().find(|a| a["agent"] == agent).unwrap().clone();
    assert_eq!(row("cursor")["detected"], true);
    assert_eq!(row("cursor")["connected"], false);
    assert_eq!(row("cursor")["title"], "Cursor");
    assert_eq!(row("opencode")["connected"], true);
    assert_eq!(row("codex")["connected"], true);
    assert_eq!(row("claude-code")["detected"], false);
    assert_eq!(row("claude-code")["connected"], false);
    assert_eq!(row("gemini")["name"], "gemini-cli");
    assert_eq!(row("zed")["detected"], false);
    assert_eq!(row("aider")["can_connect"], false);
    assert_eq!(row("cursor")["can_connect"], true);
    assert_eq!(row("cursor")["taken_away"], Value::Null);
    // Listing starts nothing and changes nothing.
    assert!(!sb.knode_home().exists());
    assert!(!sb.home().join(".cursor/mcp.json").exists());

    let err = sb.fails(&["connect", "--json"]);
    assert!(err.contains("--list"), "{err}");
}

#[test]
fn project_instructions_preview_is_read_only_and_connect_installs_the_block() {
    let sb = Sandbox::new();
    sb.ok(&["init", "work"]);
    let project = sb.path("project");
    fs::create_dir(&project).unwrap();
    let file = project.join("AGENTS.md");
    fs::write(&file, "# Rules\nRun the project tests.\n").unwrap();
    let project = project.to_str().unwrap();
    let out = sb.ok(&["connect", "codex", "--instructions", project, "--print"]);
    assert!(out.contains("Preview only"));
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        "# Rules\nRun the project tests.\n"
    );
    assert!(!sb.path("codex/config.toml").exists());
    sb.ok(&["connect", "codex", "--instructions", project]);
    let installed = fs::read_to_string(&file).unwrap();
    assert!(installed.starts_with("# Rules\nRun the project tests.\n"));
    assert!(installed.contains("<!-- knode:workflow:start -->"));
    assert!(sb.path("codex/config.toml").exists());
    assert_eq!(
        fs::read_to_string(file.with_file_name("AGENTS.md.knode-backup.0")).unwrap(),
        "# Rules\nRun the project tests.\n"
    );
}

#[test]
fn unsupported_instruction_adapter_is_rejected_before_connection_changes() {
    let sb = Sandbox::new();
    let project = sb.path("project");
    fs::create_dir(&project).unwrap();
    let out = sb.fails(&[
        "connect",
        "cursor",
        "--instructions",
        project.to_str().unwrap(),
        "--print",
    ]);
    assert!(out.contains("codex and claude-code only"));
    assert!(!sb.home().join(".cursor/mcp.json").exists());
}

#[test]
fn overlapping_project_folders_are_shown_with_their_spaces() {
    let sb = Sandbox::new();
    sb.ok(&["init", "work"]);
    sb.ok(&["init", "personal"]);
    let site = sb.home().join("code/site");
    let docs = site.join("docs");
    fs::create_dir_all(&docs).unwrap();
    let (site, docs) = (site.to_str().unwrap(), docs.to_str().unwrap());
    sb.ok(&["--space", "work", "folders", "add", site]);

    // Before adding a folder, what it would overlap; nothing is added.
    let adding = |space: &str, folder: &str| -> Value {
        let args = ["--space", space, "folders", "overlaps", "--adding", folder];
        serde_json::from_str(&sb.ok(&[&args[..], &["--json"]].concat())).unwrap()
    };
    let same = adding("personal", site);
    assert_eq!(same[0]["kind"], "same", "{same}");
    assert_eq!(same[0]["inner"]["space_name"], "work");
    let nested = adding("personal", docs);
    assert_eq!(nested[0]["kind"], "nested", "{nested}");
    assert_eq!(nested[0]["outer"]["space_name"], "work");
    assert_eq!(adding("work", site), serde_json::json!([]));
    // And without capturing its conversations.
    let args = [
        "--space", "personal", "folders", "overlaps", "--adding", site,
    ];
    let both = sb.ok(&args);
    assert!(both.contains("captured into both"), "{both}");
    let one = sb.ok(&[&args[..], &["--no-capture"]].concat());
    assert!(one.contains("captured into \"work\" only"), "{one}");
    let listed = sb.ok(&["--space", "personal", "folders", "list"]);
    assert!(!listed.contains("code/site"), "{listed}");

    let out = sb.run(&["--space", "personal", "folders", "add", docs]);
    assert!(out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains(
            "~/code/site/docs (project \"docs\", \"personal\") is inside ~/code/site \
             (project \"site\", \"work\")"
        ),
        "{err}"
    );
    let out = sb.run(&["--space", "personal", "folders", "add", site]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("captured into both"), "{err}");

    let all: Value = serde_json::from_str(&sb.ok(&["folders", "overlaps", "--json"])).unwrap();
    let kinds: Vec<&str> = all
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o["kind"].as_str().unwrap())
        .collect();
    assert_eq!(kinds, ["nested", "same", "nested"], "{all}");
    assert_eq!(all[0]["inner"]["space_name"], "personal");
    assert!(
        sb.ok(&["folders", "overlaps"])
            .contains("captured into both")
    );

    // Listing a space warns about its own overlaps only.
    let out = sb.run(&["--space", "work", "folders", "list"]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("captured into both"), "{err}");
    assert!(!err.contains("both in \"personal\""), "{err}");
}

#[test]
fn check_says_whether_an_agent_reaches_the_space_of_a_project() {
    let sb = Sandbox::new();
    sb.ok(&["init", "work"]);
    sb.ok(&["init", "personal"]);
    let project = sb.home().join("code/site");
    fs::create_dir_all(&project).unwrap();
    let project = project.to_str().unwrap();
    sb.ok(&["--space", "personal", "folders", "add", project]);
    let check = |extra: &[&str]| -> Value {
        let mut args = vec!["connect", "gemini", "--check", "--json"];
        args.extend_from_slice(extra);
        serde_json::from_str(&sb.ok(&args)).unwrap()
    };
    let codes = |report: &Value| -> Vec<String> {
        report["problems"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p["code"].as_str().unwrap().to_string())
            .collect()
    };
    let settings = sb.home().join(".gemini/settings.json");

    // Disconnected: nothing in its settings, and the check writes nothing.
    let report = check(&["--project", project]);
    assert_eq!(codes(&report), ["not_connected"]);
    assert_eq!(report["intended"]["name"], "personal");
    assert_eq!(report["intended"]["from"], "project");
    assert!(!settings.exists());
    let err = sb.fails(&["connect", "gemini", "--check", "--project", project]);
    assert!(err.contains("not in the settings"), "{err}");

    // Connected to the default space (work): the project's space is another one.
    sb.ok(&["connect", "gemini"]);
    let report = check(&["--project", project]);
    assert_eq!(codes(&report), ["wrong_space"], "{report}");
    assert_eq!(report["settings"][0]["follows_default"], true);
    assert_eq!(report["settings"][0]["space"]["name"], "work");
    assert_eq!(report["access"], "write");
    // Without a project, the default space is the one meant.
    assert_eq!(check(&[])["ok"], true);

    // Pointed at the project's space: it already has access elsewhere, so connecting does not
    // give it any there, and the check gives none either.
    let before = sb.ok(&["agents", "list"]);
    sb.ok(&["--space", "personal", "connect", "gemini"]);
    let report = check(&["--project", project]);
    assert_eq!(codes(&report), ["no_access"], "{report}");
    assert_eq!(report["access"], "none");
    // --space named the space: its path is what the settings pin.
    assert_eq!(report["settings"][0]["space"]["name"], "personal");
    assert_eq!(report["settings"][0]["follows_default"], false);
    assert_eq!(sb.ok(&["agents", "list"]), before);

    // Only the person grants it.
    sb.ok(&["agents", "grant", "gemini", "personal", "read"]);
    let report = check(&["--project", project]);
    assert_eq!(report["ok"], true, "{report}");
    assert!(report["notes"][0].as_str().unwrap().contains("only read"));
    let out = sb.ok(&["connect", "gemini", "--check", "--project", project]);
    assert!(out.contains("OK: gemini-cli reaches"), "{out}");
}

#[test]
fn the_default_space_is_never_fixed_and_only_naming_it_unfixes_an_agent() {
    let sb = Sandbox::new();
    sb.ok(&["init", "work"]);
    sb.ok(&["init", "personal"]);
    let settings = sb.home().join(".gemini/settings.json");
    let space_arg = || -> Option<String> {
        let args = read_json(&settings)["mcpServers"]["knode"]["args"].clone();
        let args: Vec<String> = serde_json::from_value(args).unwrap();
        args.windows(2)
            .find(|w| w[0] == "--space")
            .map(|w| w[1].clone())
    };

    // Naming the default space does not fix the agent to it.
    let out = sb.ok(&["--space", "work", "connect", "gemini"]);
    assert!(out.contains("is the default space"), "{out}");
    assert_eq!(space_arg(), None);

    // Another space is fixed on purpose.
    sb.ok(&["--space", "personal", "connect", "gemini"]);
    let fixed = space_arg().expect("fixed to personal");
    assert!(fixed.ends_with("personal.knode"), "{fixed}");
    let report: Value =
        serde_json::from_str(&sb.ok(&["connect", "gemini", "--check", "--json"])).unwrap();
    let problem = report["problems"][0]["message"].as_str().unwrap();
    assert!(problem.contains("--space <default space>"), "{report}");

    // Connecting again, as for a new key, keeps it, and says how to remove it.
    let out = sb.ok(&["connect", "gemini"]);
    assert!(out.contains("stays fixed to"), "{out}");
    assert_eq!(space_arg().as_deref(), Some(fixed.as_str()));

    // Naming the default space removes it.
    let preview = sb.ok(&["--space", "work", "connect", "gemini", "--print"]);
    assert!(
        preview.contains("would follow the default space"),
        "{preview}"
    );
    assert_eq!(space_arg().as_deref(), Some(fixed.as_str()));
    let out = sb.ok(&["--space", "work", "connect", "gemini"]);
    assert!(out.contains("is fixed to"), "{out}");
    assert_eq!(space_arg(), None);
    assert!(sb.ok(&["connect", "gemini"]).contains("already in"));
}

#[test]
fn an_agent_without_a_space_saves_to_the_project_folder_it_may_write_to() {
    let sb = Sandbox::new();
    sb.ok(&["init", "work"]);
    sb.ok(&["init", "personal"]);
    let project = sb.home().join("code/site");
    fs::create_dir_all(&project).unwrap();
    let project = project.to_str().unwrap();
    sb.ok(&["--space", "personal", "folders", "add", project]);
    sb.ok(&["connect", "gemini"]);
    let check = || -> Value {
        serde_json::from_str(&sb.ok(&[
            "connect",
            "gemini",
            "--check",
            "--json",
            "--project",
            project,
        ]))
        .unwrap()
    };

    // It may not write to the project's space: it saves to the default one there.
    let report = check();
    assert_eq!(report["problems"][0]["code"], "wrong_space", "{report}");
    let message = report["problems"][0]["message"].as_str().unwrap();
    assert!(message.contains("agents grant gemini-cli"), "{message}");

    // Once it may, it saves there without being fixed to it.
    sb.ok(&["agents", "grant", "gemini", "personal", "write"]);
    let report = check();
    assert_eq!(report["ok"], true, "{report}");
    assert_eq!(report["access"], "write");
    assert!(
        report["notes"][0]
            .as_str()
            .unwrap()
            .contains("no space in its settings"),
        "{report}"
    );
}
