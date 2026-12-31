"""Optional loopback acceptance tests for independent products, see docs/widgets.md."""
from contextlib import contextmanager
from datetime import datetime, timezone
import http.client
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import secrets
import socket
import ssl
import subprocess
import sys
import tempfile
import threading
import time
import unittest
from unittest.mock import patch

WIDGETS = Path(__file__).resolve().parents[1] / "scripts/widgets"
sys.path.insert(0, str(WIDGETS))
from serve import Registry


def address():
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        return f"127.0.0.1:{sock.getsockname()[1]}"


def call(addr, path, key, data=None, expected=200, response_headers=None):
    conn = http.client.HTTPConnection(addr, timeout=10)
    try:
        headers = {"Authorization": "Bearer " + key, "Content-Type": "application/json"}
        conn.request("GET" if data is None else "POST", path,
                     None if data is None else json.dumps(data), headers)
        response = conn.getresponse()
        if response.status != expected:
            raise AssertionError(f"{path} returned {response.status}, expected {expected}")
        if response_headers is not None:
            response_headers.update((k.lower(), v) for k, v in response.getheaders())
        return json.loads(response.read())
    finally:
        conn.close()


class Model(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def reply(self, value):
        payload = json.dumps(value).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(payload)))
        self.end_headers()
        self.wfile.write(payload)

    def do_GET(self):
        self.reply({"data": [{"id": "widget-model"}]})

    def do_POST(self):
        payload = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        if self.path == "/embed":
            self.reply([[0.125] * 384 for _ in payload["inputs"]])
            return
        self.reply({"model": "widget-model", "choices": [{"finish_reason": "stop",
                    "message": {"role": "assistant", "content": "fixture"}}],
                    "usage": {"prompt_tokens": 9, "completion_tokens": 2, "total_tokens": 11}})


class Products(unittest.TestCase):
    def setUp(self):
        root = tempfile.TemporaryDirectory()
        self.addCleanup(root.cleanup)
        self.root = Path(root.name)
        self.env = {"HOME": root.name, "PATH": os.environ["PATH"], "TOKIO_WORKER_THREADS": "2"}
        self.key = secrets.token_hex(32)

    def file(self, name, data):
        path = self.root / name
        path.write_text(data if isinstance(data, str) else json.dumps(data))
        path.chmod(0o600)
        return path

    def run_cli(self, *args, **env):
        return subprocess.run(args, check=True, timeout=45, cwd=self.root, env=self.env | env,
                              stdin=subprocess.DEVNULL, capture_output=True).stdout

    @contextmanager
    def service(self, addr, *args, stdout=subprocess.DEVNULL, **env):
        with subprocess.Popen(args, cwd=self.root, env=self.env | env, stdin=subprocess.DEVNULL,
                              stdout=stdout, stderr=subprocess.DEVNULL) as child:
            try:
                for _ in range(900):
                    if child.poll() is not None:
                        self.fail(f"{Path(args[0]).name} exited at startup")
                    try:
                        with socket.create_connection(("127.0.0.1", int(addr.split(":")[1])), timeout=1):
                            break
                    except OSError:
                        time.sleep(.05)
                else:
                    self.fail("Service did not become ready")
                yield
            finally:
                child.terminate()
                try:
                    child.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    child.kill()

    def source(self, kind, addr=None, **settings):
        entry = dict(id="source", node="east", agent="atlas", resource="product", kind=kind, **settings)
        if addr:
            entry.update(origin="http://" + addr, credential_env="WIDGET_TEST_KEY")
        registry = Registry({"version": 1, "sources": [entry]})
        binding = registry.handle({"op": "manifest"})["sources"][0]["binding"]

        def query(op="read", **kwargs):
            with patch.dict(os.environ, WIDGET_TEST_KEY=self.key):
                return registry.handle(dict(op=op, source="source", binding=binding, **kwargs))["data"]
        return query

    @unittest.skipUnless(os.getenv("WIDGET_CGROUP"), "set WIDGET_CGROUP")
    def test_resources(self):
        out = self.root / "usage.json"
        self.run_cli(sys.executable, "-B", WIDGETS / "resource_report.py", "atlas", out,
                     "fixture=" + os.environ["WIDGET_CGROUP"], "--once", "--interval", "1")
        data = self.source("report", view="performance", path=str(out))()
        self.assertGreaterEqual(float(data["metrics"]["Average CPU cores"]), 0)
        self.assertGreaterEqual(float(data["metrics"]["Current memory (MiB)"]), 0)
        self.assertEqual(data["items"][0]["title"], "fixture")
        self.assertNotIn(os.environ["WIDGET_CGROUP"], json.dumps(data))

    def test_https_report(self):
        # A private CA is scoped to this source. A redirect must not receive
        # a second authenticated request, even if it returns to this same port.
        certificate = self.root / "fixture.crt"
        private = self.root / "fixture.key"
        self.run_cli("openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes",
                     "-days", "1", "-keyout", private, "-out", certificate,
                     "-subj", "/CN=localhost", "-addext", "subjectAltName=IP:127.0.0.1")
        paths = []
        key = self.key

        class Report(Model):
            def do_GET(self):
                paths.append(self.path)
                if self.headers.get("Authorization") != "Bearer " + key:
                    self.send_error(403)
                elif len(paths) == 1:
                    self.reply(dict(version=1, agent="atlas", observed=int(time.time()*1000),
                                    items=[{"title": "Connected"}]))
                else:
                    self.send_response(302)
                    self.send_header("Location", "/different-service")
                    self.end_headers()

        context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        context.load_cert_chain(certificate, private)
        server = ThreadingHTTPServer(("127.0.0.1", 0), Report)
        server.socket = context.wrap_socket(server.socket, server_side=True)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)
        settings = dict(view="sessions", credential_env="WIDGET_TEST_KEY",
                        origin=f"https://127.0.0.1:{server.server_port}")
        with self.assertRaises(ssl.SSLCertVerificationError):
            self.source("report", **settings)()
        trusted = self.source("report", ca_file=str(certificate), **settings)
        self.assertEqual(trusted()["items"][0]["title"], "Connected")
        with self.assertRaises(ValueError):
            trusted()
        self.assertEqual(paths, ["/v1/widgets/source"] * 2)

    @unittest.skipUnless(os.getenv("GATEWAY_BIN"), "set GATEWAY_BIN")
    def test_gateway(self):
        admin, worker = address(), address()
        config = self.file("gateway.json", {"routes": {"deploy": {
            "method": "POST", "url": "https://localhost.localdomain/operation"}},
            "agents": {"atlas": ["deploy"]}})
        with self.service(admin, os.environ["GATEWAY_BIN"], config,
                          GATEWAY_ADMIN_BIND=admin, GATEWAY_AGENT_BIND=worker,
                          GATEWAY_OPERATOR_DB=str(self.root / "operator.db"),
                          GATEWAY_ADMIN_KEY=self.key, GATEWAY_PRODUCTION="0"):
            self.key = call(admin, "/v1/auth/setup", self.key, {
                "username": "widget-owner", "password": secrets.token_hex(32)}, 201)["token"]
            grant = call(admin, "/v1/keys", self.key, {
                "agent": "atlas", "routes": ["deploy"], "ttl_seconds": 300}, 201)
            pending = call(worker, "/v1/proxy/deploy", grant["key"], {"text": "private"}, 428)
            result = self.source("gateway", admin)()
            self.assertEqual(len(result["reviews"]), 1)
            self.assertEqual(result["items"][0]["title"], "Workload access")
            self.assertIn("deploy", result["items"][0]["detail"])
            self.assertEqual(result["reviews"][0]["title"], "deploy")
            self.assertIn(pending["approval_id"], result["reviews"][0]["detail"])
            self.assertGreater(result["reviews"][0]["expires"], time.time() * 1000)
            for secret in ("private", grant["key"], self.key):
                self.assertNotIn(secret, json.dumps(result))

    @unittest.skipUnless(os.getenv("ROUTER_BIN"), "set ROUTER_BIN")
    def test_router(self):
        server = ThreadingHTTPServer(("127.0.0.1", 0), Model)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)
        addr = address()
        config = self.file("router.json", {
            "listener_mode": "loopback", "bind": "127.0.0.1", "port": int(addr.split(":")[1]),
            "routes": [{"name": "local", "kind": "local",
                        "base_url": f"http://127.0.0.1:{server.server_port}/v1",
                        "model": "widget-model", "safe_concurrency": 1, "context_limit": 32768,
                        "adapter_version": "synthetic-v1", "enabled": True, "capabilities": ["text"]}],
            "aliases": {"small": {"context_limit": 32768, "capabilities": ["text"],
                                   "routes": [{"route": "local", "priority": 0}]}},
            "credentials": [{"name": "test", "class": "batch", "key_file": str(self.file("router.key", self.key)),
                             "aliases": ["small"], "allowed_routes": ["local"], "operator": True,
                             "requests_per_minute": 60, "burst": 60, "max_in_flight": 1}]})
        audit = self.root / "requests.jsonl"
        with audit.open("wb") as log, self.service(addr, os.environ["ROUTER_BIN"], config, stdout=log):
            for _ in range(60):
                if call(addr, "/status", self.key)["routes"]["local"]["state"] in ("ready", "serving"):
                    break
                time.sleep(.1)
            else:
                self.fail("The local model did not finish qualification")
            headers = {}
            call(addr, "/v1/chat/completions", self.key, {"model": "small",
                 "messages": [{"role": "user", "content": "private"}]}, response_headers=headers)
            raw = call(addr, "/status", self.key)
            result = self.source("router", addr, audit=True)()
            self.assertEqual(result["metrics"]["requests_total"], raw["requests_total"])
            self.assertGreater(result["metrics"]["requests_total"], 0)
            self.assertIn("total_tokens 11", result["items"][0]["detail"])
            self.assertEqual(result["metrics"]["Final requests observed"], 1)
            self.assertEqual(result["metrics"]["Reported tokens"], 11)
            self.assertEqual(result["metrics"]["Token samples / final requests"], "1 / 1")
            self.assertNotIn("private", json.dumps(result))
            self.assertNotIn(self.key, json.dumps(result))

            for _ in range(60):
                if b"request body completed" in audit.read_bytes():
                    break
                time.sleep(.05)
        key = headers["x-request-id"]
        receipt = self.file("charges.jsonl", dict(agent="atlas", request_id=key, cost_microusd=3500))
        out = self.root / "spend.json"
        self.run_cli(sys.executable, "-B", WIDGETS / "billing_report.py", "atlas", out,
                     "--audit", audit, "--receipts", receipt, "--class", "batch",
                     "--since", "2000-01-01T00:00:00Z", "--until", datetime.now(timezone.utc).isoformat())
        data = self.source("report", view="billing", path=str(out))()
        self.assertEqual(data["metrics"]["Reconciled spend (USD)"], "$0.003500")
        self.assertEqual(data["metrics"]["Reported tokens"], "11")
        self.assertNotIn(key, out.read_text())
        self.assertNotIn("private", out.read_text())

    @unittest.skipUnless(os.getenv("SOULSTEADS_BIN"), "set SOULSTEADS_BIN")
    def test_home(self):
        home = self.root / "atlas"
        self.run_cli(os.environ["SOULSTEADS_BIN"], "create", "atlas", "--runtime", "codex",
                     "--no-skills", "--path", home)
        result = self.source("home", path=str(home))()
        self.assertEqual(result["metrics"]["runtime"], "codex")
        self.assertEqual(result["metrics"]["name"], "atlas")

    @unittest.skipUnless(os.getenv("SUITE_CHANNELS"), "set SUITE_CHANNELS")
    def test_suite(self):
        channels = os.environ["SUITE_CHANNELS"]
        entry = dict(id="suite", kind="manager", node="east", resource="console", path=channels,
                     checkouts={"manager": str(WIDGETS.parents[1])})
        registry = Registry({"version": 1, "sources": [entry]})
        source = registry.handle({"op": "manifest"})["sources"][0]
        self.assertNotIn("agent", source)
        rows = registry.handle(dict(op="read", source="suite", binding=source["binding"]))["data"]["items"]
        manager = next(row for row in rows if row["title"] == "manager")
        self.assertIn("files match", manager["detail"])
        self.assertIn("Suite pin", manager["detail"])
        self.assertEqual(manager["state"], "Installation unknown")

    @unittest.skipUnless(os.getenv("HERMES_PYTHON"), "set HERMES_PYTHON")
    def test_hermes(self):
        home = self.root / "profile"
        home.mkdir(mode=0o700)
        python = os.environ["HERMES_PYTHON"]
        self.run_cli(python, "-I", "-B", "-c", """
import persistence_assembly as pa
from persistence.conversation.sessions import NewSession
from persistence.conversation.usage import UsageDelta, TokenCounts
with pa.open_persistence(pa.profile_scope(), eager=True) as db:
    db.sessions.create(NewSession(session_id="example", source="cli", model="demo",
                                 system_prompt="private prompt", cwd="/private/path"))
    db.usage.queue_usage("example", UsageDelta(tokens=TokenCounts(12, 5), api_call_count=1,
                                               estimated_cost_usd=0.005))
    db.usage.flush_usage()
    db.sessions.end("example", "done")
""", HERMES_HOME=str(home))
        report = self.root / "sessions.json"
        self.run_cli(python, "-I", "-B", WIDGETS / "hermes_report.py", home, "builder", report)
        result = self.source("report", view="sessions", target="builder", path=str(report))()
        self.assertEqual(report.stat().st_mode & 0o777, 0o600)
        self.assertNotIn("private", report.read_text())
        self.assertEqual(result["items"][0]["title"], "example")
        self.assertIn("12 input tokens", result["items"][0]["detail"])
        self.assertIn("0.005000 estimated", result["items"][0]["detail"])
        self.assertEqual(len(result["events"]), 2)


    @unittest.skipUnless(os.getenv("SKILLSTORE_BIN"), "set SKILLSTORE_BIN")
    def test_skillstore(self):
        binary = os.environ["SKILLSTORE_BIN"]
        self.run_cli(binary, "init", "registry", "--reviewer", "reviewer")
        command = [binary, "--store", "registry"]
        (self.root / "demo").mkdir()
        self.file("demo/SKILL.md", "---\nname: demo\ndescription: Example skill\n---\n# Demo\n")
        self.run_cli(*command, "--actor", "author", "submit", "demo", "1.0.0",
                     "--source", "https://example.invalid/demo", "--revision", "fixture")
        self.run_cli(*command, "--actor", "reviewer", "review", "demo", "1.0.0",
                     "approve", "--note", "Test review")
        self.run_cli(*command, "--kind", "agent", "token", "fixture", "--token-file", "test.token")
        self.key = (self.root / "test.token").read_text().strip()
        addr = address()
        with self.service(addr, *command, "serve", "--host", "127.0.0.1",
                          "--port", addr.split(":")[1], "--private-read"):
            result = self.source("skillstore", addr, installed={"demo": "0.9.0"})()
            self.assertEqual(result["items"][0]["state"], "1.0.0")
            self.assertIn("Installed 0.9.0", result["items"][0]["detail"])

    @unittest.skipUnless(os.getenv("COMPUTER_BIN") and os.getenv("COMPUTER_FIXTURE"),
                         "set COMPUTER_BIN and COMPUTER_FIXTURE")
    def test_computer(self):
        # Use the real MCP and HTTP viewer with Computer's own synthetic browser.
        # No host container engine, desktop or personal browser is involved.
        shim = self.file("podman", """#!/bin/sh
[ "$1" = --remote=false ] || exit 2
shift
case "$*" in
  "info --format {{.Host.Security.Rootless}}") echo true;;
  "info --format {{.Host.CgroupsVersion}}") echo v2;;
  "container inspect --format {{.State.Running}} soulsteads-ac-example") echo true;;
  *"index .Config.Labels "*"soulsteads-ac-example"|*"index .Labels "*"soulsteads-ac-example-data") echo example;;
  "exec -i "*) shift 2; exec python3 "$COMPUTER_FIXTURE" "$@";;
  *) exit 3;;
esac
""")
        shim.chmod(0o700)
        env = self.env | {"PATH": str(self.root) + os.pathsep + self.env["PATH"],
                          "COMPUTER_FIXTURE": os.environ["COMPUTER_FIXTURE"]}
        viewer = self.root / "viewer.key"
        with subprocess.Popen([os.environ["COMPUTER_BIN"], "--runtime", "podman", "mcp",
                               "example", "--allow-browser", "--browser-web", viewer],
                              cwd=self.root, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                              stderr=subprocess.PIPE, text=True) as child:
            try:
                url = child.stderr.readline().split()[3]
                self.assertTrue(url.startswith("http://127.0.0.1:"))
                self.key = viewer.read_text().strip()
                query = self.source("computer", url.removeprefix("http://").rstrip("/"))
                self.assertTrue(query("frame")["idle"])
                for number, (method, params) in enumerate([
                    ("initialize", {"protocolVersion": "2025-11-25", "capabilities": {},
                                    "clientInfo": {"name": "test", "version": "1"}}),
                    ("notifications/initialized", {}),
                    ("tools/call", {"name": "browser_open", "arguments": {"profile": "test", "file": "report.html"}})
                ], 1):
                    msg = {"jsonrpc": "2.0", "method": method, "params": params}
                    if number != 2:
                        msg["id"] = number
                    child.stdin.write(json.dumps(msg) + "\n")
                    child.stdin.flush()
                    if number != 2:
                        reply = json.loads(child.stdout.readline())
                        self.assertFalse(reply["result"].get("isError"))
                frame = query("frame")
                self.assertTrue(frame["png"].startswith("iVBOR"))
                self.assertFalse(frame["manual"])
                self.assertEqual(frame["tab"], "1")
                if os.getenv("CHROMIUM"):
                    runner = Path(__file__).resolve().with_name("computer_handoff.cjs")
                    subprocess.run(["node", runner, url, viewer], check=True, timeout=45, cwd=self.root,
                                   env=self.env | {"CHROMIUM": os.environ["CHROMIUM"],
                                                   "NODE_PATH": os.getenv("NODE_PATH", "")})
                    self.assertFalse(query("frame")["manual"])
            finally:
                child.terminate()

    @contextmanager
    def postgres(self):
        # Only a fresh cluster in this disposable home is eligible.
        pg = Path(os.environ["PG_BIN"])
        database = self.root / "postgres"
        password = secrets.token_hex(32)
        self.run_cli(pg / "initdb", "-D", database, "--auth=scram-sha-256", "--username=fixture",
                     "--pwfile", self.file("pw", password), "--no-locale", "--encoding=UTF8")
        db_addr = address()
        with self.service(db_addr, pg / "postgres", "-D", database, "-h", "127.0.0.1",
                          "-k", self.root, "-p", db_addr.split(":")[1]):
            yield f"postgresql://fixture:{password}@{db_addr}/postgres"

    @unittest.skipUnless(os.getenv("HINDSIGHT_BIN") and os.getenv("PG_BIN"),
                         "set HINDSIGHT_BIN and PG_BIN")
    def test_hindsight(self):
        tei = ThreadingHTTPServer(("127.0.0.1", 0), Model)
        threading.Thread(target=tei.serve_forever, daemon=True).start()
        self.addCleanup(tei.server_close)
        self.addCleanup(tei.shutdown)
        addr = address()
        with self.postgres() as url, self.service(
                addr, os.environ["HINDSIGHT_BIN"], "--host", "127.0.0.1", "--port", addr.split(":")[1],
                HINDSIGHT_API_DATABASE_URL=url, HINDSIGHT_API_TENANT_API_KEY=self.key,
                HINDSIGHT_API_TENANT_EXTENSION="hindsight_api.extensions.builtin.tenant:ApiKeyTenantExtension",
                HINDSIGHT_API_LLM_PROVIDER="none", HINDSIGHT_API_EMBEDDINGS_PROVIDER="tei",
                HINDSIGHT_API_EMBEDDINGS_TEI_URL=f"http://127.0.0.1:{tei.server_port}",
                HINDSIGHT_API_RERANKER_PROVIDER="rrf", HINDSIGHT_API_KB_EMBEDDINGS_PROVIDER="text",
                HINDSIGHT_API_MCP_ENABLED="false", LITELLM_LOCAL_MODEL_COST_MAP="True",
                PYTHON_DOTENV_DISABLED="1"):
            for bank in ["team", "other"]:
                call(addr, f"/v1/default/banks/{bank}/memories", self.key,
                     {"items": [{"content": "Example memory for " + bank, "document_id": "notes"}]})
            query = self.source("hindsight", addr, bank="team", browse=True)
            recent = query("recent")
            self.assertEqual(recent["metrics"]["total_documents"], 1)
            for result in (recent, query("search", text="Example")):
                self.assertIn("Example memory for team", json.dumps(result))
                self.assertNotIn("Example memory for other", json.dumps(result))

    @unittest.skipUnless(os.getenv("FORGE_BIN") and os.getenv("PG_BIN"),
                         "set FORGE_BIN and PG_BIN")
    def test_forge(self):
        server = os.environ["FORGE_BIN"]
        addr = address()
        with self.postgres() as url:
            env = {"FORGE_DATABASE_URL": url, "FORGE_HOME": str(self.root / "forge")}
            self.run_cli(server, "init", **env)
            self.key = json.loads((self.root / "forge/config.json").read_text())["actors"]["operator"]["token"]
            with self.service(addr, server, "serve", "--host", "127.0.0.1", "--port", addr.split(":")[1], **env):
                cli = [server, "--url", "http://" + addr]
                env["FORGE_TOKEN"] = self.key
                definition = {"format": "forge-definitions/v1", "work": [{"id": "example", "enabled": True,
                    "definition": {"type": "workflow", "input": {"steps": [
                        {"id": "first", "action": {"type": "echo", "input": {"text": "private"}}}
                    ]}}}]}
                definition["work"][0]["definition"]["input"]["output"] = {"artifacts": [
                    {"path": "private/result.txt", "bytes": 7, "text": "private"}]}
                definition["work"].append({"id": "broken", "enabled": True,
                    "definition": {"type": "workflow", "input": {"steps": [
                        {"id": "stop", "action": {"type": "fail", "input": {}}},
                        {"id": "later", "action": {"type": "echo", "input": {"text": "private"}}}
                    ]}}})
                definition["work"].append({"id": "gated", "enabled": True,
                    "definition": {"type": "workflow", "input": {"steps": [
                        {"id": "gate", "action": {"type": "approval", "input": {
                            "title": "Check deployment", "description": "private", "timeout_seconds": 90}}}
                    ]}}})
                self.run_cli(*cli, "definitions", "import", self.file("sample.json", definition), **env)
                self.run_cli(*cli, "workflows", "run", "example", "--key", "example-one",
                             "--wait", "--timeout", "30", "--json", **env)
                query = self.source("forge", addr, work_id="example")
                row = query()["items"][0]
                self.assertEqual(row["state"], "SUCCESS")
                details = query("inspect", run=row["run"])
                self.assertEqual([(r["title"], r["state"]) for r in details["items"]],
                                 [("first", "Completed"), ("result.txt", "Artifact")])
                self.assertNotIn("private", json.dumps(details))
                self.assertEqual(len([item for item in query()["items"] if "run" in item]), 1)

                self.run_cli(*cli, "workflows", "run", "broken", "--key", "fail-one", "--json", **env)
                broken = self.source("forge", addr, work_id="broken")
                for _ in range(100):
                    row = broken()["items"][0]
                    if row["state"] == "ERROR":
                        break
                    time.sleep(.1)
                self.assertEqual(row["state"], "ERROR")
                failed = broken("inspect", run=row["run"])
                self.assertEqual([(r["title"], r["state"]) for r in failed["items"]],
                                 [("stop", "Failed"), ("later", "Not reached")])
                self.assertNotIn("private", json.dumps(failed))
                self.assertEqual([r["run"] for r in broken()["items"] if "run" in r], [row["run"]])

                self.run_cli(*cli, "workflows", "run", "gated", "--key", "hold-one", "--json", **env)
                gate = self.source("forge", addr, work_id="gated")
                for _ in range(60):
                    pending = gate()
                    if pending.get("reviews"):
                        break
                    time.sleep(.1)
                self.assertEqual(pending["reviews"][0]["title"], "Check deployment")
                self.assertNotIn("private", json.dumps(pending))
                self.assertFalse(query().get("reviews"))
                run = pending["items"][0]["run"]
                self.run_cli(*cli, "runs", "cancel", run, **env)
                for _ in range(60):
                    stopped = gate()
                    if stopped["items"][0]["state"] == "CANCELLED":
                        break
                    time.sleep(.1)
                self.assertEqual(stopped["items"][0]["state"], "CANCELLED")
                self.assertFalse(stopped.get("reviews"))
                gate("inspect", run=run)
                self.assertEqual([r["run"] for r in gate()["items"] if "run" in r], [run])


if __name__ == "__main__":
    unittest.main()
