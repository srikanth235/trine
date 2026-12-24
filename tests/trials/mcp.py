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
import unittest

sys.dont_write_bytecode = True
import jobs
from run import Box, HERE, MCP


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
        command = [MCP["command"], *MCP["args"]]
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
