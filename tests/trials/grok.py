"""Run a signed-in Grok Build turn using only a disposable project's Trine MCP server."""
import json
import subprocess
import tempfile


def read_turn(output, log):
    """Grok can finish a turn successfully even if it never connected to the server."""
    calls, errors, text = [], [], []
    pending = {}
    connected = finished = separating = False
    with log.open("a") as transcript:
        for line in output.splitlines():
            event = json.loads(line)
            kind = event["type"]
            if kind == "text":
                if separating and text:
                    text.append("\n\n")
                separating = False
                text.append(event["data"])
            elif kind == "tool_call":
                separating = True
                name = event["toolName"]
                if name == "use_tool":
                    name = event["rawInput"]["tool_name"]
                if name != "search_tool":
                    calls.append(name.replace("trine__", "trine."))
                    pending[event["toolCallId"]] = calls[-1]
            elif kind == "tool_call_update":
                state = event.get("status")
                if state not in ("completed", "failed"):
                    continue
                result = event.get("rawOutput") or {}
                tool = pending.pop(event["toolCallId"], None)
                if state == "failed" and tool:
                    errors.append(tool)
                elif tool and result.get("type") == "MCP" and result.get("server_name") == "trine":
                    if "OkayOutput" not in (result.get("output") or {}):
                        errors.append(tool)
                    elif tool.startswith("trine.") and tool not in ("trine.guide", "trine.join", "trine.github_project"):
                        # Guides and GitHub reads work while the engine is offline.
                        connected = True
            elif kind == "end":
                finished = event.get("stopReason") == "end_turn"
            else:
                continue
            transcript.write(line + "\n")
    answer = "".join(text).strip()
    if not finished or not answer:
        raise RuntimeError(f"Grok did not finish the turn. See {log}")
    if not connected:
        raise RuntimeError(f"No successful Trine tool response from Grok. See {log}")
    return calls, errors, answer


def chat(folder, env, binary, settings, prompt, model, web, log):
    # The runner creates this private folder, its fixtures and its MCP registration.
    # Never trust a checkout or alter the signed-in user's MCP settings here.
    env = dict(env, GROK_CLAUDE_MCPS_ENABLED="0", GROK_CURSOR_MCPS_ENABLED="0",
               GROK_WRITE_FILE="0", GROK_GOAL="0")

    def run(*args, timeout=45):
        result = subprocess.run(["grok", "--no-auto-update", "--trust", *args], cwd=folder,
                                env=env, text=True, stdin=subprocess.DEVNULL,
                                capture_output=True, timeout=timeout)
        if result.returncode:
            raise RuntimeError(f"Grok exited with {result.returncode}. Check grok whoami and grok mcp doctor.")
        return result.stdout

    command = ["mcp", "--as", "grok"]
    if "TRINE_SOCKET" in settings:
        # Only the dev server needs explicit socket and token file paths.
        variables = [part for k, v in settings.items() for part in ("-e", f"{k}={v}")]
        run("mcp", "add", "--scope", "project", "trine", *variables, "--", str(binary), *command)
    else:
        # Grok reads this temporary user's registration as a project config. Test the same
        # environment expansion that a paired user needs, without writing to their profile.
        setup = {"HOME": str(folder), "GROK_HOME": str(folder / ".grok"), "PATH": env["PATH"]}
        subprocess.run([binary, "connect-agents", "grok"], cwd=folder, env=setup,
                       stdin=subprocess.DEVNULL, capture_output=True, check=True, timeout=45)
    servers = [s for s in json.loads(run("mcp", "list", "--json")) if s.get("enabled", True)]
    if (len(servers) != 1 or servers[0]["name"] != "trine" or servers[0]["command"] != str(binary)
            or servers[0]["args"] != command):
        raise RuntimeError("Grok trials require only the disposable Trine server without approval")
    # Grok exposes MCP through search_tool and use_tool even with its file tools denied.
    options = ["--no-memory", "--no-subagents", "--tools", "read", "--deny", "Read", "--deny", "Bash",
               "--permission-mode", "dontAsk", "--allow", "MCPTool(trine__*)",
               "--max-turns", "40", "--output-format", "streaming-json"]
    if model:
        options.extend(["--model", model])
    if web:
        options.extend(["--tools", "web_search", "--allow", "WebSearch"])
    else:
        options.append("--disable-web-search")
    with tempfile.NamedTemporaryFile(mode="w") as source:
        source.write(prompt)
        source.flush()
        output = run(*options, "--prompt-file", source.name, timeout=600)
    return read_turn(output, log)
