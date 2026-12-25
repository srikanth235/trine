"""Standalone integration on a disposable root host, never against the installed instance."""

import argparse
import base64
import errno
import hashlib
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


def change(action, *, backup_password=None, **args):
    reason = "Standalone integration test."
    if action in ("pair", "show_secret", "show_backup_password"):
        x = api("propose", action=dict(do=action, **args), reason=reason)
    else:
        mcp("preview", do=action, **args)
        x = mcp(action, why=reason, **args)
        assert x["by"]["is"] == "agent"
    if x["state"] == "waiting":
        answers = {}
        if backup_password is not None:
            key, = x["preview"]["asks"]
            answers[key] = backup_password
        x = api("approve", id=x["id"], secrets=answers)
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


def categories(add=None):
    password = change("show_secret", app="miniflux", secret="admin")["told"]["text"]
    auth = "Basic " + base64.b64encode(("admin:" + password).encode()).decode()
    return request("/v1/categories", "POST" if add else "GET",
                   {"title": add} if add else None, auth, "miniflux.")


def disk_probe(mib):
    data = Path(os.environ["TRINE_DATA_DIR"]) / "apps/miniflux/data"
    assert data.is_mount(), "Expected a dedicated mounted filesystem"
    info = os.statvfs(data)
    assert (mib * 0.8) < (info.f_blocks * info.f_frsize / 2**20) <= mib
    # Ask the filesystem for more than the entire quota without writing zeros
    # or allowing any partial file to survive the test.
    with tempfile.TemporaryFile(dir=data) as probe:
        try:
            os.posix_fallocate(probe.fileno(), 0, (mib + 1) << 20)
        except OSError as exc:
            assert exc.errno == errno.ENOSPC
        else:
            raise AssertionError("The filesystem allowed a write beyond the disk limit")
    state = mcp("readiness")
    assert state["apps"]["miniflux"]["requested_disk_mib"] == mib
    # Check the actual service sees the same block count as the host mount.
    fingerprint = hashlib.sha256(os.fsencode(os.environ["TRINE_DATA_DIR"])).hexdigest()[:16]
    db = f"trine-{fingerprint}.miniflux.db"
    rows = subprocess.check_output([state["runtime"], "exec", db, "df", "-Pk", "/var/lib/postgresql"],
                                   text=True, timeout=15)
    assert int(rows.splitlines()[-1].split()[1]) == info.f_blocks * info.f_frsize // 1024
    print(f"Verified {mib} MiB limit inside PostgreSQL and ENOSPC on its filesystem.", flush=True)


def install():
    file = mcp("catalog", name="miniflux")["file"].replace('disk = "4G"', 'disk = "512M"')
    change("apply", file=file)
    return file


def apps():
    name = "miniflux"
    # Model an upgrade from the original unbounded kept-folder layout.
    marker = Path(os.environ["TRINE_DATA_DIR"]) / "apps/miniflux/data/db/var/lib/postgresql/.legacy"
    marker.parent.mkdir(parents=True, mode=0o700)
    # The old root-entrypoint mount was traversable by PostgreSQL after
    # dropping privileges. A root-only 0700 mount would never have worked.
    marker.parent.chmod(0o755)
    marker.write_text("older data")
    marker.chmod(0o640)
    os.chown(marker, 999, 999)
    file = install()
    try:
        assert marker.read_text() == "older data"
        categories("Family records")
        disk_probe(512)
        change("apply", file=file.replace('disk = "512M"', 'disk = "768M"'))
        disk_probe(768)
        try:
            mcp("preview", do="apply", file=file)
        except RuntimeError as error:
            assert "only grow" in str(error)
        else:
            raise AssertionError("Preview accepted shrinking a live disk")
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
        assert marker.read_text() == "older data"
        st = marker.stat()
        assert (st.st_uid, st.st_gid, st.st_mode & 0o777) == (999, 999, 0o640)
        print("Verified legacy data and PostgreSQL records through upgrade and restart.", flush=True)
    finally:
        change("stop", app=name)
    assert not (Path(os.environ["TRINE_DATA_DIR"]) / "apps/miniflux/data").is_mount()


def set_up(child=None):
    global session, agent_key
    # A replacement host must never receive the previous owner or device token.
    session = agent_key = ""
    for _ in range(100):
        if child is not None and child.poll() is not None:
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
    return ready


def verify(child, data, with_apps):
    ready = set_up(child)
    assert not ready["simulated"] and not ready["systemd"]
    print("MCP reports", ready["runtime"], ready["copy_format"], flush=True)
    if with_apps:
        assert ready["shared_host_kernel"] and ready["disk_limit_enforced"] and ready["quota_ready"]
        assert set(ready["restore_formats"]) == {"ext4", "volume_tar"}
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
