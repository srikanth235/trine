//! Codex filters the environment of stdio servers. `codex mcp add --env` would put the key
//! itself in the command line and settings. Ask Codex to forward only the named variables,
//! including when setup runs before a cloud session gets its key.
use serde_json::{Value, json};
use std::{
    ffi::OsString,
    io::{self, BufRead, BufReader, Write},
    path::Path,
    process::{Command, Stdio},
    sync::mpsc,
    thread,
    time::Duration,
};

pub(super) fn remote(program: &Path, path: &OsString, server: &[OsString]) -> Result<(), String> {
    let server = server
        .iter()
        .map(|s| s.to_str())
        .collect::<Option<Vec<_>>>()
        .ok_or("Codex needs a UTF-8 path to trine.")?;
    let config = json!({
        "command": server[0], "args": &server[1..],
        "env_vars": ["TRINE_KEY", "XDG_CONFIG_HOME"],
    });
    let mut child = Command::new(program)
        .arg("app-server")
        .env("PATH", path)
        .env_remove("TRINE_KEY")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("Can't run `codex app-server`: {e}"))?;
    let input = child.stdin.take().expect("piped stdin");
    let output = child.stdout.take().expect("piped stdout");
    let (send, reply) = mpsc::channel();
    thread::spawn(move || {
        let mut output = BufReader::new(output);
        let result = register(input, &mut output, config);
        // Closing stdin lets the app server finish writing and exit on its own.
        let _ = io::copy(&mut output, &mut io::sink());
        let _ = send.send(result);
    });
    let result = reply.recv_timeout(Duration::from_secs(20));
    if result.is_err() {
        let _ = child.kill();
    }
    let _ = child.wait();
    result
        .map_err(|_| "Codex didn't answer in time.")?
        .map_err(|e| {
            format!(
                "Codex couldn't register Trine. Check `codex app-server` and your settings. {e}"
            )
        })
}

fn register(mut input: impl Write, mut output: impl BufRead, config: Value) -> io::Result<()> {
    let mut request = |message: Value| -> io::Result<Value> {
        writeln!(input, "{message}")?;
        input.flush()?;
        if message.get("id").is_none() {
            return Ok(Value::Null);
        }
        // Status notifications can arrive between responses. Never echo arbitrary server
        // output, which may include details of other MCP servers.
        let mut line = String::new();
        loop {
            line.clear();
            if output.read_line(&mut line)? == 0 {
                return Err(io::Error::other("Codex closed the connection."));
            }
            let reply: Value = serde_json::from_str(&line)?;
            if reply["id"] == message["id"] {
                return reply
                    .get("result")
                    .cloned()
                    .ok_or_else(|| io::Error::other("Codex refused the request."));
            }
        }
    };
    request(json!({"id":1, "method":"initialize", "params":{
        "clientInfo":{"name":"trine","version":env!("CARGO_PKG_VERSION")}
    }}))?;
    request(json!({"method":"initialized", "params":{}}))?;
    let result = request(json!({"id":2, "method":"config/value/write", "params":{
        "keyPath":"mcp_servers.trine", "value":config, "mergeStrategy":"replace"
    }}))?;
    if result["status"] != "ok" {
        return Err(io::Error::other(
            "Check for an override of mcp_servers.trine.",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_trines_registration_is_replaced() {
        let replies = b"{\"id\":1,\"result\":{}}\n{\"method\":\"status\"}\n{\"id\":2,\"result\":{\"status\":\"ok\"}}\n";
        let mut sent = vec![];
        let config = json!({"env_vars":["TRINE_KEY"]});
        register(&mut sent, &replies[..], config.clone()).unwrap();
        let requests: Vec<Value> = sent
            .as_slice()
            .lines()
            .map(|line| serde_json::from_str(&line.unwrap()).unwrap())
            .collect();
        assert_eq!(requests.len(), 3);
        assert_eq!(requests[2]["method"], "config/value/write");
        assert_eq!(
            requests[2]["params"],
            json!({
                "keyPath":"mcp_servers.trine", "value":config, "mergeStrategy":"replace"
            })
        );
    }

    #[test]
    fn no_success_on_a_refusal_or_overridden_setting() {
        for answer in [
            json!({"id":2,"error":{"message":"private"}}),
            json!({"id":2,"result":{"status":"okOverridden"}}),
        ] {
            let replies = format!("{{\"id\":1,\"result\":{{}}}}\n{answer}\n");
            let error = register(io::sink(), replies.as_bytes(), json!({})).unwrap_err();
            assert!(!error.to_string().contains("private"));
        }
    }
}
