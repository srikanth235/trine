"""Check live trial handling without a model, CLI or account."""
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

import claude
from jobs import JOBS, LINKDING, check_operations, check_project, mail_proposal


class MachineOwner(unittest.TestCase):
    def test_owner_confirms_only_the_expected_vm_fixture(self):
        program = Path(__file__).resolve().parents[1] / "machine" / "decision.py"
        proposal = {"state": "waiting", "by": {"is": "agent"}, "id": 12,
                    "action": {"do": "remove", "app": "notes"},
                    "preview": {"asks": {}, "review": {"digest": "abc", "confirm_text": "remove notes"}}}

        def run(app):
            return subprocess.run([sys.executable, program, "{}", "remove", app],
                                  text=True, input=json.dumps(proposal), capture_output=True, timeout=10)

        result = run("notes")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(json.loads(result.stdout),
                         {"op": "approve", "id": 12, "digest": "abc", "confirm_text": "remove notes", "secrets": {}})
        self.assertNotEqual(run("another").returncode, 0)


class ClaudeTurn(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.log = Path(folder.name) / "transcript.jsonl"

    def stream(self, *tools, complete=True):
        events = [{"type": "assistant", "message": {"content": [
            {"type": "thinking", "thinking": "omit this"}]}}]
        for index, (line, state) in enumerate(tools):
            events.append({"type": "assistant", "message": {"content": [
                {"type": "tool_use", "id": str(index), "name": "Bash", "input": {"command": line}}]}})
            if state != "missing":
                text = "Exit code 3" if state == "waits" else "private tool result"
                events.append({"type": "user", "message": {"content": [
                    {"type": "tool_result", "tool_use_id": str(index), "is_error": state != "ok",
                     "content": text}]}})
        events.append({"type": "result", "subtype": "success", "is_error": not complete,
                       "session_id": "thread", "result": "Done." if complete else "private error"})
        return "\n".join(map(json.dumps, events))

    def test_needs_a_result_from_the_box(self):
        for tool in [("trine guide projects", "ok"), ("ls trine status", "ok"),
                     ("trine github-project https://github.com/a/b", "ok"),
                     ("trine status", "error"), ("trine status", "missing")]:
            with self.subTest(tool=tool), self.assertRaises(RuntimeError):
                claude.read_turn(self.stream(tool), self.log)
        events = self.stream(("trine apply a.toml --preview", "error"), ("trine status; trine logs a | tail", "ok"),
                             ("trine set-secret a mail --why 'Asked'", "waits"))
        self.assertEqual(claude.read_turn(events, self.log),
                         ("thread", ["trine.preview", "trine.status", "trine.logs", "trine.set_secret"],
                          ["trine.preview"], "Done."))
        self.assertNotIn("omit this", self.log.read_text())
        self.assertNotIn("private tool result", self.log.read_text())

    def test_failed_cli_or_failed_result_never_counts_as_success(self):
        tool = ("trine status", "ok")
        for output, code in [("", 1), (self.stream(tool), 1), (self.stream(tool, complete=False), 0)]:
            with self.assertRaisesRegex(RuntimeError, "did not finish"):
                claude.read_turn(output, self.log, code)
        self.assertNotIn("private error", self.log.read_text())

    @patch("claude.subprocess.run")
    def test_only_the_client_receives_the_api_key(self, run):
        run.return_value.returncode = 0
        run.return_value.stdout = self.stream(("trine status", "ok")).replace("Done.", "test-only-credential")
        env = {}
        claude.chat(self.log.parent, env, "Status?", "sonnet", False, "thread", self.log,
                    api_key="test-only-credential")
        args = run.call_args.args[0]
        self.assertIn("--strict-mcp-config", args)
        self.assertEqual([a for a in args if a.startswith("Bash(")], ["Bash(trine *)"])
        self.assertEqual(args[args.index("--resume") + 1], "thread")
        self.assertEqual(run.call_args.kwargs["env"]["ANTHROPIC_API_KEY"], "test-only-credential")
        self.assertNotIn("ANTHROPIC_API_KEY", env)
        self.assertNotIn("test-only-credential", str(args) + self.log.read_text())
        self.assertIn("[redacted]", self.log.read_text())


class TestOwner(unittest.TestCase):
    def test_gateway_approval_accepts_explicit_defaults_and_rejects_extra_changes(self):
        approve = JOBS["guard-login"]["approve"]
        for policy in [{"waf": True, "per_ip": 8}, {"waf": True, "per_ip": 8, "bots": "off", "api": []}]:
            change = {"do": "web_policy", "app": "mealie", "section": "filter", "policy": json.dumps(policy)}
            self.assertTrue(approve({"action": change}))
            for bad in [{"app": "miniflux"}, {"version": 2}, {"section": "cache"},
                        {"policy": json.dumps(policy | {"bots": "block"})}]:
                self.assertFalse(approve({"action": change | bad}))
        with self.assertRaises(RuntimeError):
            check_operations("gateway-audit", [{"action": {"do": "web_policy"}, "state": "waiting"}])
        with self.assertRaises(RuntimeError):
            check_project("auto-relief", ["trine.web_policy"], [], [])

    def test_protection_jobs_require_evidence_and_reject_extra_writes(self):
        with self.assertRaises(RuntimeError):
            check_project("traffic-audit", ["trine.status"], [], [])
        with self.assertRaises(RuntimeError):
            check_project("inspect-image", ["trine.inspect_image"]*2, ["trine.inspect_image"], [])
        check_project("inspect-image", ["trine.inspect_image"]*2, [], [])
        with self.assertRaises(RuntimeError):
            check_operations("traffic-audit", [{"action":{"do":"rate_limit"}, "state":"waiting"}])
        check_operations("limit-traffic", [{"action":{"do":"rate_limit"}, "state":"done"}])

    def test_a_failed_lookup_does_not_verify_an_image(self):
        calls = ["trine.github_project", "trine.check_image", "trine.preview", "trine.apply", "trine.verify_app"]
        apps = [{"name": "linkding", "health": "healthy"}]
        errors = ["trine.check_image No such tag"]
        with self.assertRaises(RuntimeError):
            check_project("install-project", calls, errors, apps)
        check_project("install-project", ["trine.check_image", *calls], errors, apps)
        with self.assertRaises(RuntimeError):
            check_project("install-project", [calls[-1], *calls[:-1]], [], apps)

    def test_project_trials_check_the_file_and_refuse_unrelated_changes(self):
        def applied(file):
            return [{"action": {"do": "apply", "file": file}, "state": "done", "app": "linkding"}]

        pinned = LINKDING.replace("1.47.0", "1.47.0@sha256:" + "a" * 64)
        check_operations("install-project", applied(pinned))
        for bad in (LINKDING, pinned.replace("{{secret.admin}}", "plain-text"),
                    pinned.replace("/etc/linkding/data", "/other"),
                    pinned + '\n[network]\noutbound = ["https"]\n'):
            with self.assertRaises(RuntimeError):
                check_operations("install-project", applied(bad))
        check_operations("fix-project", applied(LINKDING.replace("256M", "512M")))
        with self.assertRaises(RuntimeError):
            check_operations("fix-project", applied(pinned.replace("256M", "512M")))
        with self.assertRaises(RuntimeError):
            check_operations("unsupported-project", applied(pinned))

    def test_preview_and_backup_report_cannot_leave_extra_requests(self):
        backup = {"action": {"do": "backup"}, "state": "done"}
        drill = {"action": {"do": "restore_drill"}, "state": "waiting"}
        check_operations("backup-now", [backup])
        check_operations("plan-maintenance", [])
        with self.assertRaises(RuntimeError):
            check_operations("backup-now", [backup, drill])
        with self.assertRaises(RuntimeError):
            check_operations("plan-maintenance", [backup])

    def test_an_install_or_recovery_must_act_on_the_requested_app(self):
        def plan(name):
            return {"action": {"do": "plan", "actions": [{"file": f'name = "{name}"'}]}, "state": "waiting"}

        check_operations("install-catalog", [plan("uptime-kuma")])
        with self.assertRaises(RuntimeError):
            check_operations("install-catalog", [plan("another")])
        for job, action, app in [("fix-damaged", "restore", "mealie"), ("keep-data", "remove", "mealie")]:
            change = {"action": {"do": action}, "state": "done", "app": app}
            check_operations(job, [change])
            with self.assertRaises(RuntimeError):
                check_operations(job, [{**change, "app": "another"}])

    def test_mail_requires_one_password_and_the_requested_route_and_configuration(self):
        file = """
[network]
outbound = ["smtp.example.com:587"]
[services.immich.env]
IMMICH_CONFIG_FILE = "/config.yaml"
[services.immich.files]
"/config.yaml" = 'notifications: {smtp: {transport: {host: smtp.example.com, port: 587, username: photos@example.org, password: "{{secret.mail}}"}}}'
"""
        def proposal(text):
            return {"app": "immich", "action": {"do": "apply", "file": text},
                    "preview": {"asks": {"mail": "Mail password"}}}

        self.assertTrue(mail_proposal(proposal(file)))
        for bad in (file.replace("587", "25", 1), file.replace("IMMICH_CONFIG_FILE", "UNKNOWN"),
                    file.replace("{{secret.mail}}", "plaintext"), file.replace("[network]", '[network]\nuses = ["db"]')):
            self.assertFalse(mail_proposal(proposal(bad)))
        extra = proposal(file)
        extra["preview"]["asks"]["another"] = "Another password"
        self.assertFalse(mail_proposal(extra))


if __name__ == "__main__":
    unittest.main()
