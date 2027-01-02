"""Run a Claude Code turn and verify that it reached the disposable Trine server."""
import json
import re
import subprocess

# These work while the server is off, so they don't show that it was reached.
OFFLINE = ("trine.guide", "trine.join", "trine.check", "trine.github_project")


SHELL = ("The shell here runs one `trine` command at a time and no other program, without pipes or loops. "
         "Write a file with the tool Write, in this folder.")


def names(block):
    """What it did: each `trine` command in a line for the shell, or the tool."""
    given = block.get("input", {})
    if block["name"] == "Skill" or "skills/trine/" in given.get("file_path", ""):
        return ["trine.guide"]
    line = given.get("command", "")
    found = re.findall(r"(?:^|[;&|(\n]\s*)trine ([a-z][a-z-]*)([^;&|\n]*)", line)
    if block["name"] != "Bash" or not found:
        return [block["name"]]
    return ["trine." + ("preview" if "--preview" in rest else name.replace("-", "_")) for name, rest in found]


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
        message = event.get("message")
        content = message.get("content") if isinstance(message, dict) else None
        for block in content if isinstance(content, list) else []:
            if block.get("type") == "tool_use":
                pending[block["id"]] = names(block)
                calls += pending[block["id"]]
            elif block.get("type") == "tool_result":
                did = pending.pop(block["tool_use_id"], None)
                if not did:
                    continue
                text = json.dumps(block.get("content"))
                # The shell fails with 3 when a change waits for the owner, and that is an answer.
                if not block.get("content") or block.get("is_error") and "Exit code 3" not in text:
                    errors += did
                elif any(call.startswith("trine.") and call not in OFFLINE for call in did):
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
        raise RuntimeError(f"No successful Trine answer in Claude Code. See {log}")
    return result["session_id"], calls, errors, answer


def chat(folder, env, words, model, web, resume, log, *, api_key=None):
    """One turn, in a folder of its own that has the skill, with `trine` on PATH and no other program."""
    web_tools = ["WebFetch", "WebSearch"] if web else []
    command = ["claude", "-p", "--model", model, "--setting-sources", "project", "--strict-mcp-config",
               "--permission-mode", "dontAsk", "--output-format", "stream-json", "--verbose",
               "--append-system-prompt", SHELL, "--max-turns", "40", "--tools", ",".join(["Bash", "Read", "Write", "Edit", "Skill", *web_tools]),
               "--allowedTools", "Bash(trine *)", "Read(./**)", "Edit(./**)", "Skill(trine)", *web_tools]
    if api_key:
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
