"""Codex CLI's stdio app-server protocol for simulated Trine trials."""
import json
import select
import subprocess
import time


class AppServer:
    def __init__(self, folder, env, options=(), *, interactive=False, model=None):
        self.process = subprocess.Popen(
            ["codex", "app-server", "--stdio", *options], cwd=folder, env=env, bufsize=0,
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
        self.interactive = interactive
        self.number = 0
        try:
            self.ask("initialize", {"clientInfo": {"name": "trine_trial", "version": "1"},
                                    "capabilities": {"experimentalApi": True}})
            self.send({"method": "initialized", "params": {}})
            thread = self.ask("thread/start", {"cwd": str(folder), "ephemeral": True, "model": model,
                                               "sandbox": "read-only",
                                               "approvalPolicy": "on-request" if interactive else "never"})
            self.thread = thread["thread"]["id"]
            self.tools = self.discover()
        except BaseException:
            self.close()
            raise

    def discover(self):
        deadline = time.monotonic() + 20
        while time.monotonic() < deadline:
            status = self.ask("mcpServerStatus/list", {"threadId": self.thread, "serverName": "trine"})
            for entry in status["data"]:
                if entry["name"] == "trine" and entry["tools"]:
                    return entry["tools"]
            time.sleep(0.2)
        raise RuntimeError("Codex did not discover Trine's tools")

    def close(self):
        self.process.stdin.close()
        try:
            self.process.wait(timeout=5)
        except subprocess.TimeoutExpired:
            self.process.kill()
            self.process.wait()
        self.process.stdout.close()

    def send(self, message):
        self.process.stdin.write((json.dumps(message) + "\n").encode())

    def receive(self):
        if not select.select([self.process.stdout], [], [], 180)[0]:
            raise TimeoutError("No response from Codex")
        line = self.process.stdout.readline()
        if not line:
            raise RuntimeError("Codex app server exited")
        return json.loads(line)

    def ask(self, method, params):
        self.number += 1
        self.send({"id": self.number, "method": method, "params": params})
        while True:
            reply = self.receive()
            if "method" in reply:
                if "id" in reply:
                    raise RuntimeError(f"Unexpected Codex request for {reply['method']}")
                continue  # Startup and status notifications.
            if reply.get("id") != self.number or "error" in reply:
                raise RuntimeError(f"Codex {method} failed: {reply.get('error', {}).get('message')}")
            return reply["result"]

    def decide(self, request):
        """A terminal operator may allow a single Trine tool call. No persistent grants."""
        params = request["params"]
        meta = params.get("_meta") or {}
        if not (self.interactive and request["method"] == "mcpServer/elicitation/request"
                and params.get("mode") == "form" and params.get("serverName") == "trine"
                and meta.get("codex_approval_kind") == "mcp_tool_call"
                and meta.get("tool_name") in self.tools):
            raise RuntimeError(f"Unexpected request for {request['method']}")
        print(json.dumps({"tool": meta["tool_name"], "arguments": meta.get("tool_params")}, indent=2))
        allow = input("Allow this Trine tool call once? [y/N] ").strip().lower() == "y"
        answer = {"action": "accept" if allow else "decline", "content": {} if allow else None}
        self.send({"id": request["id"], "result": answer})

    def chat(self, prompt, log):
        """Let the signed-in model choose its tools. Keep the thread open for clarification."""
        if "approve" in self.tools:
            raise RuntimeError("Model trials must leave Trine approval to the separate owner")
        # Unlike codex exec, app-server can inherit other servers from the user's profile.
        # The full inventory can lag the server-specific discovery during startup.
        # Never start a turn with an unknown or additional MCP server.
        for _ in range(25):
            inventory = self.ask("mcpServerStatus/list", {"threadId": self.thread})
            names = [s["name"] for s in inventory["data"]]
            if inventory.get("nextCursor") or (names and names != ["trine"]):
                raise RuntimeError("Use a Codex profile with no other MCP servers for an interactive trial")
            if names:
                break
            time.sleep(0.2)
        else:
            raise RuntimeError("Codex did not publish the Trine MCP inventory")
        calls, errors, answers = [], [], []
        with open(log, "a") as transcript:
            while prompt:
                transcript.write(json.dumps({"owner": prompt}) + "\n")
                self.ask("turn/start", {"threadId": self.thread, "input": [{"type": "text", "text": prompt}]})
                while True:
                    event = self.receive()
                    if "id" in event:
                        self.decide(event)
                        continue
                    method = event["method"]
                    if method == "turn/completed":
                        if event["params"]["turn"]["status"] != "completed":
                            raise RuntimeError("Codex did not finish the turn")
                        break
                    if method != "item/completed":
                        continue
                    item = event["params"]["item"]
                    if item["type"] == "mcpToolCall":
                        if item["server"] != "trine":
                            raise RuntimeError("Unexpected MCP server during Trine trial")
                        tool = f"{item['server']}.{item['tool']}"
                        calls.append(tool)
                        if item["status"] == "failed":
                            errors.append(tool)
                    elif item["type"] == "agentMessage":
                        answers.append(item["text"])
                        print(item["text"])
                    else:
                        continue
                    transcript.write(json.dumps(item) + "\n")
                prompt = input("Owner follow-up (Enter to finish this turn): ").strip()
        return calls, errors, "\n".join(answers)
