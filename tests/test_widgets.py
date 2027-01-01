"""Offline checks for the optional Unix widget adapter."""
import hashlib
import json
from pathlib import Path
import sys
import tempfile
import time
import unittest
from unittest.mock import Mock, patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts/widgets"))
from serve import Denied, Registry, private
from report_file import publish
import resource_report
import billing_report as billing

BASE = dict(id="source", agent="atlas", resource="work", node="east",
            origin="https://private.example", credential_env="PRIVATE_TOKEN")


def registry(kind, **cfg):
    return Registry({"version": 1, "sources": [{**BASE, "kind": kind, **cfg}]})


def fixture(kind, **cfg):
    return registry(kind, **cfg).sources["source"][1]


class BillingTest(unittest.TestCase):
    since = billing.timestamp("2025-01-01T00:00:00Z")
    until = billing.timestamp("2025-01-02T00:00:00Z")
    event = dict(timestamp=since.isoformat(), spans=[dict(request_id="a"*32, endpoint="chat")],
                 fields={"message": "request body completed", "class": "batch", "total_tokens": 11})
    receipt = dict(agent="atlas", request_id="a"*32, cost_microusd=0)

    def metrics(self, events, receipts):
        report = billing.reconcile("atlas", events, receipts, self.since, self.until, "batch")
        self.assertNotIn("a"*32, json.dumps(report))
        return report["metrics"]

    def test_unique_final_events_in_period_and_class(self):
        other = dict(self.event, span=dict(request_id="b"*32))
        events = [self.event, self.event, dict(other, timestamp=self.until.isoformat()),
                  dict(other, span=dict(request_id="c"*32), fields={**other["fields"], "class": "other"}),
                  dict(self.event, fields=dict(message="attempt completed"))]
        data = self.metrics(events, [self.receipt, self.receipt])
        self.assertEqual(data["Reconciled spend (USD)"], "$0.000000")
        self.assertEqual(data["Reported tokens"], 11)
        self.assertEqual(data["Receipts / final requests"], "1 / 1")
        self.assertEqual(self.metrics([], [])["Reconciled spend (USD)"], "Unknown")

    def test_partial_coverage_never_implies_a_total(self):
        failed = dict(self.event, span=dict(request_id="b"*32),
                      fields={"message": "request stream failed", "class": "batch"})
        data = self.metrics([self.event, failed], [dict(self.receipt, cost_microusd=1234567),
                                                  dict(self.receipt, request_id="c"*32)])
        self.assertEqual(data["Reconciled spend (USD)"], "Unknown")
        self.assertEqual(data["Matched charges (USD)"], "$1.234567")
        self.assertEqual(data["Requests missing receipts"], 1)
        self.assertEqual(data["Unmatched receipts"], 1)
        self.assertEqual(data["Token samples"], 1)

    def test_require_complete_interval_and_explicit_class(self):
        with self.assertRaises(ValueError):
            billing.reconcile("atlas", [], [], self.until, self.since)
        with self.assertRaises(ValueError):
            billing.timestamp("2025-01-01T00:00:00")
        with self.assertRaises(ValueError):
            self.metrics([dict(self.event, fields={"message": "request body completed"})], [])

    def test_malformed_or_conflicting_inputs(self):
        for change in [dict(cost_microusd=v) for v in (-1, True, 1.2, 10**13, 1)] + [
                dict(agent="other"), dict(request_id="unknown"), dict(prompt="private")]:
            with self.assertRaises(ValueError):
                self.metrics([self.event], [self.receipt, {**self.receipt, **change}])
        with self.assertRaises(ValueError):
            self.metrics([self.event, dict(self.event, timestamp=self.until.isoformat())], [])
        with tempfile.TemporaryDirectory() as root:
            path = Path(root) / "charges.jsonl"
            for raw in ['{"agent":"one","agent":"two"}', " " * (billing.MAX_LINE + 1), "[]",
                        '{"amount":NaN}']:
                path.write_text(raw)
                with self.assertRaises(ValueError):
                    list(billing.records([path]))


class WidgetTest(unittest.TestCase):
    def test_client_identity_is_private_and_only_for_https_reports(self):
        with tempfile.TemporaryDirectory() as tmp:
            pem = Path(tmp) / "client.pem"
            pem.touch(mode=0o600)
            cfg = dict(BASE, kind="report", view="billing", client_identity=str(pem))
            del cfg["credential_env"]
            def create(**changes):
                return Registry(dict(version=1, sources=[{**cfg, **changes}]))
            r = create()
            self.assertNotIn(tmp, json.dumps(r.handle({"op": "manifest"})))
            for changes in [dict(kind="router"), dict(origin="http://localhost"), dict(path="/local"),
                            dict(credential_env="KEY"), dict(client_identity="client.pem")]:
                with self.assertRaises(Denied):
                    create(**changes)
            pem.chmod(0o644)
            with self.assertRaises(ValueError):
                create()
            with self.assertRaises(ValueError):
                r.sources["source"][1].report()


    @patch("providers.subprocess.run")
    def test_harness_approval_coverage_and_older_reports(self, run):
        p = fixture("harness", binary="/bin/harness", config="/test", home="/home")
        stats = dict(tool_counts=dict(attempts=4, ok=3), runs_started=2, usage={}, coverage=dict(skipped_live=1))
        def read():
            run.side_effect = [Mock(stdout=json.dumps(data)) for data in
                               [{"work": []}, {"agent_id": "atlas", "sessions": []}, stats]]
            return p.sessions()["metrics"]
        self.assertNotIn("Longest wait (ms)", read())
        stats["approval_waits"] = dict(requests=2, measured=0, total_ms=None, longest_ms=None)
        self.assertEqual(read()["Measured approval wait (ms)"], "Unknown")
        stats["approval_waits"].update(measured=1, total_ms=0, longest_ms=0)
        data = read()
        self.assertEqual(data["Longest wait (ms)"], 0)
        self.assertEqual(data["Measured waits / recorded"], "1 / 2")
        self.assertEqual(data["Tools OK / attempts"], "75.0%")

    def test_delivery_reads_only_the_selected_agent_summary(self):
        with self.assertRaises(ValueError):
            registry("messaging", target="build", view="delivery", send=True)
        with self.assertRaises(ValueError):
            registry("messaging", target="build", view="unknown")
        p = fixture("messaging", target="build", view="delivery")
        p.cookie = "session"
        response = dict(version=1, agent="build", since="start",
                        workspace=dict(completed=1, running=0, other=2, more=True),
                        channels=[dict(id="matrix", state="connected", accepted=0, errors=None)],
                        acp={"load": True, "resume": False, "_meta": "private"},
                        turns=[{"text": "private"}])
        p.http = Mock(return_value=response)
        data = p.request("read", {})
        p.http.assert_called_once_with("/api/agents/build/delivery")
        self.assertNotIn("private", str(data))
        self.assertIn("0 accepted · Unknown send errors", str(data))
        self.assertEqual(data["items"][1]["detail"], "Load session")
        response["agent"] = "other"
        with self.assertRaises(Denied):
            p.request("read", {})
        with self.assertRaises(Denied):
            p.request("send", {})

    def test_restrict_endpoints_and_files(self):
        for origin in ("http://remote.example", "https://user@example", "https://example/#key",
                       "https://example/path", "file:///etc", "https://example/?token=test"):
            with self.assertRaises(Denied):
                registry("gateway", origin=origin)
        with self.assertRaises(ValueError):
            registry("computer", send=True)
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "config"
            path.touch(mode=0o600)
            private(path)
            link = Path(tmp) / "link"
            link.symlink_to(path)
            with self.assertRaises(ValueError):
                private(link)
            path.chmod(0o644)
            with self.assertRaises(ValueError):
                private(path)

    def test_manifest_excludes_credentials_and_denies_old_or_missing_grants(self):
        before = registry("messaging", target="builder")
        manifest = before.handle({"op": "manifest"})
        self.assertNotIn("PRIVATE_TOKEN", json.dumps(manifest))
        self.assertNotIn(BASE["origin"], json.dumps(manifest))
        source = manifest["sources"][0]
        self.assertEqual(source["operations"], ["read"])
        query = dict(op="send", source="source", binding=source["binding"])
        with self.assertRaises(Denied):
            before.handle(query)
        with self.assertRaises(Denied):
            registry("messaging", target="other", send=True).handle(query)
        with self.assertRaises(Denied):
            registry("computer").handle({**query, "op": "control"})

    def test_send_conflict_and_ambiguous_write_never_replay(self):
        p = fixture("messaging", target="builder", send=True)
        p.cookie = "fixture"
        state = {"agent": "builder", "revision": 2, "id": "first"}
        p.http = Mock(return_value=state)
        req = {"text": "hello", "revision": 2, "conversation": "other"}
        with self.assertRaises(ValueError):
            p.request("send", req)
        p.http.assert_called_once_with("/api/agents/builder/chat")
        p.http = Mock(side_effect=[state, TimeoutError()])
        with self.assertRaises(TimeoutError):
            p.request("send", {**req, "conversation": "first"})
        self.assertEqual(p.http.call_count, 2)
        self.assertEqual(p.http.call_args.args[0], "/api/agents/builder/chat/turns")

    def test_fresh_bound_report_without_private_fields(self):
        p = fixture("report", view="sessions")
        data = dict(version=1, observed=time.time()*1000, agent="atlas",
                    items=[{"title": "Session", "arguments": "private"}])
        p.http = Mock(return_value=data)
        self.assertNotIn("private", json.dumps(p.report()))
        for update in (dict(agent="other"), dict(version=2), dict(observed=0)):
            p.http.return_value = {**data, **update}
            with self.assertRaises(Denied):
                p.report()

    def test_workboard_scope_blockers_and_deadlines(self):
        p = fixture("workboard", project="AG")
        issue = dict(key="AG-1", project="AG", title="Ship", state="ready", assignee="atlas",
                     metadata={"due_at": "2027-01-01"})
        p.http = Mock(return_value={"issues": [issue, dict(issue, assignee="other"), dict(issue, project="BG")],
                                    "blocked_issues": ["AG-1"], "activity": {"items": []}})
        result = p.tasks()
        self.assertEqual(result["metrics"], {"Assigned": 1, "Blocked": 1, "Done": 0})
        self.assertIn("2027-01-01", result["items"][0]["detail"])

    def test_reviews_exclude_replaced_expired_and_approved_requests(self):
        p = fixture("gateway")
        row = dict(id="test", agent="atlas", route="deploy", approved=False, stale_policy=False,
                   expires_in_seconds=30)
        p.http = Mock(return_value={"approvals": [row, dict(row, stale_policy=True),
                         dict(row, approved=True), dict(row, expires_in_seconds=0), dict(row, agent="other")]})
        self.assertEqual(len(p.reviews()["reviews"]), 1)
        p.http.return_value = {"approvals": []}
        self.assertEqual(p.reviews()["reviews"], [])

    def test_router_audit_separates_attempts_and_missing_token_samples(self):
        p = fixture("router", audit=True)
        def group(route, count, duration, samples, total):
            fields = {"duration_milliseconds_count": count, "duration_milliseconds_sum": duration,
                      "usage_total_tokens_samples_total": samples, "usage_total_tokens_total": total,
                      "attempt_milliseconds_count": 99}
            return "".join(f'soulsteads_router_audit_{k}{{route="{route}",class="local",endpoint="chat"}} {v}\n'
                           for k, v in fields.items())
        header = "soulsteads_router_audit_observations_dropped_total 2\n"
        first = group("fast", 1, 50, 0, 0)
        self.assertEqual(p.audit_totals(header + first)["Reported tokens"], "Unknown")
        totals = p.audit_totals(header + first + group("slow", 3, 550, 2, 0))
        self.assertEqual(totals["Reported tokens"], 0)
        self.assertEqual(totals["Token samples / final requests"], "2 / 4")
        self.assertEqual(totals["Mean request time (ms)"], 150)
        with self.assertRaises(Denied):
            p.audit_totals(header + first + first)
        p.http = Mock(side_effect=[{"routes": {}, "requests_total": 10}, Denied()])
        self.assertEqual(p.metrics()["metrics"]["Request audit"], "Unavailable")

    def test_routing_receipts_are_counted_once_and_no_unknown_zero(self):
        p = fixture("router")
        route = dict(state="ok", recent_request={"request_id": "r", "usage": {"input_tokens": 21}},
                     server_metrics={"requests_waiting": 0})
        p.http = Mock(return_value={"requests_total": 7, "routes": {"a": route, "b": route}})
        data = p.metrics()
        self.assertEqual(data["metrics"]["requests_total"], 7)
        self.assertEqual(str(data).count("input_tokens 21"), 1)
        self.assertIn("queued 0", str(data))
        self.assertIn("tokens/s unknown", str(data))

    def test_forge_reviews_match_only_current_authorized_runs(self):
        p = fixture("forge", work_id="build")
        row = dict(title="Confirm release", state="pending", actionable=True, run_id="r",
                   description="sensitive", note="sensitive", expires_ms=None)
        p.http = Mock(return_value={"result": {"approvals": [
            row, dict(row, run_id="other"), dict(row, actionable=False),
            dict(row, state="approved"), dict(row, expires_ms=1)]}})
        reviews = p.forge_reviews({"r": "build"})
        self.assertEqual(len(reviews), 1)
        self.assertNotIn("sensitive", str(reviews))
        self.assertEqual(reviews[0]["title"], "Confirm release")

    def test_inspection_rechecks_scope_and_projects_metadata(self):
        p = fixture("forge", work_id="build")
        p.http = Mock(side_effect=[
            {"result": {"runs": [{"work_id": "build", "run_id": "r", "status": "INTERRUPTED"}]}},
            {"result": []},
            {"result": {"run_id": "r", "work_id": "build", "steps": [
                {"function_name": "compile", "error": "sensitive", "output": "sensitive"}]}},
        ])
        p.workflows()
        with self.assertRaises(Denied):
            p.inspect("other")
        result = p.inspect("r")
        self.assertNotIn("sensitive", str(result))
        self.assertEqual(result["items"][0]["state"], "Failed")
        self.assertEqual([c.args[1]["method"] for c in p.http.call_args_list], ["runs", "schedules", "inspect"])

    def test_resource_totals_cover_disjoint_groups_and_distinguish_unknown(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "cgroup.controllers").touch()
            for name in ("runner", "chat"):
                path = root / name
                path.mkdir()
                (path / "memory.current").write_text("1048576")
                (path / "cpu.stat").write_text("usage_usec 1000")
                (path / "pids.current").write_text("0")
            specs = [f"service={root}/runner", f"workspace={root}/chat"]
            for extra in (f"also={root}/chat", f"child={root}/runner/child",
                          f"parent={root}", f"service={root}/new", "bad=/tmp"):
                with self.assertRaises(ValueError):
                    resource_report.groups([*specs, extra], root)
            paths = resource_report.groups(specs, root)
            before = (1, resource_report.sample(paths)[1])
            (root / "runner/cpu.stat").write_text("usage_usec 1001000")
            def result():
                return resource_report.project("atlas", paths, before, (3, resource_report.sample(paths)[1]))
            report = result()
            self.assertNotIn(tmp, json.dumps(report))
            self.assertEqual(report["metrics"], {"Average CPU cores": "0.500",
                             "Current memory (MiB)": "2.0", "Current tasks": 0})
            (root / "chat/cpu.stat").write_text("usage_usec 0")
            self.assertEqual(result()["metrics"]["Average CPU cores"], "Unknown")
            (root / "chat").rename(root / "old")
            self.assertEqual(result()["items"][1]["state"], "Unavailable")
            self.assertEqual(result()["metrics"]["Current tasks"], "Unknown")
            (root / "chat").mkdir()
            (root / "chat/cpu.stat").write_text("usage_usec 50000000")
            self.assertEqual(result()["metrics"]["Average CPU cores"], "Unknown")

    def test_hermes_publication_is_private_and_cannot_replace_unrelated_files(self):
        with tempfile.TemporaryDirectory() as tmp:
            output = Path(tmp) / "session.json"
            data = {"publisher": "hermes", "agent": "atlas"}
            publish(output, data)
            publish(output, dict(data, observed=123))
            with self.assertRaises(ValueError):
                publish(output, dict(data, publisher="cgroup-v2"))
            self.assertEqual(json.loads(output.read_text())["observed"], 123)
            with self.assertRaises(ValueError):
                publish(output, dict(data, agent="another-profile"))
            output.write_text('{"ordinary":true}')
            with self.assertRaises(ValueError):
                publish(output, data)
            self.assertEqual(output.read_text(), '{"ordinary":true}')

    def test_memory_browsing_needs_its_own_grant(self):
        query = registry("hindsight", bank="team")
        source = query.handle({"op": "manifest"})["sources"][0]
        self.assertEqual(source["operations"], ["search"])
        with self.assertRaises(Denied):
            query.handle({"op": "recent", "source": source["id"], "binding": source["binding"]})
        with self.assertRaises(ValueError):
            registry("memory", browse=True)
        p = fixture("hindsight", bank="team", browse=True)
        p.http = Mock(side_effect=[{"items": [{"text": "archived", "state": "invalidated"},
                                             {"text": "ok", "document_id": "doc"}]},
                                    {"bank_id": "team", "total_documents": 1, "pending_operations": 0}])
        result = p.request("recent", {})
        self.assertEqual(result["metrics"]["pending_operations"], 0)
        self.assertNotIn("archived", str(result))
        self.assertIn("doc", str(result))

    def test_local_catalog_separates_pins_receipts_and_bundle_health(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            path = root / "channels.json"
            path.write_text(json.dumps({"channels": {"gateway": {"repo": "soulsteads-agent-gateway"}},
                                         "releases": [{"selector": "gateway", "tag": "v0.3.1"}]}))
            directory = root / "soulsteads-agent-gateway-v0.2.0"
            directory.mkdir()
            receipt = directory / "install-receipt.json"
            receipt.write_text(json.dumps(dict(release="v0.2.0", install_directory=str(directory),
                                               archive_verified=True, installed=True)))
            platform = root / "vendor/soulsteads-platform"
            platform.mkdir(parents=True)
            component = platform / "check.py"
            component.write_bytes(b"abc")
            manifest = dict(schema_version=1, source_commit="a"*40,
                            repository="https://github.com/soulsteads/soulsteads-platform",
                            components={"check": dict(file="check.py", bytes=3,
                                                      sha256=hashlib.sha256(b"abc").hexdigest())})
            (platform / "components.json").write_text(json.dumps(manifest))
            config = dict(id="suite", node="node", resource="manager", kind="manager",
                          path=str(path), receipts={"gateway": str(receipt)}, checkouts={"gateway": tmp})
            p = Registry({"version": 1, "sources": [config]}).sources["suite"][1]
            first = p.catalog()["items"][0]
            self.assertEqual(first["state"], "Different pin")
            self.assertIn("files match", first["detail"])
            component.write_bytes(b"def")
            self.assertIn("files differ", p.catalog()["items"][0]["detail"])
            receipt.write_text("{}")
            self.assertEqual(p.catalog()["items"][0]["state"], "Receipt unavailable")
            with self.assertRaises(ValueError):
                Registry({"version": 1, "sources": [dict(config, agent="other")]})

    def test_home_scope_and_skill_inventory(self):
        with tempfile.TemporaryDirectory() as tmp:
            manifest = Path(tmp) / "soulsteads.json"
            manifest.write_text(json.dumps(dict(name="atlas", runtime="hermes", private="secret")))
            p = fixture("home", path=tmp)
            self.assertNotIn("secret", str(p.home()))
            self.assertEqual(p.home()["metrics"]["runtime"], "hermes")
            with self.assertRaises(Denied):
                fixture("home", path=tmp, target="other").home()
        skills = fixture("skillstore", installed={"notes": "1"})
        skills.http = Mock(return_value={"result": [{"name": "notes", "latest_reviewed": "2"}]})
        self.assertIn("Installed 1", str(skills.skills()))


if __name__ == "__main__":
    unittest.main()
