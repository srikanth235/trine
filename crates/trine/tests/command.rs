//! How the commands, and the tools of the agent that Trine woke, behave towards any engine, with a fake one.
mod common;
use common::{Folder, Woken, fake, in_terminal, said, trine};
use serde_json::{Value, json};
use std::{fs, os::unix::fs::PermissionsExt, path::PathBuf, process::Command};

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
    let mut data = serde_json::from_str::<Value>(&out).unwrap();
    // What comes next is all that is added.
    let next = data.as_object_mut().unwrap().remove("next").unwrap();
    assert!(next.as_str().unwrap().contains("trine logs notes"));
    assert_eq!(data, change("rolled_back"));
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
fn the_woken_agent_gets_every_tool_but_none_that_decides() {
    let (_folder, socket) = engine(|_| json!({"reply": "done"}));
    let mut woken = Woken::start(trine(&socket, "t"));
    for (wanted, given) in [("2025-06-18", "2025-06-18"), ("1999-01-01", "2025-11-25")] {
        let hello = woken.ask("initialize", json!({"protocolVersion": wanted}));
        assert_eq!(hello["result"]["protocolVersion"], given);
        assert_eq!(hello["result"]["serverInfo"]["name"], "trine");
    }
    woken.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
    let all = woken.ask("tools/list", json!({}));
    let tools = all["result"]["tools"].as_array().unwrap();
    let find = |name: &str| tools.iter().find(|t| t["name"] == name);
    for name in ["status", "github_project", "check_image", "guide", "wait"] {
        assert_eq!(find(name).unwrap()["annotations"]["readOnlyHint"], true);
    }
    for name in ["approve", "sign_in", "join", "connect_agents"] {
        assert!(find(name).is_none(), "{name}");
    }
    // Whatever can be done can be tried first, with the same fields.
    let fields = &find("preview").unwrap()["inputSchema"]["properties"];
    assert!(fields.get("why").is_none());
    let actions = fields["do"]["enum"].as_array().unwrap();
    for tool in tools {
        let needs = tool["inputSchema"]["required"].as_array().unwrap();
        if !needs.contains(&json!("why")) || tool["name"] == "plan_rollback" {
            continue;
        }
        assert!(actions.contains(&tool["name"]));
        let takes = tool["inputSchema"]["properties"].as_object().unwrap();
        for (name, field) in takes.iter().filter(|(name, _)| {
            !matches!(name.as_str(), "why" | "request_id" | "expected_revision")
        }) {
            assert_eq!(fields[name]["type"], field["type"], "{name}");
        }
    }
    woken.end();
}
#[test]
fn a_report_reaches_the_woken_agent_whole() {
    let apps: Value = (0..1024)
        .map(|n| {
            let details = json!({
                "revision": n,
                "images": ["abcdef".repeat(100)],
                "note": "Quoted \"value\"\nSecond line 雪",
                "log_mib": null,
            });
            (format!("app-{n}"), details)
        })
        .collect();
    let report = json!({"apps": apps, "available_mib": u64::MAX});
    let engine_reply = json!({"reply": "report", "data": report});
    let (_folder, socket) = engine(move |_| engine_reply.clone());
    let mut woken = Woken::start(trine(&socket, "t"));
    let (error, text) = woken.call("readiness", json!({}));
    assert!(!error && serde_json::from_str::<Value>(&text).unwrap() == report);
    assert_eq!(woken.ask("ping", json!({}))["result"], json!({}));
    woken.end();
}
#[test]
fn the_woken_agent_is_told_its_mistakes_and_that_nobody_is_there_to_ask() {
    let (_folder, socket) = engine(|ask| match ask["request"]["op"].as_str().unwrap() {
        "propose" => {
            let mut waiting = change("waiting");
            waiting["allows"] = "Trine change 7: stop x.".into();
            waiting
        }
        _ => json!({"reply": "error", "code": "not_found", "message": "There is no app x."}),
    });
    let mut woken = Woken::start(trine(&socket, "t"));
    let (error, text) = woken.call("app", json!({"app": "x"}));
    assert!(error && text == "There is no app x.");
    let (error, text) = woken.call("stop", json!({"app": "x"}));
    assert!(error && text == "`why` is missing.");
    // It may have meant something by it.
    let pretend = json!({"app": "x", "why": "Asked", "dry_run": true});
    let (error, text) = woken.call("stop", pretend);
    assert!(error && text == "`stop` takes no `dry_run`.");
    let (error, text) = woken.call("stop", json!({"app": "x", "why": "Asked"}));
    assert!(!error && text.contains("nobody is here to ask"), "{text}");
    assert!(!text.contains("trine approve"), "{text}");
    let (_, text) = woken.call("guide", json!({"topic": "overview"}));
    assert!(text.contains(include_str!("../../../plugin/skills/trine/SKILL.md")));
    assert!(woken.call("guide", json!({"topic": "x"})).0);
    let unknown = woken.ask("tools/call", json!({"name": "approve", "arguments": {}}));
    assert_eq!(unknown["error"]["code"], -32602);
    let unknown = woken.ask("prompts/list", json!({}));
    assert_eq!(unknown["error"]["code"], -32601);
    woken.end();
}

#[test]
fn an_agent_passes_on_what_the_owner_answered_and_learns_no_secret() {
    let (_folder, socket) = engine(|ask| {
        let request = &ask["request"];
        let mut waiting = change("waiting");
        waiting["allows"] = "Trine change 7: stop x.".into();
        waiting["preview"]["review"] = json!({
            "risk_tier":"t1", "digest":"abc", "reasons":["Stop the app."],
            "private":false, "requires_totp":false
        });
        match request["op"].as_str().unwrap() {
            "propose" | "change" => waiting,
            "approve" => {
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
    let run = |args: &[&str]| said(trine(&socket, "t").args(args).output().unwrap());
    let stop = ["stop", "x", "--why", "Asked"];
    let (exit, out, _) = run(&stop);
    assert_eq!(exit, 3);
    assert!(out.contains("`trine approve 7 --digest abc`"), "{out}");
    assert!(out.contains("Trine change 7: stop x."), "{out}");
    let (exit, out, _) = run(&[&stop[..], &["--json"]].concat());
    let data: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(exit, 3);
    let next = data["next"].as_str().unwrap();
    assert!(next.contains("`trine approve 7 --digest abc`"), "{next}");
    for how in [
        &["approve", "7", "--digest", "abc"][..],
        &["approve", "7", "--digest", "abc", "--json"],
    ] {
        let (exit, out, err) = run(how);
        assert_eq!(exit, 0, "{out}{err}");
        assert!(!out.contains("hunter2") && !out.contains("0110"), "{out}");
    }
}
#[test]
fn a_change_can_be_sent_again_without_happening_twice() {
    let (_folder, socket) = engine(|ask| {
        let request = &ask["request"];
        match request["op"].as_str().unwrap() {
            "submit" => {
                assert_eq!(request["request_id"], "one");
                assert_eq!(request["expected_revision"], 4);
                assert_eq!(request["action"]["app"], "notes");
                change("done")
            }
            _ => json!({"reply": "error", "code": "not_found", "message": "No."}),
        }
    });
    let run = |more: &[&str]| {
        let stop = ["stop", "notes", "--why", "Asked", "--expected-revision"];
        said(trine(&socket, "t").args(stop).args(more).output().unwrap())
    };
    let (exit, out, err) = run(&["4", "--request-id", "one"]);
    assert_eq!(exit, 0, "{out}{err}");
    let (exit, _, err) = run(&["four"]);
    assert!(exit == 2 && err.contains("whole number"), "{err}");
}
#[test]
fn connecting_agents_asks_once_and_puts_the_skill_where_they_look() {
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
    let connect = |args: &[&str]| {
        let mut command = trine(&socket, "");
        command.arg("connect-agents").args(args);
        for set in ["CLAUDE_CONFIG_DIR", "GROK_HOME"] {
            command.env_remove(set);
        }
        command.env("PATH", "/usr/bin:/bin");
        command
    };
    // An agent can't let itself in.
    let (exit, _, err) = said(connect(&["claude"]).output().unwrap());
    assert!(exit == 1 && err.contains("only the owner"), "{err}");
    assert!(!folder.0.join(".claude").exists());
    // For an agent that Trine doesn't know.
    let (exit, screen) = in_terminal(connect(&[]), &[("password: ", "x")]);
    assert_eq!(exit, 0, "{screen}");
    assert!(screen.contains("trine guide overview"), "{screen}");

    // Now this user is let in, so the rest needs no owner.
    for name in ["claude", "codex", "grok"] {
        let path = bin.join(name);
        // It is only looked for, never run.
        fs::write(&path, "#!/bin/sh\ntouch \"$HOME/ran\"\n").unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let (exit, screen) = in_terminal(connect(&[]), &[("[Y/n] ", "n")]);
    assert!(exit == 1 && screen.contains("Found Claude Code, Codex, Grok Build."));
    assert!(!folder.0.join(".claude").exists());
    let (exit, screen) = in_terminal(connect(&[]), &[("[Y/n] ", "")]);
    assert_eq!(exit, 0, "{screen}");
    for (agent, dir) in [
        ("Claude Code", ".claude"),
        ("Codex", ".agents"),
        ("Grok Build", ".grok"),
    ] {
        assert!(screen.contains(&format!("{agent}: connected.")), "{screen}");
        let skill = folder.0.join(dir).join("skills/trine");
        assert!(skill.join("SKILL.md").is_file());
        assert!(skill.join("references/fixing.md").is_file());
    }
    assert!(!folder.0.join("ran").exists());
    // One that fails doesn't stop the others.
    fs::remove_dir_all(folder.0.join(".claude")).unwrap();
    folder.write(".claude", "in the way");
    let (exit, out, err) = said(connect(&["claude", "codex"]).output().unwrap());
    assert!(exit == 1 && out.contains("Codex: connected."), "{out}");
    assert!(err.contains("Claude Code: couldn't"), "{err}");
    assert_eq!(said(connect(&["vim"]).output().unwrap()).0, 2);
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
