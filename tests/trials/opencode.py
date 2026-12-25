"""Run a signed-in OpenCode 2 client with only the disposable Trine server configured."""
import json
import subprocess


def read_turn(output, log, exit_code=0):
    calls, errors, text = [], [], []
    connected = finished = False
    failure = None
    with log.open("a") as transcript:
        for line in output.splitlines():
            event = json.loads(line)
            kind = event["type"]
            part = event.get("part", {})
            if kind == "text":
                text.append(part["text"])
            elif kind == "tool_use":
                name = part["tool"]
                tool = name.replace("trine_", "trine.", 1) if name.startswith("trine_") else name
                calls.append(tool)
                state = part["state"]
                if state["status"] != "completed" or (state.get("metadata") or {}).get("isError"):
                    errors.append(tool)
                elif (tool.startswith("trine.") and state.get("output")
                      and tool not in ("trine.guide", "trine.join", "trine.github_project")):
                    connected = True
            elif kind == "step_finish":
                finished = part["reason"] == "stop"
            elif kind == "error":
                failure = event.get("error", {}).get("type") or "unknown"
            else:
                continue
            transcript.write(line + "\n")
    answer = "\n\n".join(text).strip()
    if exit_code or failure:
        raise RuntimeError(f"OpenCode failed ({failure or 'exit ' + str(exit_code)}). See {log}")
    if not finished or not answer:
        raise RuntimeError(f"OpenCode did not finish the turn. See {log}")
    if not connected:
        raise RuntimeError(f"No successful Trine tool response from OpenCode. See {log}")
    return calls, errors, answer


def chat(folder, env, binary, settings, prompt, model, web, log):
    # Keep the selected provider's login, with an isolated config and a private server per run.
    # The normal interactive plugin offers approval. These trials must never expose it.
    root = folder / ".config"
    config = root / "opencode"
    config.mkdir(parents=True, exist_ok=True)
    permissions = {"*": "deny", "trine_*": "allow"}
    if web:
        # A fresh OpenCode profile asks for a search provider in the terminal. Use
        # public upstream documentation directly, with no third-party search account.
        permissions["webfetch"] = "allow"
    server = {"type": "local", "command": [str(binary), "mcp", "--as", "opencode"],
              "environment": settings, "timeout": 65000, "enabled": True}
    document = {"mcp": {"trine": server}, "permission": permissions, "websearch": False}
    (config / "opencode.json").write_text(json.dumps(document))
    env = {k: v for k, v in env.items() if not k.startswith("OPENCODE_CONFIG")}
    env.update(XDG_CONFIG_HOME=str(root), OPENCODE_DISABLE_AUTOUPDATE="true", OPENCODE_DISABLE_SHARE="true")
    result = subprocess.run(["opencode", "run", "--standalone", "--archived", "--format", "json",
                             "--model", model, prompt], cwd=folder, env=env, stdin=subprocess.DEVNULL,
                            text=True, timeout=600, capture_output=True)
    return read_turn(result.stdout, log, result.returncode)
