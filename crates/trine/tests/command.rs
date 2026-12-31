//! How the command and the MCP server behave towards any engine, with a fake one.
mod common;
use common::{Folder, Mcp, fake, in_terminal, said, trine};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{fs, io::Write, os::unix::fs::PermissionsExt, path::PathBuf, process::Command, thread};

fn change(state: &str) -> Value {
    json!({
        "reply": "change", "id": 7, "app": "notes", "title": "Restart notes", "link": "http://localhost:7474/changes/7", "by": {"is": "agent", "name": "claude"},
        "action": {"do": "restart", "app": "notes"}, "reason": "It hangs",
        "preview": {"effects": ["Restarts notes."], "needs_approval": [], "undoable": false, "asks": {}},
        "before": null, "state": state, "steps": [{"at": 100, "text": "Stopped"}],
        "created": 90, "finished": null, "undoes": null, "undone_by": null, "can_undo": false, "allows": null, "children": [],
    })
}
fn engine(answer: impl Fn(Value) -> Value + Send + 'static) -> (Folder, PathBuf) {
    let folder = Folder::new();
    let socket = folder.0.join("engine.sock");
    fake(&socket, answer);
    (folder, socket)
}

#[test]
fn the_exit_code_tells_how_a_change_ended() {
    for (state, code, says) in [
        ("done", 0, "Done."),
        ("waiting", 3, "trine wait 7"),
        ("rolled_back", 4, "trine logs notes"),
        ("failed", 4, "needs a look"),
        ("rejected", 4, "Turned down"),
    ] {
        let (_folder, socket) = engine(move |ask| match ask["request"]["op"].as_str().unwrap() {
            "propose" if state != "waiting" => change("running"),
            "propose" => change(state),
            "news" => json!({"reply": "news", "since": 2}),
            "change" => change(state),
            _ => json!({"reply": "error", "code": "not_found", "message": "No."}),
        });
        let restart = ["restart", "notes", "--why", "It hangs"];
        let (exit, out, _) = said(trine(&socket, "t").args(restart).output().unwrap());
        assert_eq!(exit, code, "{state}");
        assert!(out.contains(says), "{state}: {out}");
        assert_eq!(out.matches("+10s Stopped").count(), 1, "{out}");
    }
}
#[test]
fn json_is_the_reply_as_it_is_and_nothing_else() {
    let (_folder, socket) = engine(|ask| {
        assert_eq!(ask["token"], "t");
        match ask["request"]["op"].as_str().unwrap() {
            "propose" => change("rolled_back"),
            _ => json!({"reply": "error", "code": "not_found", "message": "There is no app x."}),
        }
    });
    let run = |args: &[&str]| said(trine(&socket, "t").args(args).output().unwrap());
    let (exit, out, _) = run(&["stop", "notes", "--why", "Asked", "--json"]);
    assert_eq!(exit, 4);
    assert_eq!(
        serde_json::from_str::<Value>(&out).unwrap(),
        change("rolled_back")
    );
    let (exit, out, err) = run(&["app", "x", "--json"]);
    assert_eq!((exit, err.as_str()), (1, ""));
    assert_eq!(
        serde_json::from_str::<Value>(&out).unwrap()["message"],
        "There is no app x."
    );
    let (exit, out, err) = run(&["app", "x"]);
    assert_eq!(
        (exit, out.as_str(), err.as_str()),
        (1, "", "There is no app x.\n")
    );
}
#[test]
fn nothing_is_sent_when_it_was_typed_wrong() {
    let folder = Folder::new();
    let socket = folder.0.join("nobody-listens");
    for (args, says) in [
        (&["restart", "notes"][..], "`why` is missing"),
        (&["wait", "last"], "the number of a change"),
        (&["frob"], "no command"),
        (
            &["set-secret", "notes", "key", "value", "--why", "x"],
            "one word too many",
        ),
        (&["agents", "add"], "one word too many"),
        (&["apply", "missing.toml", "--why", "x"], "Can't read"),
    ] {
        let (exit, out, err) = said(trine(&socket, "t").args(args).output().unwrap());
        assert_eq!((exit, out.as_str()), (2, ""), "{args:?}");
        assert!(err.contains(says), "{args:?}: {err}");
    }
    let (exit, _, err) = said(trine(&socket, "t").arg("status").output().unwrap());
    assert!(exit == 1 && err.contains("Is it running"), "{err}");
}
#[test]
fn owner_commands_refuse_without_a_terminal() {
    let (_folder, socket) = engine(|ask| panic!("asked for {ask}"));
    for args in [
        &["approve", "7"][..],
        &["reject", "7", "--owner"],
        &["pair", "me", "--owner"],
        &["test-wake"],
        &["set-up"],
    ] {
        let (exit, _, err) = said(trine(&socket, "t").args(args).output().unwrap());
        assert_eq!(exit, 1);
        assert!(err.contains("Only the owner"), "{err}");
    }
}
#[test]
fn the_owner_approves_with_a_password_and_types_what_is_asked() {
    let (_folder, socket) = engine(|ask| {
        let request = &ask["request"];
        match request["op"].as_str().unwrap() {
            "sign_in" if request["password"] == "correct horse" => {
                json!({"reply": "token", "token": "owner"})
            }
            "sign_in" => json!({"reply": "error", "code": "sign_in", "message": "Wrong password."}),
            "sign_out" => json!({"reply": "done"}),
            _ if ask["token"] != "owner" => panic!("{ask}"),
            "approve" => {
                assert_eq!(request["secrets"], json!({"mail": "s3cret"}));
                change("done")
            }
            "change" => {
                let mut waiting = change("waiting");
                waiting["preview"]["asks"] = json!({"mail": "Password of the mail account"});
                waiting
            }
            _ => json!({"reply": "error", "code": "not_found", "message": "No."}),
        }
    });
    let approve = |answers: &[(&str, &str)]| {
        let mut command = trine(&socket, "agent");
        command.args(["approve", "7"]);
        in_terminal(command, answers)
    };
    let (exit, screen) = approve(&[
        ("password: ", "correct horse"),
        ("Go ahead? [y/N] ", "y"),
        ("mail account: ", "s3cret"),
    ]);
    assert_eq!(exit, 0, "{screen}");
    assert!(screen.contains("Restarts notes.") && screen.contains("Done."));
    assert!(!screen.contains("correct horse") && !screen.contains("s3cret"));
    let (exit, screen) = approve(&[("password: ", "correct horse"), ("[y/N] ", "")]);
    assert!(exit == 1 && screen.contains("still waits"), "{screen}");
    let (exit, screen) = approve(&[("password: ", "guess")]);
    assert!(exit == 1 && screen.contains("Wrong password."), "{screen}");
    assert!(!screen.contains("connect-agents"), "{screen}");
}
#[test]
fn whoever_isnt_let_in_learns_how() {
    let (folder, socket) = engine(|ask| {
        assert_eq!(
            (&ask["token"], &ask["agent"]),
            (&json!(""), &json!("shell"))
        );
        json!({"reply": "error", "code": "sign_in", "message": "Who?"})
    });
    let run = |change: &dyn Fn(&mut Command)| {
        let mut command = trine(&socket, "");
        command
            .arg("status")
            .env_remove("CLAUDECODE")
            .env_remove("AI_AGENT");
        change(&mut command);
        let (exit, _, err) = said(command.output().unwrap());
        assert_eq!(exit, 1);
        err
    };
    let err = run(&|_| {});
    assert!(err.contains("trine connect-agents"), "{err}");

    // On another computer.
    let away = |c: &mut Command| {
        c.env_remove("TRINE_SOCKET");
    };
    let err = run(&away);
    assert!(
        err.contains("isn't paired") && err.contains("trine join CODE"),
        "{err}"
    );
    let short = "a1".repeat(30);
    let err = run(&|c| {
        away(c);
        c.env("TRINE_KEY", &short);
    });
    assert!(err.contains("TRINE_KEY isn't the whole key"), "{err}");
    fs::create_dir_all(folder.0.join(".config/trine")).unwrap();
    let file = folder.write(".config/trine/key", &short);
    fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
    let err = run(&away);
    assert!(err.contains(&file) && err.contains("chmod 600"), "{err}");
}

#[test]
fn mcp_speaks_with_old_and_new_clients() {
    let (_folder, socket) = engine(|_| json!({"reply": "done"}));
    let mut mcp = Mcp::start(trine(&socket, "t"), &[]);
    for (wanted, given) in [("2025-06-18", "2025-06-18"), ("1999-01-01", "2025-11-25")] {
        let hello = mcp.ask("initialize", json!({"protocolVersion": wanted}));
        assert_eq!(hello["result"]["protocolVersion"], given);
        assert_eq!(hello["result"]["serverInfo"]["name"], "trine");
        assert!(hello["result"]["capabilities"]["resources"].is_object());
    }
    mcp.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
    let old = mcp.ask("tools/list", json!({}));
    assert!(old["result"].get("resultType").is_none());
    let tools = old["result"]["tools"].as_array().unwrap();
    let preview = tools.iter().find(|t| t["name"] == "preview").unwrap();
    assert_eq!(preview["annotations"]["readOnlyHint"], true);
    assert_eq!(preview["annotations"]["openWorldHint"], false);
    for name in ["github_project", "check_image"] {
        let tool = tools.iter().find(|t| t["name"] == name).unwrap();
        assert_eq!(tool["annotations"]["readOnlyHint"], true);
        assert_eq!(tool["annotations"]["openWorldHint"], true);
    }
    let fields = &preview["inputSchema"]["properties"];
    assert!(fields.get("why").is_none());
    let actions = fields["do"]["enum"].as_array().unwrap();
    for tool in tools {
        let takes = tool["inputSchema"]["properties"].as_object().unwrap();
        if !tool["inputSchema"]["required"]
            .as_array()
            .unwrap()
            .contains(&json!("why"))
        {
            continue;
        }
        if tool["name"] == "plan_rollback" {
            assert!(takes.contains_key("id"));
            continue;
        }
        assert!(actions.contains(&tool["name"]));
        for guard in ["request_id", "expected_revision"] {
            assert!(takes.contains_key(guard));
            assert!(fields.get(guard).is_none());
        }
        for (name, field) in takes.iter().filter(|(name, _)| {
            !matches!(name.as_str(), "why" | "request_id" | "expected_revision")
        }) {
            assert_eq!(fields[name]["type"], field["type"], "{name}");
        }
    }

    let meta = |version| json!({"_meta": {"io.modelcontextprotocol/protocolVersion": version}});
    let found = mcp.ask("server/discover", meta("2026-07-28"));
    assert_eq!(found["result"]["supportedVersions"], json!(["2026-07-28"]));
    let new = mcp.ask("tools/list", meta("2026-07-28"));
    assert_eq!(new["result"]["resultType"], "complete");
    assert_eq!(new["result"]["tools"], old["result"]["tools"]);
    let refused = mcp.ask("tools/list", meta("2030-01-01"));
    assert_eq!(refused["error"]["code"], -32022);
    mcp.end();
}
#[test]
fn mcp_keeps_large_inventory_text_and_data_in_one_reply() {
    let apps: Value = (0..1024)
        .map(|n| {
            let name = format!("app-{n}");
            let details = json!({
                "revision": n,
                "disk": {"used_mib": n, "total_mib": 2048},
                "images": ["abcdef".repeat(100)],
                "note": "Quoted \"value\"\nSecond line 雪",
                "log_mib": null,
            });
            (name, details)
        })
        .collect();
    let report = json!({"apps": apps, "available_mib": u64::MAX});
    let pretty = serde_json::to_string_pretty(&report).unwrap();
    let engine_reply = json!({"reply": "report", "data": report});
    let (_folder, socket) = engine(move |ask| {
        assert_eq!(ask["request"]["op"], "readiness");
        engine_reply.clone()
    });
    let mut mcp = Mcp::start(trine(&socket, "t"), &[]);
    for modern in [false, true] {
        let mut params = json!({"name":"readiness","arguments":{}});
        if modern {
            params["_meta"] = json!({"io.modelcontextprotocol/protocolVersion":"2026-07-28"});
        }
        let answer = mcp.ask("tools/call", params);
        let result = &answer["result"];
        assert_eq!(answer["jsonrpc"], "2.0");
        assert_eq!(result["isError"], false);
        assert_eq!(result["content"][0]["type"], "text");
        assert!(result["content"][0]["text"] == pretty);
        assert!(result["structuredContent"] == report);
        assert_eq!(result.get("resultType").is_some(), modern);
        assert_eq!(result.get("_meta").is_some(), modern);
        assert!(result.get("ttlMs").is_none());
    }
    assert_eq!(mcp.ask("ping", json!({}))["result"], json!({}));
    mcp.end();
}

#[test]
fn mcp_brings_the_skill_along() {
    let (_folder, socket) = engine(|_| json!({"reply": "done"}));
    let mut mcp = Mcp::start(trine(&socket, "t"), &[]);
    let mut ask = |method, uri: &Value| {
        let version = json!({"io.modelcontextprotocol/protocolVersion": "2026-07-28"});
        mcp.ask(method, json!({"_meta": version, "uri": uri}))
    };
    let listed = ask("skills/list", &Value::Null)["result"]["skills"][0].clone();
    let about = &listed["frontmatter"];
    assert_eq!(about["name"], "trine");
    let description = about["description"].as_str().unwrap();
    assert!(description.contains("GitHub link"));
    assert!(description.ends_with("undo a change."));
    assert_eq!(ask("skills/get", &listed["uri"])["result"]["skill"], listed);
    // A client refuses a file that isn't as described.
    for file in listed["resources"].as_array().unwrap() {
        let read = ask("resources/read", &file["uri"]);
        let text = read["result"]["contents"][0]["text"].as_str().unwrap();
        assert_eq!(file["size"], text.len());
        let digest = Sha256::digest(text);
        let digest: String = digest.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(file["digest"], format!("sha256:{digest}"));
    }
    for method in ["skills/get", "resources/read"] {
        let other = ask(method, &"skill://trine/../SKILL.md".into());
        assert_eq!(other["error"]["code"], -32602);
    }
    mcp.end();
}
#[test]
fn mcp_mistakes_are_told_so_that_a_model_can_correct_them() {
    let (_folder, socket) = engine(|ask| match ask["request"]["op"].as_str().unwrap() {
        "propose" => change("waiting"),
        _ => json!({"reply": "error", "code": "not_found", "message": "There is no app x."}),
    });
    let mut mcp = Mcp::start(trine(&socket, "t"), &[]);
    let (error, text, data) = mcp.call("app", json!({"app": "x"}));
    assert!(error && text == "There is no app x.");
    assert_eq!(data["code"], "not_found");
    let (error, text, _) = mcp.call("stop", json!({"app": "x"}));
    assert!(error && text == "`why` is missing.");
    // It may have meant something by it.
    let pretend = json!({"app": "x", "why": "Asked", "dry_run": true});
    let (error, text, _) = mcp.call("stop", pretend);
    assert!(error && text == "`stop` takes no `dry_run`.");
    let (error, text, data) = mcp.call("stop", json!({"app": "x", "why": "Asked"}));
    assert!(!error && text.contains("`wait` with id 7"), "{text}");
    assert_eq!(data["state"], "waiting");
    let unknown = mcp.ask("tools/call", json!({"name": "reveal", "arguments": {}}));
    assert_eq!(unknown["error"]["code"], -32602);
    let unknown = mcp.ask("prompts/list", json!({}));
    assert_eq!(unknown["error"]["code"], -32601);
    let bad = mcp.ask("tools/call", json!({"name": "status", "arguments": []}));
    assert_eq!(bad["error"]["code"], -32602);
    mcp.end();
}

#[test]
fn only_an_agent_that_asks_its_user_can_approve() {
    let (_folder, socket) = engine(|ask| {
        let request = &ask["request"];
        match request["op"].as_str().unwrap() {
            "propose" => {
                let mut waiting = change("waiting");
                waiting["allows"] = "Trine change 7: stop x.".into();
                waiting["preview"]["review"] = json!({
                    "risk_tier":"t1", "digest":"abc", "reasons":["Stop the app."],
                    "private":false, "requires_totp":false
                });
                waiting
            }
            "approve" => {
                assert_eq!(request["id"], 7);
                assert_eq!(request["allows"], "Trine change 7: stop x.");
                assert_eq!(request["digest"], "abc");
                let mut done = change("done");
                done["told"] = json!({
                    "text": "hunter2", "qr": ["0110"],
                    "steps": [{"about": "Open this.", "copy": "https://phone.example/#pair=hunter2"}],
                });
                done
            }
            _ => json!({"reply": "error", "code": "not_found", "message": "No."}),
        }
    });
    let stop = json!({"app": "x", "why": "Asked"});
    let mut mcp = Mcp::start(trine(&socket, "t"), &["--approve"]);
    let (_, text, data) = mcp.call("stop", stop.clone());
    assert!(text.contains("`approve` with id 7"), "{text}");
    assert!(text.contains("\nTrine change 7: stop x.\n"), "{text}");
    // Claude Code shows its model only this.
    assert!(
        data["next"]
            .as_str()
            .unwrap()
            .contains("`approve` with id 7")
    );
    let all = mcp.ask("tools/list", json!({}));
    let tools = all["result"]["tools"].as_array().unwrap();
    let approve = tools.iter().find(|t| t["name"] == "approve").unwrap();
    // Codex asks because of this.
    assert_eq!(approve["annotations"]["destructiveHint"], true);
    let allows = "Trine change 7: stop x.";
    // Some models send numbers as text.
    let args = json!({"id": "7", "allows": allows, "digest": "abc"});
    let (error, text, data) = mcp.call("approve", args);
    assert!(!error && data["state"] == "done");
    assert!(!text.contains("hunter2"));
    assert!(!data.to_string().contains("hunter2") && !data.to_string().contains("0110"));
    let (_, text, _) = mcp.call("guide", json!({"topic": "overview"}));
    assert!(text.contains(include_str!("../../../skill/trine/SKILL.md")));
    let (_, text, _) = mcp.call("guide", json!({"topic": "app_files"}));
    assert!(text.contains("[services."), "{text}");
    assert!(mcp.call("guide", json!({"topic": "x"})).0);
    mcp.end();
    let run = |args: &[&str]| said(trine(&socket, "t").args(args).output().unwrap());
    let (exit, out, _) = run(&["restart", "notes", "--why", "It hangs"]);
    assert!(exit == 3 && !out.contains("trine approve"), "{out}");

    let mut mcp = Mcp::start(trine(&socket, "t"), &[]);
    let (_, text, _) = mcp.call("stop", stop);
    assert!(!text.contains("`approve`"), "{text}");
    let all = mcp.ask("tools/list", json!({}));
    assert!(!all.to_string().contains("\"approve\""));
    let unknown = mcp.ask("tools/call", json!({"name": "approve", "arguments": {}}));
    assert_eq!(unknown["error"]["code"], -32602);
    mcp.end();
}
#[test]
fn connecting_agents_asks_once_and_uses_their_own_commands() {
    let known = std::sync::Mutex::new(false);
    let (folder, socket) = engine(move |ask| {
        let mut known = known.lock().unwrap();
        match ask["request"]["op"].as_str().unwrap() {
            "status" if !*known => json!({"reply": "error", "code": "sign_in", "message": "Who?"}),
            "sign_in" => json!({"reply": "token", "token": "owner"}),
            "owner_factor" => json!({"reply":"report","data":{"enabled":false}}),
            "let_in" => {
                assert_eq!(ask["token"], "owner");
                *known = true;
                json!({"reply": "done"})
            }
            _ => json!({"reply": "done"}),
        }
    });
    let bin = folder.0.join(".local/bin");
    fs::create_dir_all(&bin).unwrap();
    let program = |name: &str, text: &str| {
        let path = bin.join(name);
        fs::write(&path, format!("#!/bin/sh\n{text}\n")).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    };
    let log = folder.0.join("log");
    let note = format!("echo \"$(basename $0) $*\" >> {}", log.display());
    program("claude", &note);
    program("codex", &note);
    program("grok", &note);
    let connect = |args: &[&str]| {
        let mut command = trine(&socket, "");
        command.arg("connect-agents").args(args);
        command.env("PATH", "/usr/bin:/bin");
        command
    };
    // An agent can't let itself in.
    let (exit, _, err) = said(connect(&["claude"]).output().unwrap());
    assert!(exit == 1 && err.contains("only the owner"), "{err}");
    assert!(!log.exists());
    let (exit, screen) = in_terminal(connect(&[]), &[("[Y/n] ", ""), ("password: ", "x")]);
    assert_eq!(exit, 0, "{screen}");
    assert!(
        screen.contains("Found Claude Code, Codex, Grok Build."),
        "{screen}"
    );
    let server = format!(
        "-- env TRINE_SOCKET={} {} mcp --as",
        socket.display(),
        env!("CARGO_BIN_EXE_trine")
    );
    let grok = [
        "TRINE_KEY",
        "XDG_CONFIG_HOME",
        "HTTPS_PROXY",
        "https_proxy",
        "HTTP_PROXY",
        "http_proxy",
        "NO_PROXY",
        "no_proxy",
    ]
    .map(|name| format!("-e {name}=${{{name}:-}}"))
    .join(" ");
    assert_eq!(
        fs::read_to_string(&log).unwrap(),
        format!(
            "claude mcp remove --scope user trine\nclaude mcp add --scope user trine {server} claude --approve\ncodex mcp add trine {server} codex --approve\ngrok mcp add --scope user trine {grok} {server} grok\n"
        )
    );
    // These run any tool without a question, so a file of Trine's has them ask.
    program("opencode", "exit 1");
    program("pi", "exit 1");
    for (agent, file) in [
        ("opencode", ".config/opencode/plugin/trine.js"),
        ("pi", ".pi/agent/extensions/trine.js"),
    ] {
        let mut connect = connect(&[agent]);
        connect.env_remove("XDG_CONFIG_HOME");
        let (exit, _, err) = said(connect.output().unwrap());
        assert_eq!(exit, 0, "{err}");
        let text = fs::read_to_string(folder.0.join(file)).unwrap();
        let command = format!("\"mcp\",\"--as\",\"{agent}\",\"--approve\"]");
        assert!(text.contains(&command), "{text}");
        assert!(text.contains("trine_approve") || text.contains("mcp__trine__approve"));
    }
    fs::remove_file(bin.join("pi")).unwrap();
    // Now it is let in, so this needs no owner. One that fails doesn't stop the others.
    program("claude", "echo broken >&2; exit 1");
    let (exit, out, err) = said(connect(&["claude", "codex"]).output().unwrap());
    assert!(exit == 1 && out.contains("Codex: connected."), "{out}");
    assert!(err.contains("Claude Code: couldn't") && err.contains("broken"));
    let (exit, _, err) = said(connect(&["pi"]).output().unwrap());
    assert!(exit == 1 && err.contains("Pi isn't here"), "{err}");
    assert_eq!(said(connect(&["vim"]).output().unwrap()).0, 2);
}
#[test]
fn connecting_without_a_known_agent_still_lets_this_user_in() {
    let known = std::sync::Mutex::new(false);
    let (folder, socket) = engine(move |ask| {
        let mut known = known.lock().unwrap();
        match ask["request"]["op"].as_str().unwrap() {
            "status" if !*known => json!({"reply": "error", "code": "sign_in", "message": "Who?"}),
            "sign_in" => json!({"reply": "token", "token": "owner"}),
            "owner_factor" => json!({"reply":"report","data":{"enabled":false}}),
            "let_in" => {
                assert_eq!(ask["token"], "owner");
                *known = true;
                json!({"reply": "done"})
            }
            "status" => json!({"reply": "done"}),
            _ => json!({"reply": "done"}),
        }
    });
    let mut command = trine(&socket, "");
    command.arg("connect-agents").env("PATH", "/usr/bin:/bin");
    let (exit, _, err) = said(command.output().unwrap());
    assert!(exit == 1 && err.contains("only the owner"), "{err}");
    let mut command = trine(&socket, "");
    command.arg("connect-agents").env("PATH", "/usr/bin:/bin");
    let (exit, screen) = in_terminal(command, &[("password: ", "x")]);
    assert_eq!(exit, 0, "{screen}");
    assert!(screen.contains("This user may use Trine."), "{screen}");
    assert!(screen.contains("trine mcp --as NAME"), "{screen}");
    let mut again = trine(&socket, "");
    again.arg("connect-agents").env("PATH", "/usr/bin:/bin");
    let (exit, out, err) = said(again.output().unwrap());
    assert_eq!(exit, 0, "{out}{err}");
    assert!(out.contains("This user may use Trine."), "{out}");
    let _ = folder;
}
#[test]
fn doctor_looks_without_rights_and_without_a_token() {
    let folder = Folder::new();
    let socket = folder.0.join("nobody-listens");
    let (_, out, err) = said(
        trine(&socket, "")
            .env("TRINE_DATA_DIR", &folder.0)
            .env_remove("TRINE_CONFIG")
            .env_remove("TRINE_RUN_DIR")
            .args(["doctor", "--json"])
            .output()
            .unwrap(),
    );
    assert_eq!(err, "");
    let checks = serde_json::from_str::<Value>(&out).unwrap()["checks"].clone();
    let names: Vec<_> = checks
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|c| c["name"].as_str())
        .collect();
    let machine = if cfg!(target_os = "macos") {
        names.contains(&"machine")
    } else {
        names.contains(&"kvm") || names.contains(&"isolation")
    };
    assert!(machine, "{out}");
    for name in ["system", "memory", "disk", "socket", "web", "names"] {
        assert!(names.contains(&name), "{name}: {out}");
    }
    let failed_socket = checks
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "socket")
        .unwrap();
    let text = failed_socket["text"].as_str().unwrap();
    assert_eq!(failed_socket["state"], "fail");
    assert!(text.contains(socket.to_str().unwrap()), "{text}");
    if cfg!(target_os = "linux") && !trine_core::paths::systemd() {
        assert!(
            text.contains(folder.0.join("logs/engine.log").to_str().unwrap()),
            "{text}"
        );
    } else {
        assert!(
            text.contains(&trine_core::paths::log_of("engine")),
            "{text}"
        );
    }
}
#[test]
fn setup_code_leaves_a_standalone_data_folder_walkable() {
    let folder = Folder::new();
    fs::set_permissions(&folder.0, fs::Permissions::from_mode(0o755)).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_trine"))
        .args(["setup-code"])
        .env("TRINE_DATA_DIR", &folder.0)
        .env_remove("TRINE_STANDALONE")
        .env("TRINE_SOCKET", folder.0.join("engine.sock"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let mode = fs::metadata(&folder.0).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o755, "setup-code must not hide the data folder");
}
#[test]
fn the_skill_goes_where_the_agent_looks() {
    let folder = Folder::new();
    let socket = folder.0.join("nobody-listens");
    let (exit, out, _) = said(
        trine(&socket, "")
            .env_remove("CLAUDE_CONFIG_DIR")
            .args(["install-skill", "claude"])
            .output()
            .unwrap(),
    );
    assert_eq!(exit, 0, "{out}");
    let skill = folder.0.join(".claude/skills/trine");
    assert!(skill.join("SKILL.md").is_file() && skill.join("references/fixing.md").is_file());
}

/// Everything it says to this input, which then ends.
fn mcp_answers(input: &[u8]) -> Vec<Value> {
    let (_folder, socket) = engine(|_| {
        thread::sleep(std::time::Duration::from_millis(100));
        change("done")
    });
    let mut child = trine(&socket, "t")
        .arg("mcp")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.is_empty() || text.ends_with('\n'), "half a line");
    text.lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}
const PING: &str = r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#;

#[test]
fn mcp_answers_what_was_asked_before_the_input_ended() {
    let ask = |id| json!({"jsonrpc": "2.0", "id": id, "method": "tools/call", "params": {"name": "change", "arguments": {"id": 7}}});
    let asked: String = (0..30).map(|id| format!("{}\n", ask(id))).collect();
    let answers = mcp_answers(asked.as_bytes());
    assert_eq!(answers.len(), 30);
    assert!(answers.iter().all(|a| a["result"]["isError"] == false));
}
#[test]
fn mcp_answers_nonsense_and_goes_on() {
    let batch = format!("[{PING}]");
    for (nonsense, code) in [
        (&b"\xff\xfe"[..], -32700),
        (b"{", -32700),
        (batch.as_bytes(), -32600),
        (b"5", -32600),
    ] {
        let answers = mcp_answers(&[nonsense, b"\n", PING.as_bytes(), b"\n"].concat());
        assert_eq!(answers.len(), 2, "{answers:?}");
        assert_eq!(answers[0]["error"]["code"], code, "{answers:?}");
        assert_eq!(answers[1]["id"], 1);
    }
}
#[test]
fn mcp_refuses_excess_and_duplicate_requests_without_losing_the_accepted_ones() {
    let (release, gate) = std::sync::mpsc::channel();
    let (_folder, socket) = engine(move |_| {
        gate.recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        change("done")
    });
    let mut client = Mcp::start(trine(&socket, "t"), &[]);
    for id in 1..=32 {
        client.send(&json!({"jsonrpc":"2.0","id":id,"method":"tools/call",
            "params":{"name":"change","arguments":{"id":7}}}));
    }
    client.send(&json!({"jsonrpc":"2.0","id":1,"method":"ping"}));
    let duplicate = client.receive();
    assert!(duplicate["id"].is_null());
    assert_eq!(duplicate["error"]["code"], -32600);
    client.send(&json!({"jsonrpc":"2.0","id":33,"method":"ping"}));
    let busy = client.receive();
    assert_eq!(busy["id"], 33);
    assert_eq!(busy["error"]["code"], -32000);
    let mut answered = vec![];
    for _ in 1..=32 {
        release.send(()).unwrap();
        let answer = client.receive();
        assert_eq!(answer["result"]["isError"], false);
        answered.push(answer["id"].as_u64().unwrap());
    }
    answered.sort_unstable();
    assert_eq!(answered, (1..=32).collect::<Vec<_>>());
    assert_eq!(client.ask("ping", json!({}))["result"], json!({}));
    client.end();
}

#[test]
fn mcp_discards_a_whole_oversized_request_then_reads_the_next() {
    let mut input = vec![b' '; 1024 * 1024 + 1];
    input.extend_from_slice(format!("{PING}\n{PING}\n").as_bytes());
    let answers = mcp_answers(&input);
    assert_eq!(answers.len(), 2);
    assert_eq!(answers[0]["error"]["code"], -32600);
    assert_eq!(answers[1]["result"], json!({}));
}

#[test]
fn mcp_only_cancels_what_is_under_way() {
    let cancel =
        json!({"jsonrpc": "2.0", "method": "notifications/cancelled", "params": {"requestId": 1}});
    let slow = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "change", "arguments": {"id": 7}}});
    let early = format!("{cancel}\n{PING}\n");
    assert_eq!(mcp_answers(early.as_bytes()).len(), 1);
    let meanwhile = format!("{slow}\n{cancel}\n");
    assert_eq!(mcp_answers(meanwhile.as_bytes()).len(), 0);
}
