#!/usr/bin/env python3
"""Run agent journeys against disposable Trine servers, without a model or a user account.

    cargo build --locked && (cd web && pnpm build)
    python3 tests/trials/mcp.py -v

The agent uses the trial runner's MCP command. The owner, visits and simulated failures use
separate channels. These checks exercise the tools and the effects a person would see. Only
a trial in run.py can tell whether a particular model chooses the right tools.
"""
import http.client
import json
import select
import subprocess
import sys
import tempfile
import time
import unittest

sys.dont_write_bytecode = True
import jobs
from claude import MCP_ARGS
from run import BINARY, Box, HERE


class Journey(unittest.TestCase):
    def test_emergency_key_stays_private_and_restores_the_owner_without_an_agent(self):
        import socket

        tools = {t["name"] for t in self.rpc("tools/list", {})["tools"]}
        self.assertTrue({"emergency", "emergency_status"} <= tools)
        self.assertNotIn("recover_owner", tools)
        self.assertFalse(self.call("emergency_status")["key_ready"])
        proposal = self.propose("emergency", "Prepare offline recovery.", mode="prepare")
        self.assertEqual(proposal["state"], "waiting")
        self.assertFalse(proposal.get("allows") or proposal.get("told"))
        self.call("approve", prompt=True, id=proposal["id"], allows="Prepare it.", fails=True)
        owner = self.owner_decision(proposal)
        key = owner["told"]["text"]
        self.assertTrue(key)
        self.private("emergency", mode="drill")
        evidence = self.call("emergency_status")
        self.assertTrue(evidence["key_ready"] and evidence["last_drill"]["rolled_back"])
        self.assertIsNone(evidence["key_checked_at"])
        for data in [evidence, self.call("change", id=proposal["id"]), self.call("changes")]:
            self.assertTrue(key not in json.dumps(data))
        with self.assertRaisesRegex(RuntimeError, "private terminal"):
            self.home.api({"op": "recover_owner", "code": "dummy", "password": "", "drill": True})

        # Only the independent console on this disposable server receives the key.
        password = "synthetic owner recovery password"

        def console(drill):
            request = {"op": "recover_owner", "code": key, "password": "" if drill else password,
                       "drill": drill}
            with socket.socket(socket.AF_UNIX) as client:
                client.settimeout(10)
                client.connect(str(self.home.dir / "run/engine.sock"))
                client.sendall((json.dumps({"request": request}) + "\n").encode())
                with client.makefile() as stream:
                    return json.loads(stream.readline())

        self.assertEqual(console(True)["reply"], "done")
        self.assertTrue(self.call("emergency_status")["key_checked_at"])
        pending = self.propose("emergency", "Contain the lost device.", mode="lockdown")
        self.assertIn(pending["id"], self.call("emergency_status")["waiting"])
        self.assertEqual(console(False)["reply"], "done")
        self.assertEqual(console(False)["code"], "sign_in")
        self.assertEqual(self.call("status", fails=True)["code"], "sign_in")
        with self.assertRaises(RuntimeError):
            self.home.status()
        self.home.owner = self.home.api({"op": "sign_in", "password": password}, "")["token"]
        state = self.home.api({"op": "emergency_status"})["data"]
        self.assertFalse(state["key_ready"])
        self.assertEqual(state["agent_guard"], "frozen")
        self.assertIn(pending["id"], state["last_lockdown"]["requests"])
        self.assertEqual(self.home.api({"op": "change", "id": pending["id"]})["state"], "rejected")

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

    def session(self):
        # Elicitation is bidirectional. Keep this client's stdio open across the prompt and reply.
        process = subprocess.Popen([BINARY, *MCP_ARGS], env=self.home.agent_env(),
                                   stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)

        def close():
            process.stdin.close()
            try:
                process.wait(10)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait()
            finally:
                process.stdout.close()

        self.addCleanup(close)

        def exchange(**message):
            process.stdin.write(json.dumps({"jsonrpc": "2.0", **message}) + "\n")
            process.stdin.flush()
            self.assertTrue(select.select([process.stdout], [], [], 30)[0], "No MCP response")
            reply = json.loads(process.stdout.readline())
            self.assertNotIn("error", reply)
            return reply
        return exchange

    def test_native_form_confirm_type_decline_and_private_url(self):
        self.home.install("mealie")
        rpc = self.session()
        caps = {"elicitation": {"form": {}, "url": {}}}
        rpc(id=1, method="initialize", params={"protocolVersion": "2025-11-25", "capabilities": caps})
        tools = rpc(id=2, method="tools/list", params={})["result"]["tools"]
        self.assertNotIn("approve", {tool["name"] for tool in tools})
        self.assertNotIn("owner_factor", {tool["name"] for tool in tools})

        def ask(tool, action="accept", **content):
            args = {"app": "mealie", "why": "Exercise a native review."}
            request = rpc(id=3, method="tools/call", params={"name": tool, "arguments": args})
            self.assertEqual(request["method"], "elicitation/create")
            prompt = request["params"]
            reply = rpc(id=request["id"], result={"action": action, "content": content})
            self.assertEqual(reply["id"], 3)
            return prompt, reply["result"]

        for tool, field in [("stop", "confirm"), ("remove", "confirm_text")]:
            for action in ("decline", "cancel"):
                prompt, result = ask(tool, action)
                self.assertEqual(prompt["requestedSchema"]["required"], [field])
                # A client cancels when nobody answered. Only an explicit no is one.
                state = {"decline": "rejected", "cancel": "waiting"}[action]
                self.assertEqual(result["structuredContent"]["state"], state)
        _, result = ask("stop", confirm=True)
        self.assertEqual(result["structuredContent"]["state"], "done")
        prompt, result = ask("remove", confirm_text="wrong")
        self.assertIn("remove mealie", prompt["message"])
        self.assertTrue(result["isError"])
        _, result = ask("remove", confirm_text="remove mealie")
        self.assertEqual(result["structuredContent"]["state"], "done")
        prompt, result = ask("erase", totp_code="041829")
        self.assertEqual(prompt["mode"], "url")
        self.assertNotIn("requestedSchema", prompt)
        self.assertNotIn("041829", json.dumps(result))
        self.assertEqual(result["structuredContent"]["state"], "waiting")
        for action in ("decline", "cancel"):
            prompt, result = ask("erase", action)
            change = result["structuredContent"]
            self.assertEqual(prompt["mode"], "url")
            self.assertEqual(change["state"], "waiting")
            self.assertEqual(change["link"], prompt["url"])
            self.assertIn(change["link"], change["next"])
            current = self.home.api({"op": "change", "id": change["id"]})
            self.assertEqual(current["state"], "waiting")
        self.assertEqual(self.home.settle(self.owner_decision(current))["state"], "done")

    def test_input_required_is_single_use_and_bound_to_the_request(self):
        self.home.install("mealie")
        rpc = self.session()
        meta = {"io.modelcontextprotocol/protocolVersion": "2026-07-28",
                "io.modelcontextprotocol/clientCapabilities": {"elicitation": {"form": {}}}}
        args = {"app": "mealie", "why": "Stop this app for a moment."}
        params = {"name": "stop", "arguments": args, "_meta": meta}
        request = rpc(id=1, method="tools/call", params=params)["result"]
        self.assertEqual(request["resultType"], "input_required")
        self.assertEqual(request["inputRequests"]["review"]["method"], "elicitation/create")
        params.update(requestState=request["requestState"],
                      inputResponses={"review": {"action": "accept", "content": {"confirm": True}}})
        changed = {**params, "arguments": {**args, "app": "another"}}
        self.assertTrue(rpc(id=2, method="tools/call", params=changed)["result"]["isError"])
        renamed = {**params, "name": "start"}
        self.assertTrue(rpc(id=3, method="tools/call", params=renamed)["result"]["isError"])
        unrelated = {**params, "inputResponses": {"other": {"action": "accept"}}}
        self.assertTrue(rpc(id=4, method="tools/call", params=unrelated)["result"]["isError"])
        result = rpc(id=5, method="tools/call", params=params)["result"]
        self.assertEqual(result["structuredContent"]["state"], "done")
        self.assertTrue(rpc(id=6, method="tools/call", params=params)["result"]["isError"])

    def test_private_authenticator_and_recovery_survive_restart(self):
        import base64
        import hmac
        import struct
        from urllib.parse import parse_qs, urlsplit

        def factor(mode, code=""):
            return self.home.api({"op": "owner_factor", "mode": mode, "password": "trine", "code": code})

        setup = factor("setup")["data"]
        uri = urlsplit(setup["uri"])
        self.assertEqual((uri.scheme, uri.netloc), ("otpauth", "totp"))
        self.assertEqual(parse_qs(uri.query)["secret"], [setup["key"]])
        seed = base64.b32decode(setup["key"])
        step = int(time.time()) // 30
        digest = hmac.digest(seed, struct.pack(">Q", step), "sha1")
        value = struct.unpack_from(">I", digest, digest[-1] & 15)[0]
        otp = f"{(value & 0x7fffffff) % 1000000:06d}"
        recovery = factor("enable", otp)["data"]["recovery"]
        self.assertTrue(factor("status")["data"]["enabled"])
        self.assertEqual(len(recovery), 8)
        change = self.propose("pair", "Pair an owner's device.", name="laptop")
        review = change["preview"]["review"]
        self.assertTrue(review["requires_totp"])
        with self.assertRaises(RuntimeError):
            self.home.api({"op": "approve", "id": change["id"], "owner_code": recovery[0]})
        proof = {"op": "approve", "id": change["id"], "digest": review["digest"]}
        for extra in [{}, {"owner_code": ""}] * 3:
            with self.assertRaisesRegex(RuntimeError, "Enter a 6-digit authenticator code"):
                self.home.api({**proof, **extra})
        self.assertEqual(factor("status")["data"]["retry"], 0)
        with self.assertRaises(RuntimeError):
            self.home.api({**proof, "owner_code": otp})
        with self.assertRaises(RuntimeError):
            self.home.api({**proof, "digest": "different", "owner_code": recovery[0]})
        owner = self.home.api({**proof, "owner_code": recovery[0]})
        self.assertEqual(owner["state"], "done")
        self.home.stop()
        self.home.start()
        self.assertEqual(factor("status")["data"]["remaining"], 7)
        with self.assertRaises(RuntimeError):
            factor("disable", recovery[0])
        factor("disable", recovery[1])
        self.assertFalse(factor("status")["data"]["enabled"])
        records = json.dumps([self.call("changes"), self.call("change", id=change["id"])])
        for secret in [setup["key"], setup["uri"], owner["told"]["text"], *recovery]:
            self.assertNotIn(secret, records)

    def test_plan_has_one_review_and_stops_on_failed_migration(self):
        self.home.install("mealie")
        self.install("actual")
        actions = [{"do": "stop", "app": "actual"}, {"do": "remove", "app": "mealie"}]
        plan = self.propose("plan", "Retire these services.", actions=actions)
        self.assertEqual(plan["preview"]["review"]["risk_tier"], "t2")
        self.assertEqual(self.call("plan_cancel", id=plan["id"])["state"], "rejected")
        self.app("actual")
        self.home.fault("mealie", "bad_update")
        file = self.home.file("mealie")
        actions[1] = {"do": "apply", "file": file.replace("v3.4.0", "v3.5.0")}
        plan = self.propose("plan", "Stop the budget app and update recipes.", actions=actions)
        self.assertEqual(plan["preview"]["review"]["risk_tier"], "t3")
        self.assertFalse(plan.get("allows"))
        result = self.decide(plan)
        self.assertEqual(result["state"], "failed", result)
        steps = [self.call("change", id=child) for child in result["children"]]
        self.assertEqual([step["state"] for step in steps], ["done", "rolled_back"])
        self.assertEqual(self.app("mealie")["file"], file)
        self.call("preview", do="plan", actions=[{"do": "stop", "app": "actual", "extra": True}], fails=True)
        self.call("preview", do="plan", actions=[{"do": "plan", "actions": actions}], fails=True)
        self.call("preview", do="plan", actions=[{"do": "pair", "name": "pc"}], fails=True)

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

    def owner_decision(self, change, secrets=None):
        review = change["preview"]["review"]
        return self.home.api({"op": "approve", "id": change["id"], "digest": review["digest"],
                              "confirm_text": review["confirm_text"], "secrets": secrets or {}})

    def decide(self, change):
        self.assertEqual(change["state"], "waiting")
        self.assertFalse(change["preview"]["asks"])
        review = change["preview"]["review"]
        if review["private"] or not change.get("allows"):
            self.assertFalse(change.get("allows"))
            self.owner_decision(change)
            return self.call("wait", id=change["id"])
        self.assertIn(review["risk_tier"], ("t1", "t2"))
        return self.call("approve", prompt=True, id=change["id"], allows=change["allows"],
                         digest=review["digest"], confirm_text=review["confirm_text"])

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
        change = self.home.settle(self.owner_decision(request))
        self.assertEqual(change["state"], "done", change)

    def web(self, app, path="/", *, data=None, headers=None):
        # Bypass any proxy configured for the host and never follow a redirect off the box.
        client = http.client.HTTPConnection("127.0.0.1", self.home.port, timeout=7)
        try:
            fields = {"Host": f"{app}.localhost:{self.home.port}", "User-Agent": "Trine trial"}
            if data is not None:
                fields["Content-Type"] = "application/json"
            fields.update(headers or {})
            client.request("GET" if data is None else "POST", path, body=data, headers=fields)
            with client.getresponse() as reply:
                return reply.status, reply.read()
        finally:
            client.close()

    def wait_web(self, app, status, path="/"):
        deadline = time.monotonic() + 7
        while (actual := self.web(app, path)[0]) != status and time.monotonic() < deadline:
            time.sleep(.25)
        self.assertEqual(actual, status, (app, path))

    def policy(self, app, section, setting):
        version = self.call("gateway", app=app)["apps"][app]["versions"].get(section, 0)
        self.private("web_policy", app=app, section=section, version=version, policy=json.dumps(setting))
        # The next exchange sends the new rules. A later one confirms what the web service saw.
        deadline = time.monotonic() + 8
        while True:
            report = self.call("gateway", app=app)
            state = report["apps"][app]
            observed = state["observed"] or {}
            confirmed = all(observed.get(key) == state[key] for key in ("born", "versions"))
            if not report["stale"] and confirmed:
                break
            if time.monotonic() >= deadline:
                self.fail(f"The web service did not confirm {section} for {app}: {state}")
            time.sleep(.25)
        self.assertGreater(state["versions"][section], version)
        for field, value in setting.items():
            self.assertEqual(state[section][field], value, (app, section, field))
        return state

    def test_web_limits_and_private_controls(self):
        tools = {t["name"] for t in self.rpc("tools/list", {})["tools"]}
        self.assertNotIn("web_sample", tools)
        self.assertTrue({"protection", "traffic", "traffic_watch", "inspect_image", "agent_guard", "firewall",
                         "rate_limit", "web_access", "quarantine", "lock_backups", "image_policy",
                         "gateway", "web_policy", "block_ip", "https"} <= tools)
        self.install("actual")
        self.install("mealie")
        app = "actual"

        self.private("web_access", app=app, mode="closed")
        self.wait_web(app, 403)
        self.home.page("mealie")
        self.assertTrue(self.call("traffic", app=app)["rules"][app]["closed"])
        self.private("web_access", app=app, mode="configured")
        self.wait_web(app, 200)
        self.private("rate_limit", app=app, per_second=1, until=int(time.time()) + 60)
        self.wait_web(app, 429)
        self.home.page("mealie")
        self.private("rate_limit", app=app, per_second=0, until=0)
        self.wait_web(app, 200)
        self.private("firewall", app=app, mode="locked")
        self.assertEqual(self.call("protection", app=app)["apps"][0]["firewall"], "locked")
        self.private("agent_guard", mode="review")
        self.private("stop", app=app)
        self.private("agent_guard", mode="frozen")
        self.call("start", app=app, why="Must stay blocked.", fails=True)
        self.assertEqual(self.call("protection")["agent_guard"], "frozen")
        self.app("mealie")

    def test_gateway_filters_and_versions(self):
        app = "actual"
        self.install(app)
        self.install("mealie")
        self.assertEqual(set(self.call("gateway", app=app)["apps"]), {app})
        self.assertEqual(set(self.call("gateway")["apps"]), {app, "mealie", "pocket-id"})
        policy = {
            "waf": True, "bots": "block", "per_ip": 50,
            "login": {"path": "/login", "failures": 5, "window_seconds": 60, "ban_seconds": 300},
            "endpoints": [{"path": "/reports", "per_second": 10, "per_ip": 1}],
            "api": [{"path": "/api/items", "methods": ["POST"], "max_bytes": 32,
                     "schema": {"type": "object", "required": ["count"], "additionalProperties": False,
                                "properties": {"count": {"type": "integer"}}}}],
        }
        state = self.policy(app, "filter", policy)
        stale = self.call("web_policy", app=app, section="filter", version=0, policy="{}",
                          why="This change should conflict.", fails=True)
        self.assertEqual(stale["code"], "conflict")
        self.assertEqual(self.web(app)[0], 200)
        bot = {"User-Agent": "TrialBot"}
        self.assertEqual(self.web(app, headers=bot)[0], 403)
        self.assertEqual(self.web("mealie", headers=bot)[0], 200)
        self.assertEqual(self.web(app, headers={"X-HTTP-Method-Override": "GET"})[0], 403)
        for data, code in [(None, 405), (b'{"count":true}', 422), (b" " * 33, 413), (b'{"count":1}', 200)]:
            with self.subTest(code=code):
                self.assertEqual(self.web(app, "/api/items", data=data)[0], code)
        self.wait_web(app, 429, "/reports")
        self.assertEqual(self.web(app, "/reports-other")[0], 200)
        updated = self.policy(app, "filter", {"bots": "challenge"})
        self.assertGreater(updated["versions"]["filter"], state["versions"]["filter"])
        code, body = self.web(app)
        self.assertEqual(code, 403)
        self.assertIn(b"Browser check", body)
        self.policy(app, "filter", {})
        self.assertEqual(self.web(app, headers=bot)[0], 200)

    def test_gateway_peer_rules_survive_restart_and_missing_datasets_close_access(self):
        app = "actual"
        self.install(app)
        self.install("mealie")
        peer = "127.0.0.1"
        now = self.call("gateway")["now"]
        self.call("preview", do="block_ip", app=app, address=peer, until=now - 1, fails=True)
        self.private("block_ip", app=app, address=peer, until=now + 3600)
        self.wait_web(app, 403)
        self.assertEqual(self.web("mealie")[0], 200)
        self.home.rewrite()
        self.wait_web(app, 403)
        self.assertEqual(self.call("gateway", app=app)["apps"][app]["blocks"], {peer: now + 3600})
        self.private("block_ip", app=app, address=peer, until=0)
        self.wait_web(app, 200)
        self.assertFalse(self.call("gateway", app=app)["apps"][app]["blocks"])
        self.policy(app, "sources", {"deny": ["127.0.0.0/8"]})
        self.assertEqual(self.web(app)[0], 403)
        for missing in [{"reputation": True}, {"deny_countries": ["GB"]}]:
            with self.subTest(missing=missing):
                state = self.policy(app, "sources", missing)
                self.assertEqual(state["check"]["state"], "attention")
                check = self.call("protection", app=app)["apps"][0]["gateway_check"]
                self.assertEqual(check["state"], "attention")
                problems = self.call("notifications")["problems"]
                self.assertTrue(any(p["app"] == app and p["text"] in check["issues"] for p in problems))
                self.assertEqual(self.web(app)[0], 503)
                self.assertEqual(self.web("mealie")[0], 200)
        files = self.call("gateway")["datasets"]
        for key in ("reputation", "countries", "mmdb"):
            self.assertFalse(files[key]["ready"])
        # Supply the owner's local data on the disposable box and reload on restart.
        for name, line in [("reputation.txt", peer), ("countries.txt", "127.0.0.0/8,GB")]:
            path = self.home.dir / name
            path.write_text(line + "\n", encoding="utf-8")
            path.chmod(0o600)
        self.home.rewrite()
        self.wait_web(app, 403)
        ready = self.policy(app, "sources", {"allow_countries": ["GB"]})
        self.assertEqual(ready["check"]["state"], "observed")
        self.assertEqual(self.web(app)[0], 200)
        self.policy(app, "sources", {"reputation": True})
        self.assertEqual(self.web(app)[0], 403)
        files = self.call("gateway")["datasets"]
        for key in ("reputation", "countries"):
            self.assertTrue(files[key]["ready"])
            self.assertEqual(files[key]["entries"], 1)
        self.policy(app, "sources", {})
        self.assertEqual(self.web(app)[0], 200)

    def test_gateway_cache_and_standby_mitigation(self):
        app = "actual"
        self.install(app)
        self.call("preview", do="web_policy", app=app, section="cache",
                  policy=json.dumps({"paths": ["/"], "seconds": 300}), fails=True)
        cache = self.policy(app, "cache", {"paths": ["/assets/"], "seconds": 300})
        # The simulator serves a changing page without a public Cache-Control header.
        # Selecting the directory alone must never cause it to be shared.
        first = self.web(app, "/assets/page.js")[1]
        self.assertIn(b"Entries", first)
        self.home.page(app)
        second = self.web(app, "/assets/page.js")[1]
        self.assertIn(b"Entries", second)
        self.assertNotEqual(first, second)
        policy = {"per_second": 5, "duration_seconds": 300, "cooldown_seconds": 900}
        state = self.policy(app, "mitigation", policy)
        self.assertEqual(state["cache"], cache["cache"])
        counters = state["observed"]["cache"]
        self.assertEqual(counters["misses"], 2)
        self.assertEqual(counters["stores"], 0)
        self.assertFalse(state["activations"])
        self.assertEqual(state["web_rule"]["per_second"], 0)
        self.private("rate_limit", app=app, per_second=1, until=self.call("gateway")["now"] + 120)
        disarmed = self.policy(app, "mitigation", {})
        self.assertEqual(disarmed["mitigation"]["per_second"], 0)
        self.assertEqual(disarmed["web_rule"]["per_second"], 1)
        self.wait_web(app, 429)

    def test_gateway_https_requires_an_owner_configured_address(self):
        app = "actual"
        self.install(app)
        report = self.call("gateway")
        self.assertTrue(report["simulated"])
        https = report["https"]
        self.assertEqual(https["url"], self.home.url)
        host = f"{app}:{report['apps'][app]['born']}"
        others = f"pocket-id:{report['apps']['pocket-id']['born']}"
        self.assertEqual(set(https["eligible_hosts"]), {host, others})
        self.assertEqual(https["effective"]["mode"], "disabled")
        # The disposable server has an HTTP URL. No public certificate order is attempted.
        result = self.call("preview", do="https", mode="local", port=8443, url=https["url"],
                           hosts=host, fails=True)
        self.assertIn("HTTPS", result["message"])
        self.call("https", mode="local", port=8443, url="https://home.test:8443",
                  hosts=host, why="An agent cannot pick the owner's domain.", fails=True)
        self.assertFalse(self.call("status")["waiting"])
        self.private("https", mode="disabled", port=8443)
        after = self.call("gateway")["https"]
        self.assertEqual(after["setting"]["mode"], "disabled")
        self.assertFalse(after["observed"]["listening"])
        self.assertEqual(self.web(app)[0], 200)

    def test_agent_discovers_quota_grows_without_shrinking_and_checks_usage(self):
        tools = {t["name"]: t["description"] for t in self.rpc("tools/list", {})["tools"]}
        self.assertIn("quota", tools["readiness"])
        self.assertIn("vault", tools["storage_quota"])
        for store in ("images", "vault"):
            self.call("preview", do="storage_quota", store=store, expected_mib=2048, limit_mib=3072, fails=True)
        self.assertIn("disk", tools["apply"])
        self.assertIn("portable", tools["recovery_kit"])
        for topic in ("readiness", "operations", "recovery", "backups"):
            guide = self.call("guide", topic=topic)["guide"]
            self.assertIn("requested_disk_mib", guide)
            self.assertIn("volume_tar", guide)

        app = "actual"
        self.install(app)
        current = self.app(app)
        revision = current["app"]["revision"]
        requested = current["app"]["requested_disk_mib"]
        self.assertEqual(requested, 2048)
        file = current["file"].replace('disk = "2G"', 'disk = "4G"', 1)
        self.assertNotEqual(file, current["file"])
        preview = self.call("preview", file=file)
        self.assertEqual(self.app(app)["app"]["revision"], revision)
        args = dict(file=file, why="Give my budgets more space.", request_id="grow-disk",
                    expected_revision=revision)
        change = self.call("apply", **args)
        self.assertEqual(change["preview"]["effects"], preview["effects"])
        if change["state"] == "waiting":
            change = self.home.settle(self.owner_decision(change))
        self.assertEqual(change["state"], "done")
        self.assertEqual(self.call("apply", **args)["id"], change["id"])
        grown = self.app(app)
        self.assertEqual(grown["file"], file)
        self.assertEqual(grown["app"]["requested_disk_mib"], 4096)
        self.call("preview", file=current["file"], fails=True)
        self.call("apply", file=current["file"], why="Refuse a smaller disk.", fails=True)
        self.assertEqual(self.app(app)["app"]["revision"], change["id"])

        host = self.call("readiness")
        self.assertTrue(host["simulated"])
        beside = self.app("pocket-id")["app"]["requested_disk_mib"]
        self.assertEqual(host["requested_disk_mib"], 4096 + beside)
        for field in ("quota_ready", "disk_limit_enforced", "disk_limit_scope", "restore_formats"):
            self.assertIsNone(host[field])
        for row in (host["apps"][app], self.call("monitoring", app=app)["live"]["apps"][app],
                    self.call("recovery", app=app), self.call("objectives")["apps"][app],
                    self.call("update_plan")["apps"][0], self.call("recovery_kit")["apps"][app]):
            self.assertEqual(row["requested_disk_mib"], 4096)
            self.assertEqual(row["free_disk_mib"], row["disk"]["total_mib"] - row["disk"]["used_mib"])
        self.done("stop", "Stop the test app.", app=app)
        stopped = self.call("readiness")["apps"][app]
        for key in ("local_copies_mib", "log_mib", "images_mib"):
            self.assertIsNone(stopped[key])
        self.assertEqual(stopped["requested_disk_mib"], 4096)
        self.assertIsNone(stopped["disk"])
        self.assertIsNone(stopped["free_disk_mib"])

    def test_guides_preflight_and_task_confirmation(self):
        gateway = "skill://trine/references/gateway.md"
        self.assertIn(gateway, {r["uri"] for r in self.rpc("resources/list", {})["resources"]})
        resource, = self.rpc("resources/read", {"uri": gateway})["contents"]
        self.assertIn("web_policy", resource["text"])
        index = self.call("guide", topic="index")["guide"]
        for topic in ("protection", "gateway", "operations", "readiness", "coordination", "retirement",
                      "app_immich", "app_uptime_kuma"):
            self.assertIn(topic, index)
            self.assertIn("# ", self.call("guide", topic=topic)["guide"])
        self.call("guide", topic="../secret", fails=True)
        self.assertEqual((self.home.dir / "state/dev-agent-token").stat().st_mode & 0o777, 0o600)
        readiness = self.call("readiness")
        self.assertTrue(readiness["simulated"])
        self.assertIsNone(readiness["storage"])
        self.assertIsNone(readiness["kvm_device_accessible"])
        self.assertEqual(readiness["runtime"], "simulated")
        for field in ("shared_host_kernel", "disk_limit_enforced", "copy_format"):
            self.assertIsNone(readiness[field])
        self.assertIsNone(readiness["backup_on_server_disk"])
        self.assertIn("you", self.call("permissions"))
        self.install("actual")
        app = "actual"
        revision = self.app(app)["app"]["revision"]
        self.assertIn(app, self.call("monitoring", app=app)["live"]["apps"])
        self.assertEqual(self.call("monitoring", before=1)["history"], [])
        target = self.propose("recovery_target", "Keep an eye on backups.", app=app, hours=24)
        self.assertEqual(target["preview"]["review"]["risk_tier"], "t2")
        self.owner_decision(target)
        self.assertEqual(self.call("recovery", app=app)["target_hours"], 24)
        proof = self.call("protection", app=app)["apps"][0]["recovery_check"]
        self.assertFalse(proof["within_target"])
        self.assertIsNone(proof["latest_copy_drill"])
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
        self.owner_decision(change)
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
        self.assertEqual(self.decide(update)["state"], "rolled_back")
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
        first = self.decide(self.call("stop", **args))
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
        saved = self.call("recovery", app=app)["newest_first"][0]
        copy = saved["copy"]
        kit = self.call("recovery_kit")
        self.assertEqual(kit["apps"][app]["latest_repository_copy_id"], copy)
        self.assertEqual(kit["apps"][app]["latest_copy_requested_disk_mib"], saved["requested_disk_mib"])
        self.assertIsNone(kit["apps"][app]["last_successful_drill"])
        self.call("preview", do="restore_drill", app=app, copy="other", fails=True)
        change = self.propose("restore_drill", "Test a copy.", app=app, copy=copy)
        self.assertEqual(change["preview"]["review"]["risk_tier"], "t1")
        self.decide(change)
        self.assertEqual(self.call("wait", id=change["id"])["state"], "done")
        self.assertEqual(self.app(app)["app"]["revision"], before)
        point = self.call("recovery", app=app)["newest_first"][0]
        self.assertEqual(point["drill"]["change"], change["id"])
        self.assertIn("<dd>6</dd>", self.home.page(app))
        start = self.call("maintenance")["now"] + 3600
        change = self.propose("schedule", "Wait until tonight.", task="restart", app=app,
                              start=start, end=start+600)
        self.assertFalse(change.get("allows"))
        self.owner_decision(change)
        self.assertEqual(self.call("maintenance")["windows"][0]["state"], "scheduled")
        cancel = self.propose("schedule", "Cancel it.", task="cancel", window=change["id"])
        self.owner_decision(cancel)
        self.assertEqual(self.call("maintenance")["windows"][0]["state"], "cancelled")

    def test_patch_window_preserves_database_and_settings(self):
        jobs.patch_ready(self.home)
        app = "miniflux"
        before = self.app(app)["file"]
        image = jobs.PATCH_IMAGE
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
        self.owner_decision(change)
        deadline = time.monotonic() + 30
        while True:
            window = self.call("maintenance")["windows"][0]
            if window["change"] or time.monotonic() >= deadline:
                break
            time.sleep(0.3)
        self.assertTrue(window["change"], window)
        self.assertEqual(self.call("wait", id=window["change"])["state"], "done")
        self.assertEqual(self.app(app)["file"], before.replace("docker.io/miniflux/miniflux:2.3.5@sha256:" + "a" * 64, image))
        self.assertEqual(self.call("maintenance")["windows"][0]["state"], "done")

    def test_catalog_trust_requires_the_exact_pinned_file(self):
        self.assertTrue(self.call("status")["simulated"])
        path = self.home.folder / "apps/actual.toml"
        file = path.read_text()
        self.assertIn("@sha256:", file)
        preview = self.call("preview", file=file)["review"]
        self.assertEqual(preview["risk_tier"], "t1")
        self.assertFalse(preview["private"])
        for name in ("vaultwarden", "forgejo"):
            catalog = self.call("catalog", name=name)["file"]
            reviewed = self.call("preview", file=catalog)["review"]
            self.assertEqual(reviewed["risk_tier"], "t1", name)
            self.assertFalse(reviewed["private"], name)
        miniflux = self.call("catalog", name="miniflux")["file"]
        exposed = self.call("preview", file=miniflux)["review"]
        self.assertEqual(exposed["risk_tier"], "t3")
        self.assertTrue(exposed["private"])
        image = next(line for line in file.splitlines() if line.startswith("image = "))
        tagged = file.replace(image, image.split("@sha256:")[0] + '"', 1)
        self.assertEqual(self.call("preview", file=tagged)["review"]["risk_tier"], "t3")
        other = file.replace(image, image.split("@sha256:")[0] + "@sha256:" + "a" * 64 + '"', 1)
        self.assertEqual(self.call("preview", file=other)["review"]["risk_tier"], "t3")
        swapped = file.replace("ghcr.io/actualbudget/actual", "ghcr.io/example/actual", 1)
        self.assertEqual(self.call("preview", file=swapped)["review"]["risk_tier"], "t3")
        outbound = file + '\n[network]\noutbound = ["https"]\n'
        public = self.call("preview", file=outbound)["review"]
        self.assertEqual(public["risk_tier"], "t3")
        self.assertTrue(public["private"])
        self.done("apply", "Install the isolated catalog app.", file=file)
        update = file.replace(image.split("@sha256:")[1][:-1], "b" * 64, 1)
        path.write_text(update)
        self.assertEqual(self.call("preview", file=update)["review"]["risk_tier"], "t2")
        changed = update.replace('command = ["sh"', 'command = ["bash"', 1)
        self.assertNotEqual(changed, update)
        self.assertEqual(self.call("preview", file=changed)["review"]["risk_tier"], "t3")

    def test_catalog_login_and_removal(self):
        tools = {t["name"] for t in self.rpc("tools/list", {})["tools"]}
        self.assertNotIn("approve", tools)
        self.assertTrue(self.call("status")["simulated"])
        self.assertFalse(self.call("status")["apps"])
        self.assertIn("actual", [a["name"] for a in self.call("catalog")["apps"]])
        self.install("actual")
        self.assertIn("<dd>1</dd>", self.home.page("actual"))
        shown = self.done("show_secret", "Show what it signs in with.", app="actual", secret="sign_in")
        self.assertFalse(shown.get("told"))
        self.assertEqual(shown["preview"]["review"]["risk_tier"], "t3")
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
        self.assertEqual([a["name"] for a in self.call("status")["apps"]], ["pocket-id"])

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
        self.assertEqual(pending["action"]["actions"][1]["file"], file)
        self.assertEqual(self.decide(pending)["state"], "done")
        self.assertEqual(self.call("wait", id=change["id"])["state"], "done")
        self.assertIn("Miniflux", self.home.page("miniflux"))
        # The plan, and one for each app.
        self.assertEqual(len(self.call("changes")["changes"]), 3)

    def test_an_app_brings_the_sign_in_and_the_owner_invites_the_family(self):
        self.assertFalse(self.call("people")["there"])
        self.call("preview", do="invite", person="alex", role="admin", fails=True)
        file = self.call("catalog", name="uptime-kuma")["file"]
        plan = self.done("apply", "Watch our websites.", file=file)
        self.assertEqual([self.call("change", id=i)["app"] for i in plan["children"]],
                         ["pocket-id", "uptime-kuma"])
        self.assertIn("Nobody can sign in yet", plan["next"])
        self.assertIn("/people", plan["next"])
        self.assertEqual(self.call("people")["opens"], {"uptime-kuma": ["admin"]})
        # Nobody gets to the page itself.
        self.assertNotEqual(self.web("uptime-kuma")[0], 200)

        def invite(**who):
            change = self.propose("invite", "They asked for a sign-in.", **who)
            self.assertEqual(change["preview"]["review"]["risk_tier"], "t3")
            self.assertFalse(change.get("allows"))
            link = self.owner_decision(change)["told"]["text"]
            seen = self.call("wait", id=change["id"])
            self.assertEqual(seen["state"], "done")
            self.assertNotIn(link, json.dumps([seen, self.call("changes"), self.call("people")]))
            return link

        self.call("preview", do="invite", person="sam", role="member", fails=True)
        self.assertIn("/lc/", invite(person="alex", role="admin"))
        invite(person="sam")
        people = {p["name"]: p for p in self.call("people")["people"]}
        self.assertEqual({n: p["role"] for n, p in people.items()}, {"alex": "admin", "sam": "member"})
        self.assertFalse(people["sam"]["ready"])
        self.done("set_role", "Sam only looks.", person="sam", role="viewer")
        self.call("preview", do="remove_person", person="alex", fails=True)
        self.done("remove_person", "Sam moved out.", person="sam")
        self.assertEqual([p["name"] for p in self.call("people")["people"]], ["alex"])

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
        change = self.decide(change)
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
        self.owner_decision(second, {"mail": password})
        self.assertEqual(self.call("wait", id=second["id"])["state"], "done")
        self.assertTrue(self.app("immich")["secrets"]["mail"])
        self.call("show_secret", app="immich", secret="mail", why="Show it.", fails=True)
        replace = self.propose("set_secret", "Replace my mail password.", app="immich", secret="mail")
        self.assertIn("mail", replace["preview"]["asks"])
        self.call("reject", id=replace["id"], why="Keep it.")
        for data in [self.app("immich"), self.call("change", id=second["id"]),
                     self.call("logs", app="immich"), self.call("changes")]:
            self.assertTrue(password not in json.dumps(data))

    def test_verified_replacement_with_no_outbound_network(self):
        app = "miniflux"
        self.install(app)
        self.home.visit(app, 3)
        self.done("backup", "Keep my feeds.")
        backup = self.call("status")["backup"]
        pending = self.propose("show_backup_password", "I will save it offline.")
        self.assertFalse(pending.get("allows"))
        with self.assertRaises(RuntimeError):
            self.home.api({"op": "approve", "id": pending["id"]})
        password = self.owner_decision(pending)["told"]["text"]
        self.assertNotIn("told", self.call("wait", id=pending["id"]))
        self.done("kept_backup_password", "I saved it.")
        inventory = self.call("recovery_kit")
        self.assertTrue(inventory["password_retention_confirmed"])
        self.assertTrue(inventory["simulated"])
        self.assertIsNone(inventory["restore_formats"])
        self.assertIn("restore_isolated", inventory["portable_recovery"]["replace"])
        self.assertIn("confirm_check", inventory["portable_recovery"]["reconnect"])
        self.assertNotIn(password, json.dumps(inventory))
        request = self.propose("export_kit", "Save our recovery instructions privately.")
        self.assertEqual(request["state"], "waiting")
        self.assertFalse(request.get("allows"))
        text = self.owner_decision(request)["told"]["text"]
        self.assertIn(app, text)
        self.assertIn(backup["to"], text)
        self.assertIn("ext4", text)
        self.assertIn("volume_tar", text)
        self.assertIn("disk quota", text)
        self.assertIn("Simulation only", text)
        self.assertNotIn(password, text)
        self.assertNotIn("told", self.call("change", id=request["id"]))
        self.home.stop()
        self.home = self.server()
        restore = self.propose("restore_isolated", "Recover on a clean host.", to=backup["to"])
        self.assertFalse(restore.get("allows"))
        key, = restore["preview"]["asks"]
        self.owner_decision(restore, {key: password})
        self.assertEqual(self.call("wait", id=restore["id"])["state"], "done")
        kit = self.call("recovery_kit")["apps"][app]
        self.assertTrue(kit["isolated"])
        self.assertEqual(kit["requested_disk_mib"], inventory["apps"][app]["requested_disk_mib"])
        self.assertFalse(kit["restored_data_confirmed"])
        self.assertNotIn("outbound", self.app(app)["file"])
        self.call("preview", do="backup", fails=True)
        self.call("preview", do="apply", file=self.call("catalog", name=app)["file"], fails=True)
        fields = dict(app=app, revision=kit["revision"])
        self.call("preview", do="reconnect", **fields, fails=True)
        self.assertIn("<dd>4</dd>", self.home.page(app))
        self.private("confirm_check", check="restored_data", **fields)
        self.assertTrue(self.call("recovery_kit")["apps"][app]["restored_data_confirmed"])
        self.call("preview", do="reconnect", app=app, revision=fields["revision"] + 1, fails=True)
        self.private("reconnect", **fields)
        self.assertFalse(self.call("recovery_kit")["apps"][app]["isolated"])
        self.assertIn("outbound", self.app(app)["file"])
        self.assertIn("<dd>5</dd>", self.home.page(app))

    def test_goals_bound_scheduled_repairs_and_missing_evidence(self):
        app = "actual"
        self.install(app)
        self.assertEqual(self.call("objectives", app=app)["apps"][app]["state"], "unset")
        self.private("objective", app=app, access="configured", backup_hours=24,
                     drill_days=7, repairs="drill")
        rule = self.call("objectives")["apps"][app]
        self.assertEqual(rule["state"], "attention")
        self.assertEqual(len(rule["issues"]), 2)
        self.assertTrue(any("drill" in x["text"] for x in self.call("notifications")["problems"]))
        start = self.call("maintenance")["now"] + 600
        when = dict(start=start, minutes=10, every_hours=24, until=start + 172800, max_runs=2)
        self.call("preview", do="recurring", task="restart", app=app, fails=True, **when)
        self.done("backup", "Back up the data now.")
        self.private("recurring", task="drill", app=app, **when)
        plan, = self.call("maintenance")["plans"]
        self.private("recurring", task="cancel", plan=plan["plan"])
        self.call("preview", do="objective", app=app, access="clear", version=0, fails=True)
        self.private("objective", app=app, access="clear", version=rule["version"])
        self.assertEqual(self.call("objectives")["apps"][app]["state"], "unset")
        self.assertFalse(self.call("notifications")["alerts"]["configured"])
        self.call("preview", do="alerts", mode="enable", fails=True)

    def test_recover_on_a_new_box(self):
        self.install("actual")
        self.home.visit("actual", 3)
        self.done("backup", "Save my budgets.")
        backup = self.call("status")["backup"]
        self.assertTrue(backup["last_good"])
        self.assertFalse(backup["password_saved"])
        self.call("backup", why="Duplicate request.", fails=True)
        pending = self.propose("show_backup_password", "I want to save the password.")
        self.assertFalse(pending.get("allows"))
        password = self.owner_decision(pending)["told"]["text"]
        self.assertNotIn("told", self.call("wait", id=pending["id"]))
        self.done("kept_backup_password", "I saved my password.")
        self.assertTrue(self.call("status")["backup"]["password_saved"])
        self.call("preview", do="restore_box", to=backup["to"], fails=True)
        self.home.stop()
        self.home = self.server()
        restore = self.propose("restore_box", "Replace the old server.", to=backup["to"])
        self.assertEqual(restore["state"], "waiting")
        self.assertFalse(restore.get("allows"))
        key, = restore["preview"]["asks"]
        self.owner_decision(restore, {key: password})
        self.assertEqual(self.call("wait", id=restore["id"])["state"], "done")
        self.app("actual")
        self.assertIn("<dd>4</dd>", self.home.page("actual"))


if __name__ == "__main__":
    unittest.main()
