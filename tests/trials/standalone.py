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
import shutil
import socket
import subprocess
import tempfile
import time
import tomllib

import command
import home_network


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


def ask(name, /, **args):
    """What an agent gets from a command, with the key of a cloud session."""
    env = {"PATH": os.environ["PATH"], "TRINE_KEY": agent_key}
    refused, answer = command.ask(trine, name, args, env, timeout=360)
    if refused or answer.get("reply") == "error":
        raise RuntimeError(f"{name} failed: {answer.get('message', '')[:200]}")
    return answer


def change(action, *, typed=(), expected="done", owner=False, **args):
    reason = "Standalone integration test."
    if owner or action in ("pair", "show_secret", "show_backup_password"):
        x = api("propose", action=dict(do=action, **args), reason=reason)
    else:
        ask(action, preview=True, **args)
        x = ask(action, why=reason, **args)
        assert x["by"]["is"] == "agent"
    if action == "storage_quota" and not owner:
        assert x["state"] == "waiting" and not x.get("allows"), x["state"]
    if x["state"] == "waiting":
        review = x["preview"]["review"]
        x = api("approve", id=x["id"], secrets=dict(typed), digest=review["digest"],
                confirm_text=review["confirm_text"])
    deadline = time.monotonic() + 360
    while x["state"] == "running" and time.monotonic() < deadline:
        time.sleep(1)
        x = api("change", id=x["id"])
    print(action, x["state"], flush=True)
    if x["state"] != expected:
        # A plan only names the change that went wrong.
        for id in [c["id"] for c in reversed(api("changes", limit=2)["changes"])]:
            for step in api("change", id=id)["steps"][-5:]:
                print(re.sub(r"[a-zA-Z0-9_-]{20,}", "[omitted]", f"{id}: {step['text'][:300]}"), flush=True)
        raise RuntimeError(f"{action} did not finish successfully")
    return x


def back_up_to(place, typed=(), **how):
    """Trine makes the first backup in a new place by itself."""
    change("backup_to", to=place, typed=typed, **how)
    deadline = time.monotonic() + 360
    while not api("status")["backup"]["last_good"]:
        newest = api("changes", limit=1)["changes"][0]
        if newest["state"] == "failed" or time.monotonic() > deadline:
            raise RuntimeError("The first backup did not finish successfully")
        time.sleep(1)


def categories(add=None):
    password = change("show_secret", app="miniflux", secret="admin")["told"]["text"]
    auth = "Basic " + base64.b64encode(("admin:" + password).encode()).decode()
    return request("/v1/categories", "POST" if add else "GET",
                   {"title": add} if add else None, auth, "miniflux.")


def container_name(app, service):
    fingerprint = hashlib.sha256(os.fsencode(os.environ["TRINE_DATA_DIR"])).hexdigest()[:16]
    return f"trine-{fingerprint}.{app}.{service}"


def inspect_field(runtime, name, field):
    # Never dump Config.Env. It contains database and administrator passwords.
    out = subprocess.check_output([runtime, "inspect", "--format", "{{json ." + field + "}}", name],
                                  text=True, timeout=15)
    return json.loads(out)


def runtime_probe(runtime, name, *, kept=None, extra_tmpfs=()):
    assert runtime in ("docker", "podman")
    assert inspect_field(runtime, name, "HostConfig.ReadonlyRootfs")
    mounts = inspect_field(runtime, name, "Mounts") or []
    assert not any(m["Type"] == "volume" for m in mounts), "Unexpected anonymous volume"
    if kept:
        bind, = [m for m in mounts if m["Destination"] == "/var/lib/postgresql"]
        assert bind["Type"] == "bind" and Path(bind["Source"]).samefile(kept)
    log = inspect_field(runtime, name, "HostConfig.LogConfig")
    options = log.get("Config") or {}
    if runtime == "docker":
        assert log["Type"] == "json-file" and options.get("max-file") == "1"
        assert options.get("max-size") == str(4 << 20)
    else:
        assert log["Type"] == "k8s-file"
        # Podman formats the configured byte count in human-readable units.
        cap = str(options.get("max-size") or log.get("Size", "")).lower().replace(" ", "")
        assert cap in ("4194304", "4194304b", "4mib", "4mb", "4.194mb", "4.194304mb"), cap

    # Check the live mounts, independent of how each CLI represents tmpfs.
    pid = int(inspect_field(runtime, name, "State.Pid"))
    assert pid > 1
    proc = Path(f"/proc/{pid}")
    table = {}
    for row in (proc / "mountinfo").read_text().splitlines():
        left, right = row.split(" - ", 1)
        fields = left.split()
        table[fields[4]] = right.split()[0], set(fields[5].split(","))
    for target in ("/", "/etc/hosts", "/etc/hostname", "/etc/resolv.conf"):
        assert "ro" in table[target][1], f"Writable container mount at {target}"
    total = 0
    for folder in ("/tmp", "/run", "/var/tmp", *extra_tmpfs, "/dev/shm"):
        fs, flags = table[folder]
        assert fs == "tmpfs" and "rw" in flags, (folder, fs, flags)
        info = os.statvfs(proc / "root" / folder.lstrip("/"))
        size = info.f_blocks * info.f_frsize
        assert size > 0
        if folder == "/dev/shm":
            assert size <= 64 << 20
        else:
            total += size
    assert total <= 96 << 20
    print(f"Verified {name.rsplit('.', 1)[-1]} read-only root, bounded tmpfs and runtime logs.", flush=True)


def scratch_probe(runtime, db, neighbor):
    # Check the mount type and size above before attempting even this bounded write.
    probe = ".trine-" + secrets.token_hex(12)
    tmp = "/tmp/" + probe
    root = "/" + probe
    execute = [runtime, "exec", "--user", "0", db]
    try:
        subprocess.run([*execute, "sh", "-ec", """
            export LC_ALL=C
            if reason=$(touch "$1" 2>&1); then exit 1; fi
            case "$reason" in *"Read-only file system"*) ;; *) exit 2 ;; esac
            if reason=$(dd if=/dev/zero of="$2" bs=1048576 count=97 2>&1); then exit 3; fi
            case "$reason" in *"No space left on device"*) ;; *) exit 4 ;; esac
            test -s "$2"
        """, "probe", root, tmp], timeout=30, check=True)
        if neighbor:
            other = container_name("scratch-neighbor", "worker")
            runtime_probe(runtime, other, extra_tmpfs=("/var/lib/postgresql",))
            subprocess.run([runtime, "exec", other, "sh", "-ec", """
                printf independent > "$1"
                test "$(cat "$1")" = independent
                rm -f "$1"
            """, "probe", tmp], check=True, timeout=15)
            print("A second app can still write with PostgreSQL scratch full.", flush=True)
    finally:
        subprocess.run([*execute, "sh", "-ec", 'rm -f "$1"; if test -e "$2"; then rm "$2"; fi',
                        "cleanup", tmp, root], check=True, timeout=15)
    print("Verified EROFS at / and ENOSPC in /tmp from inside PostgreSQL.", flush=True)


def vault_quota():
    q = ask("readiness")["storage"]["backup"]
    assert q["kind"] == "vault" and q["enforced"] and q["limit_mib"] == q["maximum_mib"] == 256, q
    change("storage_quota", store="vault", expected_mib=256, limit_mib=192)
    for expected, target in [(256, 160), (192, 257), (192, 1)]:
        try:
            ask("storage_quota", preview=True, store="vault", expected_mib=expected, limit_mib=target)
        except RuntimeError as error:
            assert "vault" in str(error).lower(), str(error)
        else:
            raise AssertionError("Vault accepted an unsafe quota")
    assert ask("readiness")["storage"]["backup"]["limit_mib"] == 192
    print("Verified owner approval and vault quota, rejecting stale values and unsafe sizes.", flush=True)


def private_runtime():
    state = Path(os.environ["TRINE_DATA_DIR"])
    store = state / "image-store"
    run = Path(os.environ.get("TRINE_RUN_DIR", state / "run")) / "private-runtime"
    os.environ.update(DOCKER_HOST=f"unix://{run}/docker.sock", DOCKER_CONFIG=str(store / "docker-config"),
                      CONTAINERS_STORAGE_CONF=str(store / "storage.conf"),
                      CONTAINERS_CONF=str(store / "containers.conf"),
                      TMPDIR=str(store / "tmp"), XDG_RUNTIME_DIR=str(run), REGISTRY_AUTH_FILE=str(store / "auth.json"))


def image_quota(ready):
    runtime = ready["runtime"]
    state = Path(os.environ.get("TRINE_DATA_DIR", "/var/lib/trine"))
    store = state / "image-store"
    assert store.is_mount() and store.stat().st_dev != state.stat().st_dev
    if runtime in ("docker", "podman"):
        private_runtime()
        field = "DockerRootDir" if runtime == "docker" else "Store.GraphRoot"
        root = subprocess.check_output([runtime, "info", "--format", "{{." + field + "}}"], text=True).strip()
        assert Path(root).samefile(store / runtime)
    q = ready["storage"]["image_quota"]
    assert q["enforced"] and q["backend"] == "ext4" and q["free_mib"] > 0
    if os.environ.get("TRINE_TEST_IMAGE_PRESSURE") != "1":
        return
    old = q["limit_mib"]
    assert 1024 <= old <= 4096 and (state / "image-store.ext4").stat().st_size == old << 20
    # A disposable mount only. Test a real allocation beyond the entire
    # filesystem, independently of Trine's pull-size estimate.
    with tempfile.TemporaryFile(dir=store) as probe:
        try:
            os.posix_fallocate(probe.fileno(), 0, (old + 1) << 20)
        except OSError as exc:
            assert exc.errno == errno.ENOSPC
        else:
            raise AssertionError("An allocation crossed the image quota")
    change("storage_quota", store="images", expected_mib=old, limit_mib=old + 128)
    now = ask("readiness")["storage"]["image_quota"]
    assert now["enforced"] and now["limit_mib"] == old + 128 and now["usable_mib"] > q["usable_mib"]
    for prev, size in [(old, old + 256), (old + 128, old), (old + 128, old + 129)]:
        try:
            ask("storage_quota", preview=True, store="images", expected_mib=prev, limit_mib=size)
        except RuntimeError as error:
            assert "image" in str(error).lower(), str(error)
        else:
            raise AssertionError("Accepted a stale, shrinking or unaligned image limit")
    print("Verified image filesystem ENOSPC, private approval, growth and stale or unsafe changes.", flush=True)


def disk_probe(mib, *, neighbor=False):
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
    state = ask("readiness")
    assert state["apps"]["miniflux"]["requested_disk_mib"] == mib
    # Check the actual service sees the same block count as the host mount.
    db = container_name("miniflux", "db")
    rows = subprocess.check_output([state["runtime"], "exec", db, "df", "-Pk", "/var/lib/postgresql"],
                                   text=True, timeout=15)
    assert int(rows.splitlines()[-1].split()[1]) == info.f_blocks * info.f_frsize // 1024
    runtime_probe(state["runtime"], db, kept=data / "db/var/lib/postgresql")
    runtime_probe(state["runtime"], container_name("miniflux", "app"))
    scratch_probe(state["runtime"], db, neighbor)
    print(f"Verified {mib} MiB limit inside PostgreSQL and ENOSPC on its filesystem.", flush=True)


def install():
    file = ask("catalog", name="miniflux")["apps"][0]["file"].replace('disk = "4G"', 'disk = "512M"')
    # Nobody is here to sign in with Pocket ID, so Miniflux keeps its own sign-in.
    people = re.compile(r"\[sign_in\]|callbacks|sign_in|OAUTH2_|DISABLE_LOCAL_AUTH")
    file = "".join(line for line in file.splitlines(keepends=True) if not people.match(line))
    change("apply", file=file)
    return file


def check_host_pressure(file):
    ready = ask("readiness")
    policy = ready["storage"]
    assert policy["host_reserve_mib"] == 512
    assert policy["sparse_growth_mib"] > 0 and policy["log_allowance_mib"] > 0
    assert 0 < policy["available_mib"] < ready["free_disk_mib"]
    assert policy["writable_root"] is False and policy["scratch_mib_per_service"] == 96
    assert policy["runtime_log_mib_per_service"] == 4 and policy["log_mib_per_app"] == 8
    assert policy["runtime_available_mib"] > 0
    app = ready["apps"]["miniflux"]
    neighbor = ready["apps"]["scratch-neighbor"]
    assert 0 < neighbor["images_mib"] < app["images_mib"] <= policy["image_limit_mib"]
    assert app["images_mib"] == policy["image_cache_mib"] <= policy["image_cache_limit_mib"]
    assert app["log_mib"] <= 8 and neighbor["log_mib"] <= 8
    # Exceed only the uncommitted space. The existing apps must keep running.
    size = policy["available_mib"] + app["requested_disk_mib"] + 256
    if size <= 2_097_152:
        too_large = file.replace('disk = "512M"', f'disk = "{size}M"')
        for fields in [{"preview": True}, {"why": "Verify admission."}]:
            try:
                ask("apply", file=too_large, **fields)
            except RuntimeError as error:
                assert "reserve" in str(error), str(error)[:200]
            else:
                raise AssertionError(f"An overcommitted disk was accepted with {fields}")
        assert ask("app", app="miniflux")["app"]["requested_disk_mib"] == 512
        assert "Family records" in {c["title"] for c in categories()}
        print("Rejected overcommit before stopping the app. Shared image counted once.", flush=True)


def check_backup_pressure():
    # Opt in only on an isolated small test filesystem. Never fill the
    # server disk or a normal backup target.
    folder = Path(backup).parent
    assert folder.is_mount() and folder.stat().st_dev != Path("/").stat().st_dev
    info = os.statvfs(folder)
    assert info.f_frsize * info.f_blocks <= 3 << 30
    initial = ask("readiness")["storage"]["backup"]
    assert initial["ready"] and initial["app_write_limit_mib"] > 0
    leave = (initial["repository_reserve_mib"] - 16) << 20
    with tempfile.TemporaryFile(dir=folder) as f:
        os.posix_fallocate(f.fileno(), 0, info.f_frsize * info.f_bavail - leave)
        low = ask("readiness")["storage"]["backup"]
        assert low["ready"] is False and low["reason"]
        assert any("Backups can't go to" in issue["text"] for issue in ask("status")["problems"])
        result = change("backup", expected="failed")
        assert not any("Stopping" in step["text"] for step in result["steps"])
        assert "Family records" in {c["title"] for c in categories()}
    assert ask("readiness")["storage"]["backup"]["ready"]
    print("Backup reserve refused a new write without stopping the source.", flush=True)


# Wait until the collector has attached before emitting exactly 11 MiB
# of synthetic 1024-byte lines. No credentials or app data are logged.
LOG_WORKER = r"""
echo trine-log-ready
i=0
while [ ! -f /tmp/trine-log-start ] && [ "$i" -lt 180 ]; do
    sleep 1
    i=$((i+1))
done
test -f /tmp/trine-log-start
awk 'BEGIN { for (i=0; i<11264; i++) printf "trine-probe %1011d\n", i }'
touch /tmp/trine-log-done
exec sleep 600
"""


def log_probe(runtime):
    worker = container_name("scratch-neighbor", "worker")
    log = Path(os.environ["TRINE_DATA_DIR"]) / "logs/scratch-neighbor"

    def contains(expected):
        for path in (log, log.with_suffix(".old")):
            try:
                with path.open("rb") as file:
                    data = file.read((4 << 20) + 1)
            except FileNotFoundError:
                continue
            assert len(data) <= 4 << 20, "Overflowed Trine log file"
            if expected in data:
                return True
        return False

    def wait_for(ready, description):
        deadline = time.monotonic() + 60
        while not ready():
            if time.monotonic() >= deadline:
                raise AssertionError(description)
            time.sleep(0.25)

    wait_for(lambda: contains(b"[worker] trine-log-ready"), "No log follower")
    pid = int(inspect_field(runtime, worker, "State.Pid"))
    done = Path(f"/proc/{pid}/root/tmp/trine-log-done")
    subprocess.run([runtime, "exec", worker, "touch", "/tmp/trine-log-start"],
                   check=True, timeout=15)
    wait_for(done.is_file, "Log worker did not drain the controlled burst")
    wait_for(lambda: contains(b"trine: log rate limit reached"), "No log rate-limit event")
    assert contains(b"[worker] trine-probe")
    files = list(log.parent.glob("scratch-neighbor*"))
    assert files and set(files) <= {log, log.with_suffix(".old")}
    assert all(p.stat().st_size <= 4 << 20 for p in files)
    print("Verified bounded Trine logs after an 11 MiB burst.", flush=True)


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
        # Reuse the cached database image with no kept paths. Its Dockerfile
        # VOLUME must be temporary, and it must have its own scratch space.
        image = tomllib.loads(file)["services"]["db"]["image"]
        change("apply", file=f"""
            name = "scratch-neighbor"
            title = "Scratch isolation"
            about = "Checks temporary storage isolation on this test host."
            memory = "96M"
            disk = "32M"
            [services.worker]
            image = {json.dumps(image)}
            command = ["sh", "-ec", {json.dumps(LOG_WORKER)}]
        """)
        try:
            log_probe(ask("readiness")["runtime"])
            disk_probe(512, neighbor=True)
            check_host_pressure(file)
        finally:
            change("remove", app="scratch-neighbor")
        change("apply", file=file.replace('disk = "512M"', 'disk = "768M"'))
        disk_probe(768)
        try:
            ask("apply", preview=True, file=file)
        except RuntimeError as error:
            assert "only grow" in str(error)
        else:
            raise AssertionError("Preview accepted shrinking a live disk")
        change("restart", app=name)
        assert "Family records" in {c["title"] for c in categories()}
        if backup:
            pressure = os.environ.get("TRINE_TEST_BACKUP_PRESSURE") == "1"
            # Trine makes the good snapshot by itself, so the agent still has its one of this hour.
            back_up_to(backup)
            if pressure:
                check_backup_pressure()
            copies = ask("app", app=name)["copies"]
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
            ready = ask("readiness")
            break
        except RuntimeError:
            if attempt == 2:
                raise
            time.sleep(3)
    return ready


def restart_with_active_app(child, data, runtime, env):
    """A fresh supervisor has to find the same private daemon and kept filesystem."""
    name = "miniflux"
    change("start", app=name)
    db = container_name(name, "db")
    pid = inspect_field(runtime, db, "State.Pid")
    assert int(pid) > 0
    quota = ask("readiness")["storage"]["image_quota"]["limit_mib"]
    argv = [trine, "serve", "--data-dir", str(data)]
    subprocess.run([*argv, "--stop"], check=True, timeout=35)
    assert child.wait(timeout=10) == 0
    assert inspect_field(runtime, db, "State.Pid") == pid
    with subprocess.Popen(argv, env=env) as replacement:
        try:
            for _ in range(60):
                assert replacement.poll() is None
                try:
                    state = ask("readiness")
                    break
                except RuntimeError:
                    time.sleep(1)
            else:
                raise RuntimeError("Could not reconnect after a supervisor restart")
            q = state["storage"]["image_quota"]
            assert q["enforced"] and q["limit_mib"] == quota
            assert "Family records" in {c["title"] for c in categories()}
            assert inspect_field(runtime, db, "State.Pid") == pid
            subprocess.run([*argv, "--stop", "--apps"], check=True, timeout=90)
            assert replacement.wait(timeout=10) == 0
        finally:
            if replacement.poll() is None:
                replacement.terminate()
                replacement.wait(timeout=35)
    print("Verified image quota and live PostgreSQL PID across supervisor restart.", flush=True)


def verify(child, data, with_apps):
    env = os.environ.copy()
    ready = set_up(child)
    assert not ready["simulated"] and not ready["systemd"]
    print("The server reports", ready["runtime"], ready["copy_format"], flush=True)
    image_quota(ready)
    if with_apps:
        assert ready["shared_host_kernel"] and ready["disk_limit_enforced"] and ready["quota_ready"]
        assert set(ready["restore_formats"]) == {"ext4", "volume_tar"}
        if os.environ["TRINE_ISOLATION"] != "auto":
            assert ready["runtime"] == os.environ["TRINE_ISOLATION"]
        home_network.check(change, port)
        apps()
        if os.environ.get("TRINE_TEST_IMAGE_PRESSURE") == "1":
            return restart_with_active_app(child, data, ready["runtime"], env)
        # Nothing may stay mounted after this, or deleting the folder leaves the disk behind.
        change("start", app="miniflux")
    ends = ["--apps"] if with_apps else []
    subprocess.run([trine, "serve", "--data-dir", str(data), "--stop", *ends], check=True, timeout=90)
    assert child.wait(timeout=10) == 0


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--apps", action="store_true")
    args = parser.parse_args()
    backup = os.environ["TRINE_TEST_BACKUP"]
    if backup and (not Path(backup).is_absolute() or Path(backup).exists()):
        parser.error("Use a fresh absolute repository path on a separate test disk.")
    root = Path(tempfile.mkdtemp(prefix="trine-trial-", dir="/var/tmp"))
    try:
        root.chmod(0o711)
        data = root / "state"
        data.mkdir(mode=0o755)
        if os.environ.get("TRINE_TEST_IMAGE_PRESSURE") == "1":
            limit = data / "image-limit-mib"
            limit.touch(mode=0o600)
            limit.write_text("3072")
        os.environ["TRINE_DATA_DIR"] = str(data)
        with socket.socket() as probe:
            probe.bind(("127.0.0.1", 0))
            port = probe.getsockname()[1]
        config = f'listen = "127.0.0.1:{port}"\napprove = "dashboard"\n'
        if relay := os.environ.get("TRINE_TEST_RELAY"):
            config += f'relay = {json.dumps(relay)}\n'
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
    finally:
        # A failed test may still have a live container or mount. Never
        # recursively delete through the runtime's mounts.
        if any(line.split()[4].startswith(str(root) + "/") for line in Path("/proc/self/mountinfo").read_text().splitlines()):
            raise RuntimeError(f"Test mount still active under {root}. Retained test directory.")
        shutil.rmtree(root)
    print("Standalone startup and shutdown verified.")
