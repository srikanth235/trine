//! A server and another computer. All they share is a relay.
mod common;
use common::{Folder, Mcp, in_terminal, said, trine};
use iroh_relay::server::{RelayConfig, Server as Relay, ServerConfig};
use serde_json::json;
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
        let mut command = trine(&self.socket(), "");
        command.args(args).arg("--owner");
        let (exit, screen) = in_terminal(command, &[("password: ", "trine")]);
        assert_eq!(exit, 0, "{screen}");
        screen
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
