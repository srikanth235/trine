#!/usr/bin/env python3
"""Replay the MCP journeys through Codex CLI's app server, without a model or a login.

    python3 tests/trials/codex.py -v

Requires a Codex CLI with mcpServer/tool/call. Build the example relay to include pairing.
Each client has a temporary home and a real Trine MCP registration. The script chooses the
tools. The separate approval client only replays the decisions in mcp.py. This does not test
the approval UI.
"""
from contextlib import closing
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
    def test_connect_agents_and_revoke_in_the_same_thread(self):
        with relay(True) as url, tempfile.TemporaryDirectory(dir="/tmp") as folder:
            box = Box(folder, url)
            try:
                box.pair()
                # Use exactly the registration an owner gets. The client has just its home
                # directory, with the key saved by join. It has no token or socket override.
                env = {"HOME": str(box.laptop), "PATH": os.environ["PATH"]}
                registration = subprocess.run([BINARY, "connect-agents", "codex"], env=env, cwd=box.laptop,
                                              capture_output=True, text=True, timeout=20, stdin=subprocess.DEVNULL)
                self.assertEqual(registration.returncode, 0, registration.stderr)
                with closing(AppServer(box.laptop, env)) as client:
                    self.assertIn("approve", client.tools)
                    request = {"threadId": client.thread, "server": "trine", "tool": "status", "arguments": {}}
                    before = client.ask("mcpServer/tool/call", request)
                    self.assertEqual(before["structuredContent"]["you"]["name"], "codex@laptop")
                    box.revoke()
                    after = client.ask("mcpServer/tool/call", request)
                    self.assertTrue(after["isError"])
                    self.assertEqual(after["structuredContent"]["code"], "sign_in")
            finally:
                box.stop()


if __name__ == "__main__":
    unittest.main()
