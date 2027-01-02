"""The whole of Trine on a real box, used the way an agent uses it. `tests/apps.sh engine` runs this."""
import json, os, socket, subprocess, sys, time

from decision import decision

NAME = "notes"
FILE = """
name = "notes"
title = "Notes"
about = "A page that keeps a line for each start."
memory = "%(memory)s"
disk = "64M"
[web]
port = 80
health = "/log.txt"
[services.web]
image = "%(image)s"
command = ["sh", "-c", "cd /usr/share/nginx/html; %(command)s"]
data = ["/usr/share/nginx/html"]
ready = 80
"""
GOOD = "echo %s >> log.txt; sync; exec nginx -g 'daemon off;'"
# The agent runs as this user, whom the owner lets in.
NOBODY = 65534
started = time.time()


def ok(true, what):
    print(f"{'ok' if true else 'FAILED'}: {what} ({time.time() - started:.0f}s)", flush=True)
    if not true:
        trine("changes")
        trine("status")
        sys.exit(1)


def wait(what, done, seconds=150):
    until = time.time() + seconds
    while not done() and time.time() < until:
        time.sleep(1)
    ok(done(), what)


def ask(token="", **request):
    with socket.socket(socket.AF_UNIX) as s:
        os.seteuid(NOBODY)
        s.connect("/run/trine/engine.sock")
        os.seteuid(0)
        s.sendall((json.dumps({"token": token, "agent": "test", "request": request}) + "\n").encode())
        return json.loads(s.makefile().readline())


def trine(*args):
    run = subprocess.run(["trine", *args], capture_output=True, text=True, user=NOBODY)
    print("  $ trine", *args, "\n   ", (run.stdout + run.stderr).strip().replace("\n", "\n    "), flush=True)
    # A separate authenticated owner verifies the expected fixture action. The
    # process running as the agent never gets the password or approval token.
    if run.returncode == 3 or ("--no-wait" in args and run.returncode == 0):
        change_id = ask(op="changes", limit=1)["changes"][0]["id"]
        change = ask(op="change", id=change_id)
        if change["state"] == "waiting":
            result = ask(owner, **decision(change, args, {}))
            if result.get("state") not in ("running", "done", "rolled_back", "failed"):
                raise RuntimeError("The fixture owner could not confirm the expected change")
        if "--no-wait" not in args:
            if args[0] == "wait":
                raise RuntimeError("The reviewed change still needs a decision")
            return trine("wait", str(change_id))
    return run.returncode


def apply(text, *args, memory="128M"):
    image = next(f"{name}@{digest}" for name, digest in json.load(open("pulled/refs.json")).items())
    with open("/tmp/app.toml", "w") as f:
        f.write(FILE % {"image": image, "command": text, "memory": memory})
    code = trine("apply", "/tmp/app.toml", "--why", "Testing", *args)
    while code == 5:  # Still going after the time that one command may take.
        code = trine("wait", str(ask(op="changes", limit=1)["changes"][0]["id"]))
    return code


def log():
    command = ["curl", "-s", "--max-time", "20", "-H", "Host: notes.localhost:7474", "http://127.0.0.1:7474/log.txt"]
    return subprocess.run(command, capture_output=True, text=True).stdout.split()


def healthy():
    try:
        return next(a["health"] for a in ask(op="status")["apps"] if a["name"] == NAME) == "healthy"
    except (OSError, ValueError, KeyError, StopIteration):
        return False


def sh(command):
    return subprocess.run(command, shell=True, capture_output=True, text=True).stdout.strip()


def pid():
    return sh(f"systemctl show -P MainPID trine-app@{NAME}")


wait("the engine listens", lambda: os.path.exists("/run/trine/engine.sock"), 30)
# The engine deletes images that no app uses, so they come after its first look around.
time.sleep(3)
subprocess.run(["mountpoint", "-q", "/var/lib/trine/image-store"], check=True)
subprocess.run(["cp", "-r", "pulled/state/images", "/var/lib/trine/image-store/"], check=True)
code = sh("trine setup-code").split()[0]
owner = ask(op="set_up", code=code, password="correct horse battery")["token"]
ask(owner, op="let_in")
os.environ["TRINE_SOCKET"] = "/run/trine/engine.sock"

ok(apply(GOOD % "one") == 0, "an agent installs an app")
ok(log() == ["one"], "its page is on the web server")

ok(trine("backup-to", "/share/backup", "--why", "Testing") == 0, "backups have a place")
wait("everything is backed up at once", lambda: ask(op="status")["backup"]["last_good"])
wait("the app is back after its backup", healthy)
ok(log()[0] == "one", "with its data")

before = log()
ok(apply(GOOD % "two", memory="160M") == 0, "an update works")
ok(log() == before + ["two"], "and keeps the data")
last = ask(op="changes", app=NAME)["changes"][0]["id"]
ok(trine("undo", str(last), "--why", "Testing") == 0, "it is undone")
ok(log() == before + ["one"], "with the data from before it")

before = log()
if "--long" in sys.argv:
    ok(apply("echo damaged > log.txt; sync; exit 1") == 4, "a bad update is put back")
    ok(log() == before + ["one"], "with its data intact")
    before = log()

vm = pid()
sh("systemctl kill -s KILL trine-engine")
wait("the engine comes back", healthy, 60)
ok(pid() == vm and log() == before, "the app didn't notice that the engine ended")

trine("restart", NAME, "--why", "Testing", "--no-wait")
time.sleep(2)
sh("systemctl kill -s KILL trine-engine")
wait("the engine finishes a change that it was killed in", lambda: healthy() and ask(op="changes", app=NAME)["changes"][0]["state"] in ("done", "rolled_back"))
ok(log()[: len(before)] == before, "with the data intact")

app = ask(op="app", app=NAME)
copies = [c for c in app["copies"] if c["change"] is None]
print("  copies:", app["copies"])
ok(trine("restore", NAME, copies[-1]["id"], "--why", "Testing") in (0, 5), "a backup is restored")
wait("the app is well", healthy)
ok(log() == ["one", "one"], "with the data of that time")

before = log()
sh(f"systemctl kill -s KILL trine-app@{NAME}")
wait("a VM that is killed", lambda: not healthy(), 30)
wait("is started again", healthy)
ok(log()[: len(before)] == before, "with its data")

before = log()
sh("systemctl stop trine-engine trine-web trine-proxy 'trine-app@*'")
sh("rm -rf /run/trine /run/systemd/system/trine-app@*; systemctl daemon-reload")
sh("systemd-tmpfiles --create folders.conf; systemctl start trine-proxy trine-web trine-engine")
wait("after everything was restarted the app comes back", healthy)
ok(log() == before + ["one"], "with its data")
