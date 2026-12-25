"""Run a Claude Code turn and verify that it reached the disposable Trine server."""
import json
import subprocess

# The direct journeys exercise the same unattended tools as Claude Code.
MCP_ARGS = ("mcp", "--as", "claude")


def read_turn(output, log, exit_code=0):
    pending, calls, errors = {}, [], []
    connected = False
    result = {}
    for line in output.splitlines():
        if not line.startswith("{"):
            continue
        event = json.loads(line)
        if event.get("type") == "result":
            result = event
            continue
        content = (event.get("message") or {}).get("content")
        for block in content if isinstance(content, list) else []:
            if block.get("type") == "tool_use":
                name = block["name"]
                if name.startswith("mcp__trine__"):
                    name = "trine." + name.removeprefix("mcp__trine__")
                pending[block["id"]] = name
                calls.append(name)
            elif block.get("type") == "tool_result":
                tool = pending.pop(block["tool_use_id"], None)
                if not tool:
                    continue
                if block.get("is_error") or not block.get("content"):
                    errors.append(tool)
                elif tool.startswith("trine.") and tool not in ("trine.guide", "trine.join", "trine.github_project"):
                    # Guides and GitHub reads work while the engine is offline.
                    connected = True

    ok = not exit_code and result.get("subtype") == "success" and not result.get("is_error")
    answer = (result.get("result") or "").strip() if ok else ""
    # Keep raw errors, account details and thinking blocks out of the record.
    with log.open("a") as transcript:
        transcript.write(json.dumps({"calls": calls, "errors": errors, "answer": answer,
                                     "cost_usd": result.get("total_cost_usd")}) + "\n")
    if result.get("is_error") and "401" in str(result.get("result")):
        raise RuntimeError("Claude Code could not authenticate. Check its sign-in or API key.")
    if not answer or not result.get("session_id") or pending:
        raise RuntimeError(f"Claude Code did not finish the turn (exit {exit_code}). See {log}")
    if not connected:
        raise RuntimeError(f"No successful Trine tool response from Claude Code. See {log}")
    return result["session_id"], calls, errors, answer


def chat(folder, env, binary, settings, words, model, web, resume, log, *, api_key=None):
    web_tools = ["WebFetch", "WebSearch"] if web else []
    # An unattended model can propose a change but cannot approve one.
    server = {"command": str(binary), "args": MCP_ARGS,
              "env": {**settings, "ANTHROPIC_API_KEY": ""}}
    config = json.dumps({"mcpServers": {"trine": server}})
    command = ["claude", "-p", "--model", model, "--setting-sources", "project", "--strict-mcp-config",
               "--mcp-config", config, "--permission-mode", "dontAsk", "--output-format", "stream-json",
               "--verbose", "--max-turns", "40", "--tools", ",".join(["Read", *web_tools]),
               "--allowedTools", "mcp__trine", "Read(./**)", *web_tools]
    if api_key:
        command.append("--bare")
        env = {**env, "ANTHROPIC_API_KEY": api_key}
    if resume:
        command += ["--resume", resume]
    with log.open("a") as transcript:
        transcript.write(json.dumps({"owner": words}) + "\n")
    try:
        out = subprocess.run(command, input=words, cwd=folder, env=env, text=True,
                             capture_output=True, timeout=600)
    except subprocess.TimeoutExpired:
        raise RuntimeError("Claude Code timed out.") from None
    output = out.stdout.replace(api_key, "[redacted]") if api_key else out.stdout
    return read_turn(output, log, out.returncode)
