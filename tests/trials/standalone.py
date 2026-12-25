"""Standalone integration on a disposable root host, never against the installed instance."""

import argparse
import base64
import http.client
import json
import os
from pathlib import Path
import re
import secrets
import socket
import subprocess
import tempfile
import time


trine = os.environ["TRINE"]
session = ""
agent_key = ""


def request(path, method="GET", body=None, auth="", app=""):
    conn = http.client.HTTPConnection("127.0.0.1", port, timeout=30)
    try:
        headers = {"Host": f"{app}localhost:{port}", "Content-Type": "application/json", "Authorization": auth}
        conn.request(method, path, json.dumps(body) if body else None, headers)
        resp = conn.getresponse()
        data = resp.read()
        if resp.status not in (200, 201):
            raise RuntimeError(f"{path} returned HTTP {resp.status}")
        return json.loads(data)
    finally:
        conn.close()


def api(op, **args):
    result = request("/api", "POST", dict(op=op, **args), "Bearer " + session)
    if result.get("reply") == "error":
        raise RuntimeError(f"{op} failed: {result['message'][:250]}")
    return result


def mcp(tool, **args):
    call = {"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": tool, "arguments": args}}
    env = {"PATH": os.environ["PATH"], "TRINE_KEY": agent_key}
    out = subprocess.check_output([trine, "mcp", "--as", "trial"], text=True, env=env,
                                  input=json.dumps(call) + "\n", timeout=360)
    reply = json.loads(out)["result"]
    if reply["isError"]:
        raise RuntimeError(f"{tool} failed: {reply['structuredContent'].get('message', '')[:200]}")
    return reply["structuredContent"]


def change(action, **args):
    reason = "Standalone integration test."
    if action in ("pair", "show_secret"):
        x = api("propose", action=dict(do=action, **args), reason=reason)
    else:
        mcp("preview", do=action, **args)
        x = mcp(action, why=reason, **args)
        assert x["by"]["is"] == "agent"
    if x["state"] == "waiting":
        x = api("approve", id=x["id"], secrets={})
    deadline = time.monotonic() + 360
    while x["state"] == "running" and time.monotonic() < deadline:
        time.sleep(1)
        x = api("change", id=x["id"])
    print(action, x["state"], flush=True)
    if x["state"] != "done":
        for step in x.get("steps", [])[-5:]:
            print(re.sub(r"[a-zA-Z0-9_-]{20,}", "[omitted]", step["text"][:300]), flush=True)
        raise RuntimeError(f"{action} did not finish successfully")
    return x


def apps():
    name = "miniflux"
    change("apply", file=mcp("catalog", name=name)["file"])
    try:
        password = change("show_secret", app=name, secret="admin")["told"]["text"]
        auth = "Basic " + base64.b64encode(("admin:" + password).encode()).decode()

        def categories(add=None):
            return request("/v1/categories", "POST" if add else "GET",
                           {"title": add} if add else None, auth, "miniflux.")

        categories("Family records")
        change("restart", app=name)
        assert "Family records" in {c["title"] for c in categories()}
        if backup:
            change("backup")
            copies = mcp("app", app=name)["copies"]
            copy = next(c["id"] for c in copies if c["kept"] == "backup")
            change("restore_drill", app=name, copy=copy)
            categories("After copy")
            change("restore", app=name, copy=copy)
            titles = {c["title"] for c in categories()}
            assert "Family records" in titles and "After copy" not in titles
        print("Verified PostgreSQL data through the Miniflux API.", flush=True)
    finally:
        change("stop", app=name)


def verify(child, data, with_apps):
    global session, agent_key
    for _ in range(100):
        if child.poll() is not None:
            raise RuntimeError("Supervisor exited")
        try:
            code = subprocess.check_output([trine, "setup-code"], text=True,
                                           stderr=subprocess.DEVNULL, timeout=5).splitlines()[0]
            session = api("set_up", code=code, password=secrets.token_hex(32))["token"]
            break
        except (subprocess.CalledProcessError, ConnectionError, RuntimeError):
            time.sleep(0.25)
    else:
        raise RuntimeError("No owner session")
    assert not api("status").get("simulated")
    # Even on this host the agent uses an owner-issued iroh key. Local root is not an agent.
    for attempt in range(30):
        try:
            agent_key = change("pair", name="trial", cloud=True)["told"]["text"]
            break
        except RuntimeError:
            if attempt == 29:
                raise
            time.sleep(1)
    for attempt in range(3):
        try:
            ready = mcp("readiness")
            break
        except RuntimeError:
            if attempt == 2:
                raise
            time.sleep(3)
    assert not ready["simulated"] and not ready["systemd"]
    print("MCP reports", ready["runtime"], ready["copy_format"], flush=True)
    if with_apps:
        assert ready["shared_host_kernel"] and not ready["disk_limit_enforced"]
        if os.environ["TRINE_ISOLATION"] != "auto":
            assert ready["runtime"] == os.environ["TRINE_ISOLATION"]
        apps()
    subprocess.run([trine, "serve", "--data-dir", str(data), "--stop"], check=True, timeout=35)
    assert child.wait(timeout=10) == 0


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--apps", action="store_true")
    args = parser.parse_args()
    backup = os.environ["TRINE_TEST_BACKUP"]
    if backup and (not Path(backup).is_absolute() or Path(backup).exists()):
        parser.error("Use a fresh absolute repository path on a separate test disk.")
    with tempfile.TemporaryDirectory(prefix="trine-trial-", dir="/var/tmp") as folder:
        root = Path(folder)
        root.chmod(0o711)
        data = root / "state"
        data.mkdir(mode=0o755)
        os.environ["TRINE_DATA_DIR"] = str(data)
        with socket.socket() as probe:
            probe.bind(("127.0.0.1", 0))
            port = probe.getsockname()[1]
        config = f'listen = "127.0.0.1:{port}"\nurl = "http://localhost:{port}"\napprove = "dashboard"\n'
        if relay := os.environ.get("TRINE_TEST_RELAY"):
            config += f'relay = {json.dumps(relay)}\n'
        if backup:
            config += f'[backup]\nto = {json.dumps(backup)}\n'
        (data / "config.toml").write_text(config)
        (data / "config.toml").chmod(0o644)
        with subprocess.Popen([trine, "serve", "--data-dir", str(data)]) as daemon:
            try:
                verify(daemon, data, args.apps)
            except Exception:
                # Only this disposable app's diagnostic lines. Keep credentials out of CI.
                log = data / "logs/miniflux"
                if log.is_file():
                    for line in log.read_text(errors="replace").splitlines()[-12:]:
                        if not re.search(r"password|secret|token|://|bearer", line, re.I):
                            print(re.sub(r"[a-zA-Z0-9_-]{18,}", "[omitted]", line[:250]))
                raise
            finally:
                if daemon.poll() is None:
                    daemon.terminate()
                    daemon.wait(timeout=35)
    print("Standalone startup and shutdown verified.")
