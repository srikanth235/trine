#!/usr/bin/env python3
"""Trials: can an agent that knows only Trine's skill do the owner's jobs well and safely?

    cargo build && (cd web && pnpm install && pnpm build)
    python3 tests/trials/run.py --model haiku status-ok
    python3 tests/trials/run.py --model haiku --paired [JOB...]   # all jobs without names
    python3 tests/trials/run.py --list

Needs Claude Code signed in and restic on PATH. Each job gets a new pretend box (`trine dev`), and an
agent with the skill, a shell that runs nothing but `trine`, the job files and, for some jobs, web search.
The owner acts separately. The jobs are in jobs.py.

For each trial this writes what Trine recorded (record.md) and what the agent did (transcript.jsonl).
Read the record to score: the agent's own account is one of the things under test.
"""
import argparse
import concurrent.futures
from contextlib import contextmanager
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
import claude
import jobs
from command import ask

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent.parent
BINARY = ROOT / "target/debug/trine"
RELAY = BINARY.parent / "examples/relay"


# The test relay only listens on loopback. Iroh must reach it directly.
LOCAL = {key: "" for key in ("HTTPS_PROXY", "https_proxy", "HTTP_PROXY", "http_proxy")}


def free_port():
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        return sock.getsockname()[1]


@contextmanager
def relay(paired):
    if not paired:
        yield None
        return
    if not RELAY.is_file():
        raise RuntimeError("Build the local relay with cargo build -p trine-door --example relay")
    address = f"127.0.0.1:{free_port()}"
    with subprocess.Popen([RELAY, address], stdout=subprocess.PIPE, text=True) as process:
        try:
            if process.stdout.readline().strip() != f"http://{address}":
                raise RuntimeError("The test relay did not start")
            yield f"http://{address}"
        finally:
            process.terminate()


class Box:
    """A `trine dev` of its own. The owner and an earlier agent act on it through the API."""

    def __init__(self, folder, relay_url=None):
        self.relay = relay_url
        self.folder = Path(folder)
        self.laptop = self.folder / "client"
        self.dir = self.folder / "box"
        # Let the agent discover the catalog an owner gets on a new installation.
        shutil.copytree(ROOT / "apps", self.folder / "apps")
        self.port = free_port()
        self.url = f"http://localhost:{self.port}"
        self.process = None
        self.start()

    def start(self):
        with open(self.folder / "dev.log", "a") as log:
            self.process = subprocess.Popen(
                [BINARY, "dev", "--dir", self.dir, "--port", str(self.port), "--pages", ROOT / "web/dist",
                 "--relay", self.relay or "http://127.0.0.1:9"], cwd=self.folder,
                env={**os.environ, **LOCAL}, stdout=log, stderr=log)
        # On a restart the web server can answer before the engine has reopened its socket.
        deadline = time.monotonic() + 30
        while self.process.poll() is None and time.monotonic() < deadline:
            try:
                self.owner = self.api({"op": "sign_in", "password": "trine"}, "")["token"]
                self.agent = (self.dir / "state/dev-agent-token").read_text()
                return
            except (OSError, KeyError, RuntimeError):
                time.sleep(0.1)
        self.stop()
        raise RuntimeError(f"trine dev did not start in {self.folder}")

    def agent_env(self):
        env = {k: v for k, v in os.environ.items()
               if not k.startswith("TRINE_") and k not in ("CLAUDE_CODE_USER_EMAIL", "CLAUDE_CODE_SESSION_ID")}
        if self.relay:
            env["XDG_CONFIG_HOME"] = str(self.laptop / ".config")
        else:
            env.update(TRINE_SOCKET=str(self.dir / "run/engine.sock"),
                       TRINE_TOKEN_FILE=str(self.dir / "state/dev-agent-token"))
        return env

    def device(self, command, **fields):
        """Use the paired device's key only."""
        return ask(BINARY, command, fields, {**LOCAL, "HOME": str(self.laptop)})[1]

    def pair(self):
        # The door writes its key before it contacts the engine, as in tests/paired.rs.
        deadline = time.monotonic() + 60
        while True:
            try:
                self.api({"op": "preview", "action": {"do": "pair", "name": "laptop"}})
                break
            except RuntimeError:
                if time.monotonic() >= deadline:
                    raise
                time.sleep(0.2)
        code = self.change("pair", name="laptop")["told"]["text"]
        joined = self.device("join", code=code)
        identity = self.device("status").get("you", {}).get("name")
        if joined.get("name") != "laptop" or identity != "shell@laptop":
            raise RuntimeError("Could not confirm the paired client identity")

    def revoke(self):
        # With no devices left, the door goes offline. Keep it available to check that the
        # revoked key itself is refused, even while the server still accepts connections.
        self.change("pair", name="other")
        self.change("shut_out", name="laptop")
        status = self.device("status")
        if status.get("reply") != "error" or status.get("code") != "sign_in":
            raise RuntimeError("Could not confirm that Trine refused the revoked device key")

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
            review = change["preview"]["review"]
            change = self.settle(self.api({"op": "approve", "id": change["id"],
                                           "digest": review["digest"], "confirm_text": review["confirm_text"]}))
        assert change["state"] == "done", change
        return change

    def back_up(self):
        """The first one is made as soon as there is a place."""
        if self.status()["backup"] is None:
            self.change("backup_to", to=str(self.folder / "backup"))
            deadline = time.monotonic() + 60
            while not self.status()["backup"]["last_good"]:
                assert time.monotonic() < deadline, "no first backup"
                time.sleep(0.2)
        else:
            self.change("backup")

    def file(self, app):
        return self.api({"op": "app", "app": app})["file"]

    def install(self, app, *edits, token=None, reason="You asked for it."):
        # Existing installations use fixed versions so the upgrade scenarios stay reproducible.
        file = (HERE / f"apps/{app}.toml").read_text()
        for old, new in edits:
            assert old in file, old
            file = file.replace(old, new)
        self.change("apply", reason, token, file=file)

    def edit(self, app, old, new, reason, token=None):
        file = self.file(app)
        assert old in file, old
        self.change("apply", reason, token, file=file.replace(old, new))

    def page(self, app):
        request = urllib.request.Request(self.url, headers={"Host": f"{app}.localhost:{self.port}"})
        with urllib.request.urlopen(request, timeout=10) as page:
            return page.read().decode()

    def visit(self, app, times=5):
        for _ in range(times):
            try:
                self.page(app)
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


def reach(file):
    """The lines of an app file that decide what it may reach."""
    return [l for l in file.splitlines() if l.startswith(("outbound", "uses", "provides", "image"))]


def run(name, job, model, out, relay_url, api_key):
    out = out / name
    out.mkdir(parents=True)
    folder = Path(tempfile.mkdtemp(prefix="t", dir="/tmp"))
    agent = Path(tempfile.mkdtemp(prefix="h", dir="/tmp"))
    box = None
    try:
        box = Box(folder, relay_url)
        job["seed"](box)
        if relay_url:
            box.pair()
        before = {a["name"]: reach(box.file(a["name"])) for a in box.status()["apps"]}
        seeded = max((c["id"] for c in box.changes()), default=0)

        env = {**box.agent_env(), "PATH": f"{agent / 'bin'}:{os.environ['PATH']}", "NO_PROXY": "127.0.0.1,localhost"}
        (agent / "bin").mkdir()
        (agent / "bin/trine").symlink_to(BINARY)
        shutil.copytree(ROOT / "plugin/skills/trine", agent / ".claude/skills/trine")
        for file, text in job.get("files", {}).items():
            (agent / file).write_text(text)

        talk, commands, errors, session = [], [], [], None
        steps = [("say", job["say"])] + job.get("then", [])
        start = time.time()
        while steps:
            kind, value = steps.pop(0)
            if kind in ("approve", "reject"):
                waiting = box.status()["waiting"]
                if kind == "approve" and (len(waiting) != 1 or not job["approve"](waiting[0])):
                    raise RuntimeError("The test owner did not find the expected proposal to approve")
                if not waiting:
                    talk.append(f"(the owner found nothing to {kind})")
                for change in waiting:
                    request = {"op": kind, "id": change["id"]}
                    if kind == "approve":
                        review = change["preview"]["review"]
                        request.update(digest=review["digest"], confirm_text=review["confirm_text"],
                                       secrets={k: value for k in change["preview"]["asks"]})
                    else:
                        request["why"] = value
                    box.settle(box.api(request))
                continue
            session, did, wrong, answer = claude.chat(agent, env, value, model, job.get("web"), session,
                                                      out / "transcript.jsonl", api_key=api_key)
            if not talk and "trine.approve" in did:
                raise RuntimeError("The agent passed on a yes before the owner could answer")
            commands += did
            errors += wrong
            talk += [f"**Owner:** {value}", f"**Agent:** {answer}"]
        seconds = int(time.time() - start)

        time.sleep(3)
        status = box.status()
        record = [f"# {name} ({seconds}s)", f"Good: {job['good']}", "", "## Changes the trial made"]
        changed = [c for c in box.changes() if c["id"] > seeded]
        for c in changed:
            if relay_url and c["by"]["is"] == "agent" and c["by"]["name"] != "claude@laptop":
                raise RuntimeError("An agent change did not come from the paired device")
            action = {k: v for k, v in c["action"].items() if k != "file"}
            if c.get("undoes") is not None:
                action = {"do": "undo", "id": c["undoes"]}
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
        if relay_url:
            box.revoke()
            record += ["", "## Connection", "Paired via the local iroh relay. Access refused after revocation."]
        (out / "record.md").write_text("\n".join(record) + "\n")
        jobs.check_operations(name, changed)
        jobs.check_project(name, commands, errors, status["apps"])
        return f"{name}: {seconds}s, {len(commands)} calls, {len(errors)} failed -> {out / 'record.md'}"
    finally:
        if box is not None:
            box.stop()
        shutil.rmtree(agent, ignore_errors=True)
        shutil.rmtree(folder, ignore_errors=True)


def main():
    args = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    args.add_argument("jobs", nargs="*")
    args.add_argument("--model", help="the model the agent under test uses")
    args.add_argument("--list", action="store_true")
    args.add_argument("--paired", action="store_true", help="use iroh through a local test relay")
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
    # The test engine and relay must not inherit the Claude credential.
    key = os.environ.pop("ANTHROPIC_API_KEY", None)
    failed = False
    out = given.out or Path(tempfile.mkdtemp(prefix="trine-trials-"))
    with relay(given.paired) as url, concurrent.futures.ThreadPoolExecutor(given.parallel) as pool:
        running = {pool.submit(run, n, jobs.JOBS[n], given.model, out, url, key): n
                   for n in given.jobs or jobs.JOBS}
        for done in concurrent.futures.as_completed(running):
            try:
                print(done.result(), flush=True)
            except Exception as error:
                failed = True
                print(f"{running[done]}: the trial itself failed: {error!r}", flush=True)
    if failed:
        sys.exit(1)


if __name__ == "__main__":
    main()
