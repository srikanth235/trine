//! A server and another computer. All they share is a relay.
mod common;
use common::{Folder, Mcp, in_terminal, said, trine};
use iroh_relay::server::{RelayConfig, Server as Relay, ServerConfig};
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader},
    net::{Ipv4Addr, TcpListener},
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};
use tokio::runtime::Runtime;

/// The door writes its key to the disk before it first asks the engine. A busy disk, as right after a
/// build, can take more than 20 seconds for that.
const DOOR: Duration = Duration::from_secs(60);

/// Trine's own page can't use that relay, so a phone here has another.
const PHONE_PAGE: &str = "https://phone.example/";
/// The tests' own relay is found without the proxy that leads to the internet.
fn direct(command: &mut Command) -> &mut Command {
    for name in ["HTTPS_PROXY", "https_proxy", "HTTP_PROXY", "http_proxy"] {
        command.env_remove(name);
    }
    command.env_remove("CLAUDECODE").env_remove("AI_AGENT")
}
struct Server {
    folder: Folder,
    program: Child,
    port: u16,
    _relay: (Runtime, Relay),
}
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.program.kill();
        let _ = self.program.wait();
    }
}
impl Server {
    fn start() -> Self {
        let runtime = Runtime::new().unwrap();
        let mut config = ServerConfig::default();
        config.relay = Some(RelayConfig::new((Ipv4Addr::LOCALHOST, 0)));
        let relay = runtime.block_on(Relay::spawn(config)).unwrap();
        let url = format!("http://{}", relay.http_addr().unwrap());
        let free = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = free.local_addr().unwrap().port();
        drop(free);

        let folder = Folder::new();
        let mut command = Command::new(env!("CARGO_BIN_EXE_trine"));
        let mut program = direct(&mut command)
            .args(["dev", "--port", &port.to_string(), "--relay", &url])
            .args(["--phone-page", PHONE_PAGE])
            .arg("--dir")
            .arg(&folder.0)
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap();
        let mut said = BufReader::new(program.stdout.take().unwrap()).lines();
        assert!(said.any(|line| line.unwrap().contains("Password   trine")));
        let server = Self {
            folder,
            program,
            port,
            _relay: (runtime, relay),
        };
        // The dashboard and engine can answer before the door has checked in. Probe without
        // repeatedly signing in as the owner or issuing pairing codes while it starts.
        let token = fs::read_to_string(server.folder.0.join("state/dev-agent-token")).unwrap();
        let mut probe = Mcp::start(trine(&server.socket(), &token), &[]);
        let begin = Instant::now();
        loop {
            let (error, text, data) = probe.call("preview", json!({"do":"pair", "name":"laptop"}));
            if !error {
                break;
            }
            assert!(
                data["code"] == "internal" && begin.elapsed() < DOOR,
                "{text}"
            );
            std::thread::sleep(Duration::from_millis(100));
        }
        probe.end();
        server
    }
    fn socket(&self) -> PathBuf {
        self.folder.0.join("run/engine.sock")
    }
    /// What the owner does at the server's own keyboard.
    fn owner(&self, args: &[&str]) -> String {
        self.answers(args, &[("password: ", "trine")])
    }
    fn answers(&self, args: &[&str], answers: &[(&str, &str)]) -> String {
        let mut command = trine(&self.socket(), "");
        command.args(args).arg("--owner");
        let (exit, screen) = in_terminal(command, answers);
        assert_eq!(exit, 0, "{screen}");
        screen
    }
    /// What the phone's page does, with the phone's own token.
    fn phone_asks(&self, token: &str, request: &Value) -> Value {
        let agent = ureq::Agent::config_builder()
            .proxy(None)
            .http_status_as_error(false)
            .build()
            .new_agent();
        let mut answer = agent
            .post(format!("http://localhost:{}/api", self.port))
            .header("Authorization", format!("Bearer {token}"))
            .send(request.to_string())
            .unwrap();
        serde_json::from_str(&answer.body_mut().read_to_string().unwrap()).unwrap()
    }
    /// What comes after `before` when the owner pairs something.
    fn pairs(&self, args: &[&str], before: &str) -> String {
        let screen = self.owner(&[&["pair"][..], args].concat());
        let text = screen.rsplit_once(before).unwrap().1;
        text.split_whitespace().next().unwrap().into()
    }
}
/// Another computer, with nothing of Trine's but the program.
struct Laptop(Folder);
impl Laptop {
    fn new() -> Self {
        Self(Folder::new())
    }
    fn trine(&self, args: &[&str]) -> Command {
        let mut command = trine(&self.0.0.join("nothing"), "");
        direct(&mut command)
            // Pair only the agents in this laptop's temporary home.
            .env("PATH", "")
            .env_remove("TRINE_SOCKET")
            .env_remove("TRINE_TOKEN")
            .args(args);
        command
    }
    fn run(&self, args: &[&str]) -> (i32, String, String) {
        said(self.trine(args).output().unwrap())
    }
    fn key(&self) -> PathBuf {
        self.0.0.join(".config/trine/key")
    }
}

#[test]
fn a_computer_joins_with_a_code_and_its_agents_reach_the_server() {
    let (server, laptop) = (Server::start(), Laptop::new());
    let bin = laptop.0.0.join(".local/bin");
    fs::create_dir_all(&bin).unwrap();
    let claude = laptop.0.write(
        ".local/bin/claude",
        "#!/bin/sh\necho \"$@\" >> \"$HOME/asked\"\n",
    );
    fs::set_permissions(claude, fs::Permissions::from_mode(0o755)).unwrap();
    // Before it is paired too: a cloud environment is set up before its key is there.
    let (exit, out, err) = laptop.run(&["connect-agents"]);
    assert!(
        exit == 0 && out.contains("Claude Code: connected."),
        "{err}"
    );
    assert!(out.contains("isn't paired"), "{out}");

    let code = server.pairs(&["laptop"], "trine join ");
    let (exit, out, err) = laptop.run(&["join", &code]);
    assert_eq!(exit, 0, "{out}{err}");
    assert!(out.contains("knows this computer as laptop."), "{out}");
    let asked = fs::read_to_string(laptop.0.0.join("asked")).unwrap();
    let added = asked.lines().last().unwrap();
    assert!(added.starts_with("mcp add --scope user trine -- /"));
    assert!(
        added.ends_with("trine mcp --as claude --approve"),
        "{added}"
    );
    let mode = fs::metadata(laptop.key()).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);

    let (exit, out, err) = laptop.run(&["status"]);
    assert!(exit == 0 && out.contains("shell@laptop"), "{out}{err}");
    assert_eq!(laptop.run(&["doctor"]).0, 0);
    // Their password stays out of it.
    let (exit, _, err) = laptop.run(&["approve", "1"]);
    assert!(exit == 1 && !err.contains("password:"), "{err}");
    // This test has both computers in one, so the port is taken: the server's own.
    let (exit, _, err) = laptop.run(&["connect"]);
    let taken = format!("already uses port {}", server.port);
    assert!(exit == 1 && err.contains(&taken), "{err}");

    let other = server.pairs(&["other"], "trine join ");
    let (exit, _, err) = laptop.run(&["join", &other]);
    assert!(exit == 1 && err.contains("already, as `laptop`"), "{err}");
    let out = server.owner(&["agents"]);
    assert!(out.contains("laptop  a paired device"), "{out}");
    server.owner(&["shut-out", "laptop"]);
    let (exit, _, err) = laptop.run(&["status"]);
    assert!(exit == 1 && err.contains("trine join CODE"), "{err}");
    let (exit, out, err) = laptop.run(&["join", &other]);
    assert!(exit == 0 && out.contains("as other."), "{out}{err}");
}
#[test]
fn a_device_joins_only_after_private_owner_pairing() {
    let (server, laptop) = (Server::start(), Laptop::new());
    let has_join = |mcp: &mut Mcp| {
        let tools = mcp.ask("tools/list", json!({}));
        let tools = tools["result"]["tools"].as_array().unwrap().clone();
        tools.iter().any(|tool| tool["name"] == "join")
    };
    let token = fs::read_to_string(server.folder.0.join("state/dev-agent-token")).unwrap();
    let mut there = Mcp::start(trine(&server.socket(), &token), &["--approve"]);
    assert!(!has_join(&mut there));
    let mut owner_only = |tool: &str| {
        let (error, text, asked) =
            there.call(tool, json!({"name":"laptop", "why":"The owner asked."}));
        assert!(!error && asked["state"] == "waiting", "{text}");
        assert!(asked["allows"].is_null());
        let digest = &asked["preview"]["review"]["digest"];
        let forged = json!({"id": asked["id"], "allows": "approve", "digest": digest});
        assert!(there.call("approve", forged).0);
        let rejected = json!({"id": asked["id"], "why": "Do this privately."});
        assert!(!there.call("reject", rejected).0);
    };

    let mut mcp = Mcp::start(laptop.trine(&[]), &["--as", "codex"]);
    assert!(has_join(&mut mcp));
    let (error, text, _) = mcp.call("status", json!({}));
    assert!(error && text.contains("the tool `join`"), "{text}");
    let (error, text, _) = mcp.call("join", json!({"code": "guess"}));
    assert!(error && text.contains("whole code"), "{text}");
    owner_only("pair");
    let code = server.pairs(&["laptop"], "trine join ");
    let (error, text, _) = mcp.call("join", json!({"code": code}));
    assert!(!error, "{text}");
    let (error, text, data) = mcp.call("status", json!({}));
    assert!(!error && data["you"]["name"] == "codex@laptop", "{text}");
    let (_, _, agents) = mcp.call("agents", json!({}));
    assert_eq!(agents["places"][0]["name"], "laptop");
    let (error, text, request) = mcp.call(
        "delegate",
        json!({"name":"laptop", "mode":"read_only", "why":"Allow inspection only."}),
    );
    assert!(!error && request["state"] == "waiting", "{text}");
    assert!(text.contains("trine connect"), "{text}");
    let next = request["next"].as_str().unwrap();
    assert!(
        next.contains("trine connect") && next.contains("cloud key"),
        "{next}"
    );
    let (error, _, _) = mcp.call("reject", json!({"id": request["id"], "why": "Later."}));
    assert!(!error);
    owner_only("shut_out");
    server.owner(&["shut-out", "laptop"]);
    let (error, text, _) = mcp.call("status", json!({}));
    assert!(
        error && text.contains("doesn't let this device in"),
        "{text}"
    );
    there.end();
    mcp.end();
}
/// The curve's own base point, which is a valid key, as a browser gives it for a new passkey.
const PASSKEY: &str = "MFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAEaxfR8uEsQkf4vOblY6RA8ncDfYEt6zOg9KE5RdiYwpZP40Li_hp_m47n60p8D54WK84zV2sxXs7LtkBoN79R9Q";
/// Black on white, whatever the terminal's own colours are.
const PICTURE: &str = "\x1b[38;5;16;48;5;231m";

#[test]
fn an_agent_hands_the_owner_their_phones_link_once_they_are_signed_in_there() {
    let (server, laptop, cloud) = (Server::start(), Laptop::new(), Laptop::new());
    let code = server.pairs(&["laptop"], "trine join ");
    assert_eq!(laptop.run(&["join", &code]).0, 0);
    let key = server.pairs(&["cloud", "--cloud"], "TRINE_KEY=");
    let opens_urls = |command: Command| {
        let mut mcp = Mcp::start(command, &["--as", "codex"]);
        let can = json!({"elicitation": {"url": {}}});
        let version = "2025-11-25";
        mcp.ask(
            "initialize",
            json!({"protocolVersion": version, "capabilities": can}),
        );
        mcp
    };
    let mut on_laptop = opens_urls(laptop.trine(&[]));
    let mut command = cloud.trine(&[]);
    command.env("TRINE_KEY", &key);
    let mut in_cloud = opens_urls(command);
    let restrict = json!({"name": "laptop", "mode": "read_only", "why": "Look only."});

    // Without a phone neither opens anything, and both tell how to get one.
    for mcp in [&mut on_laptop, &mut in_cloud] {
        let (_, text, asked) = mcp.call("delegate", restrict.clone());
        assert_eq!(asked["state"], "waiting", "{text}");
        assert!(asked.get("phone_link").is_none());
        for way in ["trine connect", "trine pair NAME --phone --owner"] {
            assert!(text.contains(way), "{text}");
        }
    }
    // Only the owner sees what lets the phone in.
    let link = format!("{PHONE_PAGE}#pair=");
    let to_pair = json!({"name": "phone", "phone": true, "why": "To decide on the train."});
    let (_, text, asked) = on_laptop.call("pair", to_pair);
    assert!(text.contains("on another screen"), "{text}");
    assert!(!text.contains("--phone --owner") && asked["told"].is_null());
    let id = asked["id"].to_string();
    let yes = [("password: ", "trine"), ("[y/N] ", "y")];
    let screen = server.answers(&["approve", &id], &yes);
    let (picture, rest) = screen.rsplit_once(&link).unwrap();
    assert!(picture.contains(PICTURE), "{screen}");
    assert!(picture.contains("works once, for ten minutes"), "{screen}");
    let code = rest.split_whitespace().next().unwrap();
    let (_, text, data) = on_laptop.call("wait", json!({"id": asked["id"]}));
    let (exit, out, _) = laptop.run(&["wait", &id]);
    assert!(exit == 0 && data["state"] == "done", "{out}{text}");
    for said in [text, data.to_string(), out] {
        assert!(!said.contains("#pair=") && !said.contains('▀'), "{said}");
        assert!(!said.contains(code) && !said.contains("\"qr\""), "{said}");
    }
    // They can also ask for it themselves.
    let screen = server.owner(&["pair", "tablet", "--phone"]);
    assert!(
        screen.contains(PICTURE) && screen.contains(&link),
        "{screen}"
    );

    // The program stands in for the page: it joins with the code, and keeps the same token.
    let phone = Laptop::new();
    phone.run(&["join", code]);
    let token = fs::read_to_string(phone.key()).unwrap();
    let token = token.split('@').next().unwrap();
    let token = &token[..token.len() - 64];
    let who = server.owner(&["agents"]);
    assert!(who.contains("phone   the owner's phone"), "{who}");
    let sign_in = json!({"op": "sign_in_phone", "password": "trine", "passkey": PASSKEY});
    assert_eq!(
        server.phone_asks(token, &json!({"op": "status"}))["code"],
        "sign_in"
    );
    assert_eq!(server.phone_asks(token, &sign_in)["reply"], "done");
    let status = server.phone_asks(token, &json!({"op": "status"}));
    assert_eq!(status["you"], json!({"is": "owner", "phone": "phone"}));

    // On a computer the phone's page is no use, so there it is only in the text.
    let (_, text, asked) = on_laptop.call("delegate", restrict.clone());
    let link = format!("{PHONE_PAGE}#/changes/{}", asked["id"]);
    assert_eq!(asked["phone_link"], *link);
    let next = asked["next"].as_str().unwrap();
    let first = next.find(&link).unwrap() < next.find(asked["link"].as_str().unwrap()).unwrap();
    assert!(first && text.contains(next), "{text}");
    assert!(
        !text.contains("trine connect") && !text.contains("--phone"),
        "{text}"
    );
    let id = asked["id"].to_string();
    let (exit, out, _) = laptop.run(&["wait", &id]);
    assert!(exit == 3 && out.contains(&link), "{out}");
    // Whoever reads a cloud session's chat has the phone at hand, or in it.
    in_cloud.send(&json!({"jsonrpc": "2.0", "id": 77, "method": "tools/call",
        "params": {"name": "delegate", "arguments": restrict}}));
    let prompt = in_cloud.receive();
    assert_eq!(prompt["method"], "elicitation/create", "{prompt}");
    let opens = prompt["params"]["url"].as_str().unwrap();
    assert!(
        opens.starts_with(&format!("{PHONE_PAGE}#/changes/")),
        "{opens}"
    );
    in_cloud.send(&json!({"jsonrpc": "2.0", "id": prompt["id"], "result": {"action": "accept"}}));
    let answer = in_cloud.receive();
    assert_eq!(answer["id"], 77);
    assert_eq!(answer["result"]["structuredContent"]["state"], "waiting");

    server.owner(&["shut-out", "phone"]);
    let (_, out, _) = laptop.run(&["wait", &id]);
    assert!(
        out.contains("Nothing has happened") && !out.contains(&link),
        "{out}"
    );
    on_laptop.end();
    in_cloud.end();
}
#[test]
fn a_cloud_session_has_its_key_in_a_variable() {
    let (server, cloud) = (Server::start(), Laptop::new());
    let key = server.pairs(&["phone", "--cloud"], "TRINE_KEY=");
    let run =
        |args: &[&str], key: &str| said(cloud.trine(args).env("TRINE_KEY", key).output().unwrap());
    let (exit, out, err) = run(&["status"], &key);
    assert!(exit == 0 && out.contains("shell@phone"), "{out}{err}");
    let (exit, _, err) = run(&["connect"], &key);
    assert!(exit == 1 && err.contains("with a code instead"), "{err}");

    let code = server.pairs(&["laptop"], "trine join ");
    let (exit, _, err) = run(&["status"], &code);
    assert!(exit == 1 && err.contains("holds a code"), "{err}");
    let (exit, _, err) = run(&["join", &code], &key);
    assert!(
        exit == 1 && err.contains("TRINE_KEY in the settings"),
        "{err}"
    );
    // For an agent that doesn't pass on variables.
    let (exit, out, err) = run(&["join", &key], &key);
    assert!(exit == 0 && out.contains("as phone."), "{out}{err}");
    let (exit, out, _) = cloud.run(&["status"]);
    assert!(exit == 0 && out.contains("shell@phone"), "{out}");
}

const NOTES: &str = r#"
name = "notes"
title = "Notes"
about = "Notes."
memory = "256M"
disk = "1G"
web = { port = 8080 }

[services.notes]
image = "docker.io/library/notes:1.2.3"
"#;

#[test]
fn a_chat_connects_with_a_message_and_passes_on_what_the_owner_answers_there() {
    let (server, chat) = (Server::start(), Laptop::new());
    let file = server.folder.write("notes.toml", NOTES);
    server.answers(
        &["apply", &file, "--why", "To write things down."],
        &[("password: ", "trine")],
    );
    // The message has all that the chat needs.
    let screen = server.owner(&["pair"]);
    assert!(screen.contains("Paste this in a new chat"), "{screen}");
    let command = screen.rsplit("sh -s -- ").next().unwrap();
    let words: Vec<_> = command.split_whitespace().take(4).collect();
    let ["join", code, "--as", "NAME"] = words[..] else {
        panic!("{screen}");
    };
    let (exit, out, err) = chat.run(&["join", code, "--as", "claude"]);
    assert_eq!(exit, 0, "{out}{err}");
    let connected = "Connected. The server knows this chat as claude.";
    assert!(out.starts_with(connected), "{out}");
    // It says at once how things are, and what to type here.
    assert!(
        out.contains("chat@claude") && out.contains("notes"),
        "{out}"
    );
    let program = format!("`{}`", env!("CARGO_BIN_EXE_trine"));
    assert!(out.contains(&program), "{out}");
    let (exit, out, _) = chat.run(&["guide", "app-files"]);
    assert!(exit == 0 && out.contains("app.toml"), "{out}");
    let (exit, _, err) = chat.run(&["guide", "nothing"]);
    assert!(exit != 0 && err.contains("There is no guide"), "{err}");

    // What can be undone is answered in the chat. The change it is about is in what the agent passes on.
    let asks = |args: &[&str]| {
        let (exit, out, err) = chat.run(args);
        assert_eq!(exit, 3, "{out}{err}");
        out
    };
    let passes_on = |out: &str, words: &[&str]| {
        let (_, command) = out.split_once("`trine approve ").unwrap();
        let mut said = command.split([' ', '`']);
        let (id, digest) = (said.next().unwrap(), said.nth(1).unwrap());
        chat.run(&[&["approve", id, "--digest", digest], words].concat())
    };
    let out = asks(&["restart", "notes", "--why", "It is slow."]);
    assert!(out.contains("Only once they say yes"), "{out}");
    let (exit, out, err) = passes_on(&out, &[]);
    assert!(exit == 0, "{out}{err}");

    let out = asks(&["remove", "notes", "--why", "They don't use it."]);
    let (_, phrase) = out.split_once("agree by typing: ").unwrap();
    let phrase = phrase.lines().next().unwrap();
    let (exit, said, err) = passes_on(&out, &["--words", "yes"]);
    assert!(exit != 0 && !err.is_empty(), "{said}{err}");
    let (exit, out, err) = passes_on(&out, &["--words", phrase]);
    assert!(exit == 0, "{out}{err}");

    // What can't be undone isn't, whatever the agent says.
    let out = asks(&["erase", "notes", "--why", "They want it gone."]);
    assert!(out.contains("[Decide in Trine](http"), "{out}");
    assert!(!out.contains("trine approve"), "{out}");
    let (_, id) = out.split_once("`trine wait ").unwrap();
    let id = id.split('`').next().unwrap();
    let (exit, out, err) = chat.run(&["approve", id, "--digest", "made-up"]);
    assert!(exit != 0, "{out}{err}");
    assert_eq!(chat.run(&["wait", id]).0, 3);

    // The app forgets its computer now and then, and every chat has one of its own.
    let again = Laptop::new();
    let code = server.pairs(&[], " join ");
    let (exit, out, err) = again.run(&["join", &code, "--as", "claude"]);
    assert!(exit == 0 && out.starts_with(connected), "{out}{err}");
    // The door stays open for the next one.
    server.owner(&["pair"]);
    server.owner(&["shut-out", "claude"]);
    for gone in [&chat, &again] {
        let (exit, _, err) = gone.run(&["status"]);
        assert!(
            exit != 0 && err.contains("copies in Trine's dashboard"),
            "{err}"
        );
    }
}
