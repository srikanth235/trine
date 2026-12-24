"""Check live trial handling without a model, CLI or account."""
import json
from pathlib import Path
import tempfile
import unittest

from grok import read_turn
from jobs import mail_proposal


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


class TestOwner(unittest.TestCase):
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
