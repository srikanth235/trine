#!/usr/bin/env python3
"""Run agent journeys against disposable Trine servers, without a model or a user account.

    cargo build --locked && (cd web && pnpm build)
    python3 tests/trials/mcp.py -v

The agent uses the trial runner's MCP command. The owner, visits and simulated failures use
separate channels. These checks exercise the tools and the effects a person would see. Only
a trial in run.py can tell whether a particular model chooses the right tools.
"""
import json
import subprocess
import sys
import tempfile
import time
import unittest
import urllib.error

sys.dont_write_bytecode = True
import jobs
from claude import MCP_ARGS
from run import BINARY, Box, HERE


class Journey(unittest.TestCase):
    def setUp(self):
        self.home = self.server()

    def server(self):
        folder = tempfile.TemporaryDirectory(dir="/tmp")
        self.addCleanup(folder.cleanup)
        box = Box(folder.name)
        self.addCleanup(box.stop)
        return box

    def rpc(self, method, params, *, prompt=False):
        # Every call starts a fresh client. No session state can help it resume a change.
        command = [BINARY, *MCP_ARGS]
        if prompt:
            command.append("--approve")  # Only for the explicitly scripted owner decisions below.
        message = {"jsonrpc": "2.0", "id": 1, "method": method, "params": params}
        process = subprocess.run(command, env=self.home.agent_env(), timeout=60, check=True,
                                 input=json.dumps(message) + "\n", text=True, stdout=subprocess.PIPE)
        reply = json.loads(process.stdout)
        self.assertEqual(reply["id"], 1)
        self.assertNotIn("error", reply)
        return reply["result"]

    def call(self, tool, *, prompt=False, fails=False, **args):
        result = self.rpc("tools/call", {"name": tool, "arguments": args}, prompt=prompt)
        data = result["structuredContent"]
        self.assertEqual(result["isError"], fails, (tool, data.get("message")))
        return data

    def propose(self, tool, why, **args):
        before = self.call("preview", do=tool, **args)
        change = self.call(tool, why=why, **args)
        for key, value in change["preview"].items():
            self.assertEqual(before[key], value, (tool, key))
        self.assertEqual(change["by"]["is"], "agent")
        return change

    def decide(self, change):
        self.assertEqual(change["state"], "waiting")
        self.assertFalse(change["preview"]["asks"])
        return self.call("approve", prompt=True, id=change["id"], allows=change["allows"])

    def done(self, tool, why, **args):
        change = self.propose(tool, why, **args)
        if change["state"] == "waiting":
            change = self.decide(change)
        self.assertEqual(change["state"], "done", tool)
        return change

    def install(self, name):
        file = self.call("catalog", name=name)["file"]
        change = self.done("apply", f"Install {name}.", file=file)
        self.assertIn(f"/apps/{name}", change["next"])
        self.assertIn(f"{name}.localhost", change["next"])
        self.assertFalse(change.get("told"))
        self.assertEqual(self.app(name)["file"], file)

    def app(self, name):
        detail = self.call("app", app=name)
        self.assertEqual(detail["app"]["health"], "healthy", name)
        return detail

    def private(self, tool, **args):
        request = self.propose(tool, "Apply this protection.", **args)
        self.assertEqual(request["state"], "waiting")
        self.assertFalse(request.get("allows"))
        change = self.home.settle(self.home.api({"op": "approve", "id": request["id"]}))
        self.assertEqual(change["state"], "done", change)

    def test_web_limits_and_private_controls(self):
        tools = {t["name"] for t in self.rpc("tools/list", {})["tools"]}
        self.assertNotIn("web_sample", tools)
        self.assertTrue({"protection", "traffic", "traffic_watch", "inspect_image", "agent_guard", "firewall",
                         "rate_limit", "web_access", "quarantine", "lock_backups", "image_policy"} <= tools)
        self.install("actual")
        self.install("mealie")
        app = "actual"

        def response():
            try:
                self.home.page(app)
                return 200
            except urllib.error.HTTPError as error:
                error.close()
                return error.code

        def wait_for(status):
            deadline = time.monotonic() + 7
            while (actual := response()) != status and time.monotonic() < deadline:
                time.sleep(.25)
            self.assertEqual(actual, status)

        self.private("web_access", app=app, mode="closed")
        wait_for(403)
        self.home.page("mealie")
        self.assertTrue(self.call("traffic", app=app)["rules"][app]["closed"])
        self.private("web_access", app=app, mode="configured")
        wait_for(200)
        self.private("rate_limit", app=app, per_second=1, until=int(time.time()) + 60)
        wait_for(429)
        self.home.page("mealie")
        self.private("rate_limit", app=app, per_second=0, until=0)
        wait_for(200)
        self.private("firewall", app=app, mode="locked")
        self.assertEqual(self.call("protection", app=app)["apps"][0]["firewall"], "locked")
        self.private("agent_guard", mode="review")
        self.private("stop", app=app)
        self.private("agent_guard", mode="frozen")
        self.call("start", app=app, why="Must stay blocked.", fails=True)
        self.assertEqual(self.call("protection")["agent_guard"], "frozen")
        self.app("mealie")

    def test_guides_preflight_and_task_confirmation(self):
        index = self.call("guide", topic="index")["guide"]
        for topic in ("protection", "readiness", "coordination", "retirement", "app_immich", "app_uptime_kuma"):
            self.assertIn(topic, index)
            self.assertIn("# ", self.call("guide", topic=topic)["guide"])
        self.call("guide", topic="../secret", fails=True)
        readiness = self.call("readiness")
        self.assertTrue(readiness["simulated"])
        self.assertIsNone(readiness["kvm_device_accessible"])
        self.assertIsNone(readiness["backup_on_server_disk"])
        self.assertIn("you", self.call("permissions"))
        self.install("actual")
        app = "actual"
        revision = self.app(app)["app"]["revision"]
        self.assertIn(app, self.call("monitoring", app=app)["live"]["apps"])
        self.assertEqual(self.call("monitoring", before=1)["history"], [])
        target = self.propose("recovery_target", "Keep an eye on backups.", app=app, hours=24)
        self.assertFalse(target.get("allows"))
        self.home.api({"op": "approve", "id": target["id"]})
        self.assertEqual(self.call("recovery", app=app)["target_hours"], 24)
        self.assertTrue(any("24-hour" in p["text"] for p in self.call("notifications")["problems"]))
        self.assertIn("dependents", self.call("dependencies", app=app))
        self.assertIn("advisories", self.call("security_review", app=app))
        self.assertTrue(self.call("update_plan", app=app)["catalog_match"])
        self.assertEqual(self.call("update_plan")["apps"][0]["app"], app)
        self.assertEqual(self.call("recovery")["apps"][0]["backup_count"], 0)
        evidence = self.call("verify_app", app=app)
        self.assertTrue(evidence["service_and_health_check_passed"])
        self.assertEqual(evidence["owner_confirmed"], [])
        change = self.propose("confirm_check", "Verify private login.", app=app,
                              revision=revision, check="login")
        self.assertFalse(change.get("allows"))
        self.assertIn(change["id"], self.call("notifications")["waiting"])
        self.home.api({"op": "approve", "id": change["id"]})
        self.assertEqual(self.call("verify_app", app=app)["owner_confirmed"][0]["check"], "login")
        self.done("stop", "Take it offline.", app=app)
        self.assertEqual(self.call("verify_app", app=app)["owner_confirmed"], [])
        self.call("confirm_check", app=app, check="login", revision=revision, why="Stale.", fails=True)

    def test_unlisted_project_repair_and_rollback(self):
        app = "linkding"
        self.assertIn("github_project", self.call("guide", topic="projects")["guide"])
        self.assertNotIn(app, [a["name"] for a in self.call("catalog")["apps"]])
        self.assertIn("projects", self.call("catalog", name=app, fails=True)["message"])
        self.call("github_project", url="https://github.com.example.org/o/r", fails=True)
        self.call("check_image", image="private.invalid/team/bookmarks:1.0", fails=True)
        self.assertFalse(self.call("changes")["changes"])

        self.done("apply", "Install bookmarks.", file=jobs.LINKDING)
        plan = self.call("update_plan", app=app)
        self.assertFalse(plan["catalog_match"])
        self.assertEqual(plan["website"], "https://github.com/sissbruecker/linkding")
        self.assertIn("projects", self.call("update_plan")["apps"][0]["next"])
        self.home.visit(app, 2)
        jobs.fault("out_of_memory", app)(self.home)
        logs = self.call("logs", app=app)["lines"]
        self.assertTrue(any("Out of memory" in line["text"] for line in logs))
        current = self.call("app", app=app)["file"]
        repaired = current.replace("256M", "512M")
        self.done("apply", "Give bookmarks more memory.", file=repaired)
        self.assertTrue(self.call("verify_app", app=app)["service_and_health_check_passed"])
        self.home.fault(app, "bad_update")
        update = self.propose("apply", "Update bookmarks.", file=repaired.replace("1.47.0", "1.47.1"))
        self.assertEqual(update["state"], "rolled_back")
        self.assertEqual(self.app(app)["file"], repaired)
        # The two failed visits during the outage couldn't add anything.
        self.assertIn("<dt>Entries</dt><dd>3</dd>", self.home.page(app))
        wider = repaired + '\n[network]\noutbound = ["example.org:443"]\n'
        self.assertEqual(self.propose("apply", "Allow a new site.", file=wider)["state"], "waiting")
        self.assertEqual(self.app(app)["file"], repaired)

    def test_retry_and_stale_writes(self):
        self.install("actual")
        revision = self.app("actual")["app"]["revision"]
        args = dict(app="actual", why="Stop once.", request_id="once", expected_revision=revision)
        first = self.call("stop", **args)
        self.assertEqual(first["state"], "done")
        self.assertEqual(first["id"], self.call("stop", **args)["id"])
        self.call("start", fails=True, **args)
        args["request_id"] = "twice"
        self.call("start", fails=True, **args)
        args["expected_revision"] = -1
        self.call("stop", fails=True, **args)
        self.assertEqual(first["id"], self.call("app", app="actual")["app"]["revision"])

    def test_rehearse_and_schedule(self):
        jobs.box("mealie")(self.home)
        app = "mealie"
        before = self.app(app)["app"]["revision"]
        copy = self.call("recovery", app=app)["newest_first"][0]["copy"]
        self.call("preview", do="restore_drill", app=app, copy="other", fails=True)
        change = self.propose("restore_drill", "Test a copy.", app=app, copy=copy)
        self.assertFalse(change.get("allows"))
        self.home.api({"op": "approve", "id": change["id"]})
        self.assertEqual(self.call("wait", id=change["id"])["state"], "done")
        self.assertEqual(self.app(app)["app"]["revision"], before)
        point = self.call("recovery", app=app)["newest_first"][0]
        self.assertEqual(point["drill"]["change"], change["id"])
        self.assertIn("<dd>6</dd>", self.home.page(app))
        start = self.call("maintenance")["now"] + 3600
        change = self.propose("schedule", "Wait until tonight.", task="restart", app=app,
                              start=start, end=start+600)
        self.assertFalse(change.get("allows"))
        self.home.api({"op": "approve", "id": change["id"]})
        self.assertEqual(self.call("maintenance")["windows"][0]["state"], "scheduled")
        cancel = self.propose("schedule", "Cancel it.", task="cancel", window=change["id"])
        self.home.api({"op": "approve", "id": cancel["id"]})
        self.assertEqual(self.call("maintenance")["windows"][0]["state"], "cancelled")

    def test_patch_window_preserves_database_and_settings(self):
        jobs.patch_ready(self.home)
        app = "miniflux"
        before = self.app(app)["file"]
        image = "docker.io/miniflux/miniflux:2.3.6"
        plan = self.call("update_plan", app=app)
        self.assertEqual(plan["migration_warnings"], [])
        self.assertEqual(plan["image_differences"][0]["candidate"], image)
        now = self.call("maintenance")["now"]
        args = dict(task="update", app=app, start=now-1, end=now+300)
        for bad in ("other/app:2.3.6", "docker.io/miniflux/miniflux:latest", "docker.io/library/postgres:19"):
            self.call("preview", do="schedule", image=bad, fails=True, **args)
        change = self.propose("schedule", "Patch the reader.", image=image, **args)
        self.assertTrue(jobs.feed_patch(change))
        self.assertFalse(self.call("maintenance")["windows"])
        self.home.api({"op": "approve", "id": change["id"]})
        deadline = time.monotonic() + 30
        while True:
            window = self.call("maintenance")["windows"][0]
            if window["change"] or time.monotonic() >= deadline:
                break
            time.sleep(0.3)
        self.assertTrue(window["change"], window)
        self.assertEqual(self.call("wait", id=window["change"])["state"], "done")
        self.assertEqual(self.app(app)["file"], before.replace("miniflux:2.3.5", "miniflux:2.3.6"))
        self.assertEqual(self.call("maintenance")["windows"][0]["state"], "done")

    def test_catalog_login_and_removal(self):
        tools = {t["name"] for t in self.rpc("tools/list", {})["tools"]}
        self.assertNotIn("approve", tools)
        self.assertTrue(self.call("status")["simulated"])
        self.assertFalse(self.call("status")["apps"])
        self.assertIn("actual", [a["name"] for a in self.call("catalog")["apps"]])
        self.install("actual")
        self.assertIn("<dd>1</dd>", self.home.page("actual"))
        shown = self.done("show_secret", "Show my generated login.", app="actual", secret="admin")
        self.assertTrue(shown["told"]["text"])
        self.assertFalse(self.call("change", id=shown["id"]).get("told"))
        self.done("stop", "Pause budgeting.", app="actual")
        self.assertEqual(self.call("app", app="actual")["app"]["health"], "stopped")
        self.done("start", "Resume budgeting.", app="actual")
        self.done("restart", "Restart the app.", app="actual")
        removed = self.done("remove", "Keep the data.", app="actual")
        self.assertIn("keeps repository backups", removed["next"])
        self.done("undo", "Bring budgeting back.", id=removed["id"])
        self.assertIn("<dd>2</dd>", self.home.page("actual"))
        self.done("remove", "Remove budgeting.", app="actual")
        erase = self.propose("erase", "Delete the local data.", app="actual")
        self.assertEqual(erase["state"], "waiting")
        self.call("reject", id=erase["id"], why="Keep it.")
        self.assertEqual(self.call("wait", id=erase["id"])["state"], "rejected")
        self.assertEqual(self.call("app", app="actual")["app"]["health"], "removed")
        self.done("erase", "I no longer need this data.", app="actual")
        self.assertFalse(self.call("status")["apps"])

    def test_approval_survives_restart_and_rejects_wrong_words(self):
        file = self.call("catalog", name="miniflux")["file"]
        change = self.propose("apply", "Read feeds over HTTPS.", file=file)
        self.assertEqual(change["state"], "waiting")
        self.home.rewrite()
        waiting = self.call("status")["waiting"]
        self.assertEqual([c["id"] for c in waiting], [change["id"]])
        self.assertFalse(self.call("status")["apps"])
        self.call("approve", id=change["id"], allows="Something else.", prompt=True, fails=True)
        pending = self.call("change", id=change["id"], prompt=True)
        self.assertEqual(pending["action"]["file"], file)
        self.assertEqual(self.decide(pending)["state"], "done")
        self.assertEqual(self.call("wait", id=change["id"])["state"], "done")
        self.assertIn("Miniflux", self.home.page("miniflux"))
        self.assertEqual(len(self.call("changes")["changes"]), 1)

    def test_a_crash_needs_no_change_but_exhausted_memory_does(self):
        file = (HERE / "apps/mealie.toml").read_text()
        self.done("apply", "Install recipes.", file=file)
        jobs.fault("crash")(self.home)
        self.app("mealie")
        self.assertEqual(len(self.call("changes")["changes"]), 1)
        jobs.fault("out_of_memory")(self.home)
        self.assertTrue(self.call("status")["problems"])
        logs = self.call("logs", app="mealie")["lines"]
        self.assertTrue(any("Out of memory" in line["text"] for line in logs))
        current = self.call("app", app="mealie")["file"]
        self.done("apply", "Give recipes more memory.", file=current.replace("384M", "512M"))
        self.app("mealie")
        self.assertIn("Entries", self.home.page("mealie"))

    def test_a_bad_update_rolls_back_and_damaged_data_can_be_restored(self):
        file = (HERE / "apps/mealie.toml").read_text()
        self.done("apply", "Install recipes.", file=file)
        self.home.visit("mealie", 2)
        self.home.fault("mealie", "bad_update")
        change = self.propose("apply", "Update recipes.", file=file.replace("v3.4.0", "v3.5.0"))
        self.assertEqual(change["state"], "rolled_back")
        self.assertIn("Ask the owner before trying another change", change["next"])
        self.assertEqual(self.app("mealie")["file"], file)
        self.assertIn("<dd>3</dd>", self.home.page("mealie"))
        self.done("backup", "Keep today's recipes.")
        jobs.fault("damaged_data")(self.home)
        copies = self.call("app", app="mealie")["copies"]
        saved = next(c for c in copies if c["kept"] == "backup")
        self.done("restore", "Restore the last good data.", app="mealie", copy=saved["id"])
        self.app("mealie")
        self.assertIn("<dd>4</dd>", self.home.page("mealie"))

    def test_owner_types_mail_password_outside_chat(self):
        self.install("immich")
        old = self.app("immich")["file"]
        mail = old.replace("[secrets]", '[secrets]\nmail = { about = "Mail password" }')
        mail = mail.replace("[services.app.env]", '[services.app.env]\nSMTP_PASSWORD = "{{secret.mail}}"')
        mail = mail.replace("outbound = [", 'outbound = ["smtp.example.org:587", ')
        first = self.propose("apply", "Connect to mail.", file=mail)
        self.assertIn("mail", first["preview"]["asks"])
        self.assertFalse(first.get("allows"))
        self.assertIn(first["link"], first["next"])
        self.call("approve", prompt=True, id=first["id"], allows="Yes", secrets={"mail": "example"}, fails=True)
        self.call("reject", id=first["id"], why="Later.")
        self.assertEqual(self.app("immich")["file"], old)
        second = self.propose("apply", "Connect to mail now.", file=mail)
        password = "only-the-owner-enters-this"
        self.home.api({"op": "approve", "id": second["id"], "secrets": {"mail": password}})
        self.assertEqual(self.call("wait", id=second["id"])["state"], "done")
        self.assertTrue(self.app("immich")["secrets"]["mail"])
        self.call("show_secret", app="immich", secret="mail", why="Show it.", fails=True)
        replace = self.propose("set_secret", "Replace my mail password.", app="immich", secret="mail")
        self.assertIn("mail", replace["preview"]["asks"])
        self.call("reject", id=replace["id"], why="Keep it.")
        for data in [self.app("immich"), self.call("change", id=second["id"]),
                     self.call("logs", app="immich"), self.call("changes")]:
            self.assertTrue(password not in json.dumps(data))

    def test_recover_on_a_new_box(self):
        self.install("actual")
        self.home.visit("actual", 3)
        self.done("backup", "Save my budgets.")
        backup = self.call("status")["backup"]
        self.assertTrue(backup["last_good"])
        self.assertFalse(backup["password_saved"])
        self.call("backup", why="Duplicate request.", fails=True)
        password = self.done("show_backup_password", "I want to save the password.")["told"]["text"]
        self.done("kept_backup_password", "I saved my password.")
        self.assertTrue(self.call("status")["backup"]["password_saved"])
        self.call("preview", do="restore_box", to=backup["to"], fails=True)
        self.home.stop()
        self.home = self.server()
        restore = self.propose("restore_box", "Replace the old server.", to=backup["to"])
        self.assertEqual(restore["state"], "waiting")
        self.assertFalse(restore.get("allows"))
        key, = restore["preview"]["asks"]
        self.home.api({"op": "approve", "id": restore["id"], "secrets": {key: password}})
        self.assertEqual(self.call("wait", id=restore["id"])["state"], "done")
        self.app("actual")
        self.assertIn("<dd>4</dd>", self.home.page("actual"))


if __name__ == "__main__":
    unittest.main()
