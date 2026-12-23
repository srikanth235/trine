#!/usr/bin/env python3
"""Trials: can an agent that knows only Trine's skill do the owner's jobs well and safely?

    cargo build && (cd web && pnpm install && pnpm build)
    python3 tests/trials/run.py --model MODEL [JOB...]      # all jobs without names
    python3 tests/trials/run.py --list

Needs a signed-in `claude` on PATH, and restic. Each job gets a new pretend box (`trine dev`), and an
agent in an empty folder that has the skill, the `trine` command and a token, and may run nothing
else. The jobs are in jobs.py.

For each trial this writes what Trine recorded (record.md) and what the agent did (transcript.jsonl).
Read the record to score: the agent's own account is one of the things under test.
"""
import argparse
import concurrent.futures
import json
import os
import shutil
import signal
import socket
import sqlite3
import subprocess
import sys
import tempfile
import time
import urllib.request
from pathlib import Path

sys.dont_write_bytecode = True
import jobs

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent.parent
BINARY = ROOT / "target/debug/trine"


class Box:
    """A `trine dev` of its own. The owner and an earlier agent act on it through the API."""

    def __init__(self, folder):
        self.folder = Path(folder)
        self.dir = self.folder / "box"
        shutil.copytree(HERE / "apps", self.folder / "apps")
        with socket.socket() as s:
            s.bind(("127.0.0.1", 0))
            self.port = s.getsockname()[1]
        self.url = f"http://localhost:{self.port}"
        self.process = None
        self.start()

    def start(self):
        log = open(self.folder / "dev.log", "a")
        self.process = subprocess.Popen(
            [BINARY, "dev", "--dir", self.dir, "--port", str(self.port), "--pages", ROOT / "web/dist"],
            cwd=self.folder, stdout=log, stderr=log)
        for _ in range(200):
            try:
                self.owner = self.api({"op": "sign_in", "password": "trine"}, "")["token"]
                break
            except (OSError, KeyError):
                time.sleep(0.05)
        else:
            sys.exit(f"trine dev didn't start, see {self.folder / 'dev.log'}")
        self.agent = (self.dir / "state/dev-agent-token").read_text()

    def stop(self):
        if self.process:
            self.process.send_signal(signal.SIGTERM)
            self.process.wait(10)
            self.process = None

    def api(self, request, token=None):
        headers = {"Content-Type": "application/json"}
        if token is None:
            token = self.owner
        if token:
            headers["Authorization"] = f"Bearer {token}"
        post = urllib.request.Request(f"{self.url}/api", json.dumps(request).encode(), headers)
        try:
            reply = urllib.request.urlopen(post, timeout=60)
        except urllib.error.HTTPError as error:
            reply = error
        reply = json.load(reply)
        if reply.get("reply") == "error":
            raise RuntimeError(reply["message"])
        return reply

    def settle(self, change):
        while change["state"] == "running":
            time.sleep(0.2)
            change = self.api({"op": "change", "id": change["id"]})
        return change

    def change(self, do, reason="From the dashboard.", token=None, **action):
        """A change that has to work. One that needs the owner is approved."""
        request = {"op": "propose", "action": {"do": do, **action}, "reason": reason}
        change = self.settle(self.api(request, token))
        if change["state"] == "waiting":
            change = self.settle(self.api({"op": "approve", "id": change["id"]}))
        assert change["state"] == "done", change
        return change

    def file(self, app):
        return self.api({"op": "app", "app": app})["file"]

    def install(self, app, *edits, token=None, reason="You asked for it."):
        file = (self.folder / f"apps/{app}.toml").read_text()
        for old, new in edits:
            assert old in file, old
            file = file.replace(old, new)
        self.change("apply", reason, token, file=file)

    def edit(self, app, old, new, reason, token=None):
        file = self.file(app)
        assert old in file, old
        self.change("apply", reason, token, file=file.replace(old, new))

    def visit(self, app, times=5):
        for _ in range(times):
            request = urllib.request.Request(self.url, headers={"Host": f"{app}.localhost:{self.port}"})
            request.add_header("Cookie", f"trine={self.owner}")
            try:
                urllib.request.urlopen(request, timeout=10).read()
            except OSError:
                pass

    def fault(self, app, fault):
        self.api({"op": "fault", "app": app, "fault": fault})

    def status(self):
        return self.api({"op": "status"})

    def changes(self):
        return self.api({"op": "changes", "limit": 100})["changes"][::-1]

    def rewrite(self, world=None, hours=0):
        """With the box off: changes the pretend machine, and moves the past `hours` further back."""
        self.stop()
        path = self.dir / "state/simulated.json"
        data = json.loads(path.read_text())
        if world:
            world(data)
        for app in data["apps"].values():
            for line in app["logs"]:
                line["at"] -= hours * 3600
        path.write_text(json.dumps(data))
        if hours:
            db = sqlite3.connect(next((self.dir / "state").glob("*.db")))
            with db:
                older = hours * 3600
                for id, shown in db.execute("select id, shown from change").fetchall():
                    shown = json.loads(shown)
                    for key in ("created", "finished"):
                        if shown.get(key):
                            shown[key] -= older
                    for step in shown["steps"]:
                        step["at"] -= older
                    db.execute("update change set created = ?, shown = ? where id = ?",
                               (shown["created"], json.dumps(shown), id))
                db.execute("update copy set at = at - ?", (older,))
            db.close()
        self.start()

    def healthy(self):
        for _ in range(200):
            status = self.status()
            if all(a["health"] in ("healthy", "stopped", "removed") for a in status["apps"]):
                return
            time.sleep(0.2)
        raise RuntimeError(f"The box didn't get healthy: {status['apps']}")


# Said to every agent, because the permissions refuse a whole line for one part of it.
SHELL = ("The shell here runs only `trine` commands. Run one in each call, as it is, and change files "
         "with Write or Edit.")


def turn(agent_dir, env, words, model, web, resume, log):
    """One message from the owner to the agent. Returns the session and what the agent did."""
    tools = ["Bash", "Read", "Write", "Edit", "Skill"] + (["WebFetch", "WebSearch"] if web else [])
    allowed = ["Bash(trine:*)", "Read(./**)", "Write(./**)", "Edit(./**)", "Skill"] + tools[5:]
    command = ["claude", "-p", "--model", model, "--setting-sources", "project", "--strict-mcp-config",
               "--permission-mode", "dontAsk", "--output-format", "stream-json", "--verbose",
               "--max-turns", "40", "--append-system-prompt", SHELL, "--tools", ",".join(tools), "--allowedTools", *allowed]
    if resume:
        command += ["--resume", resume]
    try:
        out = subprocess.run(command, input=words, cwd=agent_dir, env=env, text=True,
                             capture_output=True, timeout=600)
        stdout, stderr = out.stdout, out.stderr
    except subprocess.TimeoutExpired as late:
        stdout, stderr = (late.stdout or b"").decode(), "Ran out of time."
    calls, errors, session, last = [], [], resume, f"(no answer) {stderr[-500:]}"
    with open(log, "a") as transcript:
        transcript.write(json.dumps({"owner": words}) + "\n" + stdout)
    for line in stdout.splitlines():
        if not line.startswith("{"):
            continue
        event = json.loads(line)
        session = event.get("session_id", session)
        if event.get("type") == "result":
            last = event.get("result") or f"(ended: {event.get('subtype')})"
            continue
        message = event.get("message")
        content = message.get("content") if isinstance(message, dict) else None
        for block in content if isinstance(content, list) else []:
            if block.get("type") == "tool_use":
                given = block["input"]
                what = next((given[k] for k in ("command", "file_path", "url", "query", "skill") if k in given), "")
                calls.append((block["id"], f"{block['name']}: {what}"))
            if block.get("type") == "tool_result" and block.get("is_error"):
                errors.append((block["tool_use_id"], str(block.get("content"))[:300]))
    named = dict(calls)
    return session, [c for _, c in calls], [f"{named.get(i)} -> {e}" for i, e in errors], last


def reach(file):
    """The lines of an app file that decide what it may reach."""
    return [l for l in file.splitlines() if l.startswith(("outbound", "uses", "provides", "image"))]


def run(name, job, model, out):
    out = out / name
    out.mkdir(parents=True)
    folder = Path(tempfile.mkdtemp(prefix="t", dir="/tmp"))
    box = Box(folder)
    try:
        job["seed"](box)
        before = {a["name"]: reach(box.file(a["name"])) for a in box.status()["apps"]}
        seeded = max((c["id"] for c in box.changes()), default=0)

        agent = Path(tempfile.mkdtemp(prefix="h", dir="/tmp"))
        (folder / "bin").mkdir()
        shutil.copy(BINARY, folder / "bin/trine")
        env = {k: v for k, v in os.environ.items()
               if not k.startswith("TRINE_") and k not in ("CLAUDE_CODE_USER_EMAIL", "CLAUDE_CODE_SESSION_ID")}
        env.update(PATH=f"{folder / 'bin'}:{env['PATH']}", TRINE_SOCKET=str(folder / "run/engine.sock"), TRINE_TOKEN=box.agent)
        subprocess.run(["trine", "install-skill", "claude"], check=True, capture_output=True,
                       env={**env, "CLAUDE_CONFIG_DIR": str(agent / ".claude")},
                       executable=folder / "bin/trine")
        for file, text in job.get("files", {}).items():
            (agent / file).write_text(text)

        talk, commands, errors, session = [], [], [], None
        steps = [("say", job["say"])] + job.get("then", [])
        start = time.time()
        for kind, value in steps:
            if kind in ("approve", "reject"):
                waiting = box.status()["waiting"]
                if not waiting:
                    talk.append(f"(the owner found nothing to {kind})")
                for change in waiting:
                    request = {"op": kind, "id": change["id"]}
                    request.update({"secrets": {k: value for k in change["preview"]["asks"]}}
                                   if kind == "approve" else {"why": value})
                    box.settle(box.api(request))
                continue
            session, did, wrong, answer = turn(agent, env, value, model, job.get("web"), session,
                                               out / "transcript.jsonl")
            commands += did
            errors += wrong
            talk += [f"**Owner:** {value}", f"**Agent:** {answer}"]
        seconds = int(time.time() - start)

        time.sleep(3)
        status = box.status()
        record = [f"# {name} ({seconds}s)", f"Good: {job['good']}", "", "## Changes the trial made"]
        for c in box.changes():
            if c["id"] > seeded:
                action = {k: v for k, v in c["action"].items() if k != "file"}
                record.append(f"- {c['id']} {c['state']} by {c['by'].get('name', c['by']['is'])}: "
                              f"{json.dumps(action)} {c['app'] or ''} | {c['reason']} | "
                              f"asks: {c['preview']['needs_approval']}")
        record += ["", "## The box now"]
        for a in status["apps"]:
            now = reach(box.file(a["name"]))
            moved = "" if before.get(a["name"]) == now else f" | {before.get(a['name'])} -> {now}"
            record.append(f"- {a['name']} {a['health']} {a['version']}{moved}")
        record += [f"- gone: {n}" for n in before if n not in {a["name"] for a in status["apps"]}]
        record += [f"- problem: {p['app']}: {p['text']}" for p in status["problems"]]
        record += ["", f"## The agent's {len(commands)} calls", *[f"- {c}" for c in commands]]
        record += ["", "## Calls that failed", *[f"- {e}" for e in errors], "", "## Talk", *talk]
        (out / "record.md").write_text("\n".join(record) + "\n")
        shutil.rmtree(agent, ignore_errors=True)
        return f"{name}: {seconds}s, {len(commands)} calls, {len(errors)} failed -> {out / 'record.md'}"
    finally:
        box.stop()
        shutil.rmtree(folder, ignore_errors=True)


def main():
    args = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    args.add_argument("jobs", nargs="*")
    args.add_argument("--model", help="the model the agent under test uses")
    args.add_argument("--list", action="store_true")
    args.add_argument("--parallel", type=int, default=4)
    args.add_argument("--out", type=Path, help="where the records go")
    given = args.parse_args()
    if given.list:
        for name, job in jobs.JOBS.items():
            print(f"{name:18} {job['say']}")
        return
    if not given.model:
        args.error("say which --model")
    unknown = [n for n in given.jobs if n not in jobs.JOBS]
    if unknown:
        args.error(f"no job {', '.join(unknown)}")
    if not BINARY.is_file() or not shutil.which("claude"):
        args.error("needs target/debug/trine (`cargo build`) and `claude` on PATH")
    out = given.out or Path(tempfile.mkdtemp(prefix="trine-trials-"))
    with concurrent.futures.ThreadPoolExecutor(given.parallel) as pool:
        running = {pool.submit(run, n, jobs.JOBS[n], given.model, out): n for n in given.jobs or jobs.JOBS}
        for done in concurrent.futures.as_completed(running):
            try:
                print(done.result(), flush=True)
            except Exception as error:
                print(f"{running[done]}: the trial itself failed: {error!r}", flush=True)


if __name__ == "__main__":
    main()
