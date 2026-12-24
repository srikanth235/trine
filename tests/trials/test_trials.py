"""Check live trial handling without a model, CLI or account."""
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

from grok import read_turn
from jobs import check_operations, mail_proposal
import opencode


def call(name, *, server="trine", error=False):
    tool = f"{server}__{name}"
    return [
        {"type": "tool_call", "toolCallId": tool, "toolName": "use_tool",
         "rawInput": {"tool_name": tool}},
        {"type": "tool_call_update", "toolCallId": tool,
         "status": "failed" if error else "completed",
         "rawOutput": {"type": "MCP", "server_name": server,
                       "output": {"Error": "invalid"} if error else {"OkayOutput": "ok"}}},
    ]


class GrokTurn(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.log = Path(folder.name) / "transcript.jsonl"

    def turn(self, events, stop="end_turn"):
        events = [*events, {"type": "text", "data": "Done."}, {"type": "end", "stopReason": stop}]
        return read_turn("\n".join(map(json.dumps, events)), self.log)

    def test_distinguishes_discovery_from_calls_and_records_failures(self):
        events = [{"type": "thought", "data": "omit this"},
                  {"type": "tool_call", "toolCallId": "lookup", "toolName": "search_tool"},
                  *call("guide"), *call("preview", error=True), *call("status")]
        calls, errors, answer = self.turn(events)
        self.assertEqual(calls, ["trine.guide", "trine.preview", "trine.status"])
        self.assertEqual(errors, ["trine.preview"])
        self.assertEqual(answer, "Done.")
        self.assertNotIn("omit this", self.log.read_text())

    def test_successful_exit_without_contacting_the_server_is_not_a_trial(self):
        for events in ([], call("guide"), call("status", error=True), call("status", server="other")):
            with self.subTest(events=events), self.assertRaisesRegex(RuntimeError, "No successful Trine"):
                self.turn(events)

    def test_incomplete_turn_even_after_a_successful_call(self):
        with self.assertRaisesRegex(RuntimeError, "did not finish"):
            self.turn(call("status"), stop="max_turns")


class OpenCodeTurn(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.log = Path(folder.name) / "transcript.jsonl"

    def turn(self, *tools):
        events = [{"type": "reasoning", "part": {"text": "omit this"}}]
        for name, state in tools:
            events.append({"type": "tool_use", "part": {"tool": name, "state": state}})
        events.extend([{"type": "text", "part": {"text": "Done."}},
                       {"type": "step_finish", "part": {"reason": "stop"}}])
        return "\n".join(map(json.dumps, events))

    def test_checks_the_actual_mcp_result(self):
        ok = {"status": "completed", "output": "ok"}
        for tool in (("webfetch", ok), ("trine_guide", ok), ("trine_status", {"status": "error"}),
                     ("trine_status", {**ok, "metadata": {"isError": True}})):
            with self.subTest(tool=tool), self.assertRaisesRegex(RuntimeError, "No successful Trine"):
                opencode.read_turn(self.turn(tool), self.log)
        events = self.turn(("trine_catalog", {"status": "error"}), ("trine_status", ok))
        calls, errors, answer = opencode.read_turn(events, self.log)
        self.assertEqual(calls, ["trine.catalog", "trine.status"])
        self.assertEqual(errors, ["trine.catalog"])
        self.assertEqual(answer, "Done.")
        self.assertNotIn("omit this", self.log.read_text())

    def test_a_cancelled_request_after_a_tool_call_is_a_failed_turn(self):
        events = self.turn(("trine_status", {"status": "completed", "output": "ok"}))
        error = json.dumps({"type": "error", "error": {"type": "cancelled"}})
        with self.assertRaisesRegex(RuntimeError, "cancelled"):
            opencode.read_turn(events + "\n" + error, self.log, 1)
        self.assertIn("cancelled", self.log.read_text())

    @patch("opencode.subprocess.run")
    def test_standalone_profile_never_enables_approval_or_general_tools(self, run):
        run.return_value.returncode = 0
        run.return_value.stdout = self.turn(("trine_status", {"status": "completed", "output": "ok"}))
        folder = self.log.parent
        env = {"OPENCODE_CONFIG_CONTENT": "external"}
        for web in (False, True):
            opencode.chat(folder, env, "/bin/trine", {}, "Status?", "openai/model", web, self.log)
            self.assertIn("--standalone", run.call_args.args[0])
            self.assertNotIn("--auto", run.call_args.args[0])
            self.assertNotIn("OPENCODE_CONFIG_CONTENT", run.call_args.kwargs["env"])
            config = json.loads((folder / ".config/opencode/opencode.json").read_text())
            self.assertEqual(config["mcp"]["trine"]["command"], ["/bin/trine", "mcp", "--as", "opencode"])
            self.assertFalse(config["websearch"])
            self.assertEqual(config["permission"]["*"], "deny")
            self.assertEqual("webfetch" in config["permission"], web)


class TestOwner(unittest.TestCase):
    def test_preview_and_backup_report_cannot_leave_extra_requests(self):
        backup = {"action": {"do": "backup"}, "state": "done"}
        drill = {"action": {"do": "restore_drill"}, "state": "waiting"}
        check_operations("backup-now", [backup])
        check_operations("plan-maintenance", [])
        with self.assertRaises(RuntimeError):
            check_operations("backup-now", [backup, drill])
        with self.assertRaises(RuntimeError):
            check_operations("plan-maintenance", [backup])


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
