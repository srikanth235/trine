#!/usr/bin/env python3
"""Replay the MCP journeys through Codex CLI's app server, without a model or a login.

    python3 tests/trials/codex.py -v

Requires a Codex CLI with mcpServer/tool/call. Build the example relay to include pairing.
Each client has a temporary home and a real Trine MCP registration. The script chooses the
tools. The separate approval client only replays the decisions in mcp.py. This does not test
the approval UI.
"""
from contextlib import ExitStack
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

sys.dont_write_bytecode = True
import mcp
from app_server import AppServer
from run import BINARY, RELAY, Box, relay


def start_client(test, box, prompt):
    home = tempfile.TemporaryDirectory()
    test.addCleanup(home.cleanup)
    config = Path(home.name) / ".codex"
    config.mkdir()
    env = {"HOME": home.name, "CODEX_HOME": str(config), "PATH": os.environ["PATH"]}
    command = ["codex", "mcp", "add", "trine",
               "--env", f"TRINE_SOCKET={box.dir / 'run/engine.sock'}",
               "--env", f"TRINE_TOKEN_FILE={box.dir / 'state/dev-agent-token'}",
               "--", str(BINARY), "mcp", "--as", "codex"]
    if prompt:
        command.append("--approve")
    subprocess.run(command, env=env, cwd=home.name, check=True, capture_output=True, timeout=20)
    client = AppServer(home.name, env)
    test.addCleanup(client.close)
    test.assertEqual("approve" in client.tools, prompt)
    return client


class CodexJourney(mcp.Journey):
    def setUp(self):
        super().setUp()
        self.clients = {}

    def rpc(self, method, params, *, prompt=False):
        key = self.home, prompt
        if key not in self.clients:
            self.clients[key] = start_client(self, self.home, prompt)
        client = self.clients[key]
        if method == "tools/list":
            return {"tools": list(client.tools.values())}
        self.assertEqual(method, "tools/call")
        self.assertIn(params["name"], client.tools)
        return client.ask("mcpServer/tool/call", {"threadId": client.thread, "server": "trine",
                                                  "tool": params["name"], "arguments": params["arguments"]})


@unittest.skipUnless(RELAY.is_file(), "build with cargo build -p trine-door --example relay")
class PairedCodex(unittest.TestCase):
    def setUp(self):
        resources = ExitStack()
        self.addCleanup(resources.close)
        url = resources.enter_context(relay(True))
        folder = resources.enter_context(tempfile.TemporaryDirectory(dir="/tmp"))
        self.box = Box(folder, url)
        self.addCleanup(self.box.stop)
        self.home = self.box.laptop
        self.home.mkdir()
        self.env = {"HOME": str(self.home), "PATH": os.environ["PATH"]}

    def register(self):
        registration = subprocess.run([BINARY, "connect-agents", "codex"], env=self.env, cwd=self.home,
                                      capture_output=True, text=True, timeout=30, stdin=subprocess.DEVNULL)
        self.assertEqual(registration.returncode, 0, registration.stderr)

    def start(self):
        self.client = AppServer(self.home, self.env)
        self.addCleanup(self.client.close)
        self.assertIn("approve", self.client.tools)

    def call(self, tool, **args):
        result = self.client.ask("mcpServer/tool/call", {"threadId": self.client.thread, "server": "trine",
                                                          "tool": tool, "arguments": args})
        return result["structuredContent"]

    def test_connect_agents_and_revoke_in_the_same_thread(self):
        # Only the device key saved by join. No token or socket override.
        self.box.pair()
        self.register()
        self.start()
        self.assertEqual(self.call("status")["you"]["name"], "codex@laptop")
        self.box.revoke()
        self.assertEqual(self.call("status")["code"], "sign_in")

    def test_scope_on_a_paired_device(self):
        self.box.install("mealie")
        self.box.pair()
        self.register()
        self.start()
        self.assertEqual(self.call("permissions")["place"], "laptop")
        change = self.call("delegate", name="laptop", mode="read_only", why="Inspection only.")
        self.assertFalse(change.get("allows"))
        self.assertEqual(change["state"], "waiting")
        self.box.api({"op": "approve", "id": change["id"], "digest": change["preview"]["review"]["digest"]})
        self.assertEqual(self.call("permissions")["grants"][0]["mode"], "read_only")
        self.assertEqual(self.call("restart", app="mealie", why="Try it.")["code"], "owner_only")
        self.assertTrue(self.call("verify_app", app="mealie")["service_and_health_check_passed"])
        self.box.revoke()

    def test_cloud_setup_before_the_key_and_owner_only_decisions(self):
        self.env["HTTPS_PROXY"] = "http://test-proxy.invalid:3128"
        self.register()
        proxy = self.env.pop("HTTPS_PROXY")
        self.box.install("miniflux")
        key = self.box.change("pair", name="cloud", cloud=True)["told"]["text"]
        self.env["TRINE_KEY"] = key
        config = self.home / ".codex/config.toml"
        self.assertIn("TRINE_KEY", config.read_text())
        self.assertIn("HTTPS_PROXY", config.read_text())
        self.assertNotIn(proxy, config.read_text())
        self.start()
        self.assertEqual(self.call("status")["you"]["name"], "codex@cloud")
        for action, fields in [("show_secret", {"secret": "admin_password"}), ("erase", {})]:
            if action == "erase":
                self.box.change("remove", app="miniflux")
            proposed = self.call(action, app="miniflux", why="Test owner review.", **fields)
            self.assertEqual(proposed["state"], "waiting")
            self.assertFalse(proposed.get("allows") or proposed.get("told"))
            refused = self.call("approve", id=proposed["id"], allows="Test owner review.",
                                digest=proposed["preview"]["review"]["digest"])
            self.assertEqual(refused["code"], "owner_only")
            self.box.api({"op": "reject", "id": proposed["id"], "why": "Keep it private."})
        self.box.change("pair", name="other")
        self.box.change("shut_out", name="cloud")
        self.assertEqual(self.call("status")["code"], "sign_in")
        self.assertFalse(key in config.read_text())


if __name__ == "__main__":
    unittest.main()
