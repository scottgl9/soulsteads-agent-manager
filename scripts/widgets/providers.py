"""Read fixed product operations. Only an explicitly enabled chat may write."""
import base64
import hashlib
import http.client
import http.cookies
import json
import os
from pathlib import Path
import re
import ssl
import stat
import subprocess
import time
from urllib.parse import urlencode, urlsplit

LIMIT = 4 * 1024 * 1024


class Denied(Exception):
    pass


def require(ok):
    if not ok:
        raise Denied()


def clean(value, limit=160):
    if isinstance(value, (str, int, float)):
        return str(value)[:limit]
    return ""


def item(title, state="", detail="", **fields):
    return dict(title=clean(title), state=clean(state), detail=clean(detail, 512), **fields)


def select(row, *keys):
    return {key: row[key] for key in keys if isinstance(row.get(key), (str, int, float))}


def fields(row, *keys):
    return " · ".join(clean(row.get(key)) for key in keys if clean(row.get(key)))


def read_json(path):
    with open(path, "rb") as f:
        raw = f.read(LIMIT + 1)
    require(len(raw) <= LIMIT)
    return json.loads(raw)


def private(path, directory=False):
    info = path.lstat()
    check = stat.S_ISDIR if directory else stat.S_ISREG
    if not check(info.st_mode) or info.st_uid != os.getuid() or info.st_mode & 0o077:
        raise ValueError("Use an owned private directory (0700) and configuration (0600)")


class Provider:
    def __init__(self, cfg):
        self.cfg = cfg
        self.cookie = None
        self.runs = {}
        self.kind = cfg["kind"]
        self.target = cfg.get("target", cfg.get("agent"))
        self.identity = None
        if "client_identity" in cfg:
            require(self.kind == "report" and "path" not in cfg and "credential_env" not in cfg)
            self.identity = Path(cfg["client_identity"])
            require(self.identity.is_absolute())
            private(self.identity)
        if self.kind == "harness":
            require(all(Path(cfg[k]).is_absolute() for k in ("binary", "config", "home")))
        elif self.kind == "manager":
            require(Path(cfg["path"]).is_absolute())
            for key in ("checkouts", "receipts"):
                locations = cfg.get(key, {})
                require(isinstance(locations, dict) and len(locations) <= 32)
                require(all(Path(location).is_absolute() for location in locations.values()))
        elif self.kind == "home" or (self.kind == "report" and "path" in cfg):
            require(Path(cfg["path"]).is_absolute())
        else:
            self.url = u = urlsplit(cfg["origin"])
            require(u.hostname and "@" not in u.netloc and not (u.query or u.fragment))
            require(u.port != 0 and not any(c.isspace() for c in cfg["origin"]))
            require(u.path in ("", "/") and (u.scheme == "https" or
                    u.scheme == "http" and u.hostname in ("localhost", "127.0.0.1", "::1")))
            if self.identity:
                require(u.scheme == "https")
            elif self.kind not in ("report", "skillstore") or u.scheme == "https":
                require(cfg.get("credential_env"))
        if self.kind == "messaging":
            require(re.fullmatch("[a-z0-9][a-z0-9-]{0,63}", cfg["target"]))
        if self.kind == "router":
            require(type(cfg.get("audit", False)) is bool)
        if self.kind == "workboard":
            require(cfg.get("project"))
        if self.kind == "hindsight":
            require(re.fullmatch("[A-Za-z0-9_-]+", cfg["bank"]))

    def http(self, path, data=None, login=False):
        u = self.url
        if u.scheme == "https":
            context = ssl.create_default_context(cafile=self.cfg.get("ca_file"))
            if self.identity:
                private(self.identity)
                context.load_cert_chain(self.identity, password=b"")
            conn = http.client.HTTPSConnection(u.hostname, u.port, context=context, timeout=4)
        else:
            conn = http.client.HTTPConnection(u.hostname, u.port, timeout=4)
        audit = self.kind == "router" and path == "/metrics"
        headers = {"Accept": "text/plain" if audit else "application/json"}
        key = os.environ[self.cfg["credential_env"]] if self.cfg.get("credential_env") else None
        if "credential_env" in self.cfg:
            require(key and key.strip())
        body = None
        if login:
            require(key and self.kind == "messaging")
            body = urlencode({"access_key": key})
            headers["Content-Type"] = "application/x-www-form-urlencoded"
        elif data is not None:
            body = json.dumps(data).encode()
            headers["Content-Type"] = "application/json"
        if body is not None:
            headers["Origin"] = u.scheme + "://" + u.netloc
        if self.kind == "messaging":
            if not login:
                require(self.cookie)
                headers["Cookie"] = self.cookie
        elif key:
            headers["Authorization"] = "Bearer " + key
        try:
            conn.request("POST" if body is not None else "GET", path, body, headers)
            response = conn.getresponse()
            if response.status in (401, 403):
                self.cookie = None
                raise Denied()
            if login:
                # Issue our own integration session through Workspace's key login.
                # No browser session, redirect or credential crosses the socket.
                require(response.status == 303)
                cookies = http.cookies.SimpleCookie(response.getheader("Set-Cookie", ""))
                self.cookie = cookies["__Host-messaging-workspace"].OutputString(attrs=[])
                return
            if not 200 <= response.status < 300:
                raise ValueError("Provider rejected request")
            raw = response.read(LIMIT + 1)
            require(len(raw) <= LIMIT)
            return raw.decode() if audit else json.loads(raw)
        finally:
            conn.close()

    def request(self, op, req):
        if self.kind == "messaging":
            if self.cfg.get("view") == "delivery":
                require(op == "read")
                return self.delivery()
            return self.chat(op, req)
        if self.kind == "forge" and op == "inspect":
            return self.inspect(req["run"])
        if self.kind == "computer":
            require(op == "frame")
            frame = self.http("/api", {"op": "frame"})
            png = frame["png"]
            if png is None:
                return {"idle": True}
            require(png and len(png) < 2900000 and base64.b64decode(png, validate=True).startswith(b"\x89PNG\r\n\x1a\n"))
            return {"png": png, "tab": clean(frame.get("tab")), "manual": bool(frame.get("manual"))}
        if self.kind == "hindsight" and op == "recent":
            require(self.cfg.get("browse") is True)
            bank = self.cfg["bank"]
            base = "/v1/default/banks/" + bank
            data = self.http(base + "/memories/list?limit=10&state=valid")
            items = [item(row["text"], row.get("fact_type"), fields(row, "document_id", "mentioned_at"))
                     for row in data["items"][:10] if row.get("state", "valid") == "valid"]
            try:
                stats = self.http(base + "/stats")
                require(stats["bank_id"] == bank)
                metrics = select(stats, "total_documents", "pending_operations", "failed_operations",
                                 "pending_consolidation", "failed_consolidation", "last_consolidated_at")
            except (KeyError, OSError, ValueError, http.client.HTTPException):
                metrics = {"Bank status": "Unavailable"}
            return {"items": items, "metrics": metrics}
        if self.kind in ("memory", "hindsight"):
            require(op == "search" and 0 < len(req["text"].strip()) <= 500)
            if self.kind == "memory":
                data = self.http("/v1/widgets/" + self.cfg["id"] + "/search", {"query": req["text"]})
                require(data["version"] == 1 and data["agent"] == self.target)
                return {"items": [item(row["title"], row.get("source"), row.get("detail"))
                                  for row in data["items"][:20]],
                        "index": clean(data.get("index"))}
            data = self.http("/v1/default/banks/" + self.cfg["bank"] + "/memories/recall",
                             {"query": req["text"], "max_tokens": 1024})
            return {"items": [item(row.get("text"), row.get("type"), row.get("document_id"))
                              for row in data["results"][:20]]}
        require(op == "read")
        return {"report": self.report, "workboard": self.tasks, "harness": self.sessions,
                "gateway": self.reviews, "router": self.metrics, "forge": self.workflows,
                "home": self.home, "manager": self.catalog, "skillstore": self.skills}[self.kind]()

    def delivery(self):
        if not self.cookie:
            self.http("/login", login=True)
        data = self.http("/api/agents/" + self.target + "/delivery")
        require(data["version"] == 1 and data["agent"] == self.target)
        recent = data["workspace"]
        require(all(type(recent[k]) is int and recent[k] >= 0 for k in ("completed", "running", "other")))
        detail = f"{recent['completed']} completed · {recent['running']} running · {recent['other']} stopped, cancelled or interrupted"
        items = [item("Workspace turns", "Latest page" if recent["more"] else "Current chat", detail)]
        if "acp" in data:
            caps = data["acp"]
            labels = {"load": "Load session", "resume": "Resume", "list": "List sessions",
                      "images": "Images", "audio": "Audio"}
            advertised = [label for key, label in labels.items() if caps.get(key) is True]
            items.append(item("ACP capabilities", "Advertised", " · ".join(advertised) or "No listed features"))

        def count(value):
            return str(value) if type(value) is int and value >= 0 else "Unknown"

        for channel in data["channels"][:7]:
            detail = f"{count(channel['accepted'])} accepted · {count(channel['errors'])} send errors"
            items.append(item(channel["id"], channel["state"], detail))
        return {"items": items, "period": "Channel replies since " + clean(data["since"])}

    def chat(self, op, req):
        if not self.cookie:
            self.http("/login", login=True)
        path = "/api/agents/" + self.target + "/chat"
        if op == "send":
            require(self.cfg.get("send") is True and isinstance(req["text"], str)
                    and 0 < len(req["text"].strip()) <= 4000 and type(req["revision"]) is int)
            current = self.http(path)
            require(current["agent"] == self.target)
            if current["id"] != req.get("conversation") or current["revision"] != req["revision"]:
                raise ValueError("Chat changed")
            # Never repeat an admission, even on an ambiguous transport failure.
            self.http(path + "/turns", {"revision": req["revision"], "text": req["text"], "images": []})
            return {"accepted": True}
        require(op == "read")
        row = self.http(path)
        require(row["agent"] == self.target and type(row["revision"]) is int)
        turns = row["turns"][-10:]
        return {"revision": row["revision"], "conversation": row.get("id"),
                "turns": [dict(text=clean(t.get("text"), 4000), reply=clean(t.get("reply"), 8000),
                               state=clean(t["state"])) for t in turns],
                "pending": len((row.get("progress") or {}).get("approvals") or [])}

    def tasks(self):
        project = self.cfg["project"]
        board = self.http("/api/overview?" + urlencode({"project": project}))
        blocked = set(board["blocked_issues"])
        tasks = [i for i in board["issues"] if i.get("assignee") == self.target and i["project"] == project]
        rows = [item(i["title"], "blocked" if i["key"] in blocked else i["state"],
                     fields(i, "key", "assignee", "priority", "due_at") +
                     (" · Due " + clean(i["metadata"]["due_at"]) if (i.get("metadata") or {}).get("due_at") else ""),
                     key=i["key"], project=project)
                for i in tasks]
        keys = {i["key"] for i in tasks}
        events = [item(e["action"], detail=e["actor"], task=e["issue"], id=e["id"], at=e["created_at"] * 1000)
                  for e in board.get("activity", {}).get("items", []) if e["issue"] in keys]
        return {"items": rows[:100], "events": events[:100], "metrics": {"Assigned": len(tasks),
                "Blocked": sum(i["state"] == "blocked" for i in rows),
                "Done": sum(i["state"] == "done" for i in rows)}}

    def sessions(self):
        cfg = self.cfg
        def invoke(*args):
            command = [cfg["binary"], "--home", cfg["home"], "--config", cfg["config"], *args]
            result = subprocess.run(command, timeout=3, check=True, capture_output=True,
                                    stdin=subprocess.DEVNULL, env={"PATH": os.defpath, "HOME": str(Path.home())})
            require(len(result.stdout) <= LIMIT)
            return json.loads(result.stdout)
        try:
            work = invoke("work", "--json")["work"]
        except subprocess.CalledProcessError:
            # Session history can exist without an exact project grant.
            work = None
        catalog = invoke("sessions", "list")
        require(catalog["agent_id"] == self.target)
        stats = invoke("stats", "--days", "7", "--tools", "--json")
        counts = stats["tool_counts"]
        metrics = {"Current work": len(work) if work is not None else "Unknown", "7d runs": stats["runs_started"],
                   "Tool attempts": counts["attempts"], "Tools OK": counts["ok"],
                   "Skipped live journals": stats["coverage"]["skipped_live"],
                   **select(stats["usage"], "requests", "prompt_tokens", "completion_tokens", "unknown_requests")}
        metrics["Tools OK / attempts"] = (f"{counts['ok'] / counts['attempts']:.1%}"
                                           if counts["attempts"] else "Unknown")
        waits = stats.get("approval_waits")
        if waits is not None:
            metrics["Measured waits / recorded"] = f"{waits['measured']} / {waits['requests']}"
            metrics["Measured approval wait (ms)"] = waits["total_ms"] if waits["measured"] else "Unknown"
            metrics["Longest wait (ms)"] = waits["longest_ms"] if waits["measured"] else "Unknown"
        work = work or []
        seen = {w["session_id"] for w in work}
        rows = []
        for w in work:
            detail = fields(w, "last_recorded_action", "evidence")
            if w.get("active_tools"):
                detail += " · Active tools " + ", ".join(w["active_tools"])
            if w.get("last_prompt_tokens") is not None:
                detail += " · Latest prompt tokens " + str(w["last_prompt_tokens"])
            rows.append(item(w["session_id"], w["status"], detail,
                             session=w["session_id"], task=w.get("task_id")))
        for session in catalog["sessions"][:50]:
            if session["session_id"] not in seen:
                rows.append(item(session["session_id"], "subagent" if session.get("parent_session_id") else "recent",
                                 fields(session, "model", "parent_session_id"), session=session["session_id"]))
        if rows:
            try:
                prediction = invoke("context", "preview", "--session", rows[0]["session"], "--format", "json", ".")
                metrics["Next context estimate (bytes)"] = prediction["after_bytes"]
                metrics["Context limit (bytes)"] = prediction["max_context_bytes"] or "Disabled"
            except (subprocess.SubprocessError, KeyError):
                metrics["Next context estimate"] = "Unavailable"
        return {"items": rows[:50], "metrics": metrics,
                "reviews": [r for r in rows if r["state"] == "needs_approval"]}

    def reviews(self):
        data = self.http("/v1/console/inventory")
        now = int(time.time() * 1000)
        reviews = []
        for row in data["approvals"]:
            if (row["agent"] != self.target or row["stale_policy"] or row["approved"]
                    or row["expires_in_seconds"] <= 0):
                continue
            detail = fields(row, "agent", "method", "id")
            if "approvals_required" in row:
                detail += f" · {row['approvals_recorded']} of {row['approvals_required']} approvals"
            reviews.append(item(row["route"], "Pending", detail,
                                expires=now + row["expires_in_seconds"] * 1000))
        # Gateway deliberately omits grants and approvals for view-only roles.
        # A missing grant list therefore cannot prove that no requests exist.
        grants = [item("Workload access", "Suspended" if k.get("suspended") else "Expires",
                       " · ".join([self.target, ", ".join(k["routes"])]),
                       expires=now + k["expires_in_seconds"] * 1000)
                  for k in data.get("keys", []) if k["agent"] == self.target and k["expires_in_seconds"] > 0]
        return {"reviews": reviews, "items": grants}

    @staticmethod
    def audit_totals(text):
        # Router writes one final observation per request. Attempts, retries,
        # intermediate events and histogram buckets must never be added to it.
        prefix = "soulsteads_router_audit_"
        keys = {"duration_milliseconds_sum", "duration_milliseconds_count",
                "usage_total_tokens_samples_total", "usage_total_tokens_total"}
        groups = {}
        dropped = None
        for line in text.splitlines():
            if not line.startswith(prefix):
                continue
            name, _, sample = line[len(prefix):].partition(" ")
            field, _, labels = name.partition("{")
            if field == "observations_dropped_total":
                require(dropped is None and sample.isdecimal())
                dropped = int(sample)
            elif field in keys:
                require(re.fullmatch(r'route="[a-zA-Z0-9._-]{1,64}",class="[a-zA-Z0-9._-]{1,64}",endpoint="[a-zA-Z0-9._-]{1,64}"}', labels))
                row = groups.setdefault(labels, {})
                require(len(groups) <= 1024 and field not in row and sample.isdecimal())
                row[field] = int(sample)
        require(dropped is not None and all(row.keys() == keys for row in groups.values()))
        totals = {key: sum(row[key] for row in groups.values()) for key in keys}
        count = totals["duration_milliseconds_count"]
        coverage = totals["usage_total_tokens_samples_total"]
        require(coverage <= count)
        return {"Final requests observed": count,
                "Mean request time (ms)": round(totals["duration_milliseconds_sum"] / count, 2) if count else "Unknown",
                "Reported tokens": totals["usage_total_tokens_total"] if coverage else "Unknown",
                "Token samples / final requests": f"{coverage} / {count}",
                "Dropped metric observations": dropped}

    def metrics(self):
        data = self.http("/status")
        metrics = select(data, "requests_total", "rejects_total", "upstream_errors_total", "traffic_window_seconds")
        rows = []
        seen = set()
        for name, route in data["routes"].items():
            detail = [f"{k} {v}" for k, v in select(route, "model", "active", "limit", "attempts_5m").items()]
            ms = (route.get("last_probe") or {}).get("latency_ms")
            if ms is not None:
                detail.append(f"probe {ms} ms")
            recent = route.get("recent_request") or {}
            request = recent.get("request_id")
            if recent and (not request or request not in seen):
                seen.add(request)
                usage = recent.get("usage") or {}
                detail.extend("latest " + k + " " + str(v) for k, v in {
                    **select(recent, "elapsed_ms", "age_seconds"),
                    **select(usage, "input_tokens", "output_tokens", "total_tokens")}.items())
            telemetry = route.get("server_metrics") or {}
            for key, label in (("generation_tokens_per_second", "tokens/s"), ("requests_waiting", "queued")):
                value = telemetry.get(key)
                detail.append(f"{label} {value if value is not None else 'unknown'}")
            rows.append(item(name, route["state"], " · ".join(detail)))
        if self.cfg.get("audit"):
            try:
                metrics.update(self.audit_totals(self.http("/metrics")))
            except (Denied, OSError, ValueError, OverflowError, http.client.HTTPException):
                metrics["Request audit"] = "Unavailable"
        metrics["Spend"] = "Not reported"
        now = int(time.time() * 1000)
        events = [item(e["route"], e["stage"], str(e["elapsed_ms"]) + " ms",
                       id=e["seq"], at=now - 1000 * e["age_seconds"])
                  for e in data.get("realtime_telemetry", {}).get("events", [])[:100]]
        return {"items": rows[:100], "metrics": metrics, "events": events}

    def workflows(self):
        params = {"limit": 20}
        if self.cfg.get("work_id"):
            params["work_id"] = self.cfg["work_id"]
        runs = self.http("/api", {"method": "runs", "params": params})["result"]["runs"]
        runs = [r for r in runs[:20] if r["work_id"] == params.get("work_id", r["work_id"])]
        self.runs = {r["run_id"]: (r["work_id"], time.monotonic()) for r in runs}
        rows = [item(r["work_id"], r["status"], fields(r, "run_id", "created", "step_count") +
                     " · " + fields(r.get("failure") or {}, "step", "location"), run=r["run_id"]) for r in runs]
        events = [item(r["work_id"], "Started", r["run_id"], at=r["created"], id=r["run_id"])
                  for r in runs if isinstance(r.get("created"), (float, int))]
        try:
            schedules = self.http("/api", {"method": "schedules", "params": {}})["result"]
            rows.extend(item(s["schedule_name"], s["status"], fields(s, "schedule", "cron_timezone", "next_run"))
                        for s in schedules[:50] if s["context"]["work_id"] == params.get("work_id", s["context"]["work_id"]))
        except (Denied, OSError, ValueError, KeyError, http.client.HTTPException):
            rows.append(item("Schedules", "Unavailable"))
        data = {"items": rows, "events": events}
        active = {r["run_id"]: r["work_id"] for r in runs if r["status"] in ("PENDING", "ENQUEUED", "DELAYED")}
        if active:
            try:
                data["reviews"] = self.forge_reviews(active)
            except (Denied, OSError, ValueError, KeyError, TypeError, http.client.HTTPException):
                data["reviews_unavailable"] = True
        return data

    def forge_reviews(self, active):
        # Forge lists pending approvals for the entire credential. Match only
        # active runs in this source's bounded, work-filtered result.
        response = self.http("/api", {"method": "approvals", "params": {"state": "pending", "limit": 100}})
        now = int(time.time() * 1000)
        reviews = []
        for row in response["result"]["approvals"][:100]:
            run = row["run_id"]
            expires = row.get("expires_ms")
            if (run not in active or row["state"] != "pending" or row["actionable"] is not True
                    or (expires is not None and (type(expires) is not int or expires <= now))):
                continue
            detail = active[run] + " · " + fields(row, "owner", "step", "run_id", "approval_id")
            reviews.append(item(row["title"], "Pending", detail, expires=expires))
        return reviews

    def inspect(self, run):
        require(run in self.runs)
        work, checked = self.runs[run]
        require(time.monotonic() - checked <= 60)
        detail = self.http("/api", {"method": "inspect", "params": {"run_id": run}})["result"]
        require(detail["run_id"] == run and detail["work_id"] == work)
        workflow = detail.get("workflow") or {}
        if workflow.get("steps"):
            rows = [item(step["id"], clean(step.get("state") or "unknown").replace("_", " ").capitalize(),
                         fields(step, "action", "started_at", "completed_at"))
                    for step in workflow["steps"][:100]]
        else:
            rows = [item(s["function_name"], "Failed" if s.get("error") else
                         "Completed" if s.get("completed_at") else "Started",
                         fields(s, "function_id", "started_at", "completed_at")) for s in detail["steps"][:100]]
        output = detail.get("output")
        if workflow and isinstance(output, dict) and "output" in output:
            output = output["output"]
        artifacts = output.get("artifacts") if isinstance(output, dict) else None
        if isinstance(artifacts, list):
            for artifact in artifacts[:30]:
                if isinstance(artifact, dict):
                    name = clean(artifact.get("name")) or clean(artifact.get("path")).split("/")[-1]
                    rows.append(item(name or "Artifact", "Artifact",
                                     fields(artifact, "id", "object_id", "size", "bytes")))
        return {"items": rows}

    def skills(self):
        skills = self.http("/v1/rpc", {"method": "list_skills", "params": {}})["result"]
        installed = self.cfg.get("installed", {})
        rows = []
        for skill in skills[:100]:
            name = skill["name"]
            latest = skill.get("latest_reviewed")
            local = installed.get(name)
            detail = clean(skill.get("description"))
            if local:
                detail = "Installed " + local + (" · Review available version" if latest and local != latest else "")
            rows.append(item(name, latest or "No review", detail))
        return {"items": rows}

    def home(self):
        root = Path(self.cfg["path"])
        data = read_json(root / "soulsteads.json")
        require(data["name"] == self.target)
        return {"items": [item(name, "present" if (root / name).is_file() else "missing")
                          for name in ("AGENTS.md", "SOUL.md", "MEMORY.md", "soulsteads.json")],
                "metrics": select(data, "name", "runtime", "schema_version")}

    @staticmethod
    def platform(root):
        # The path is operator-selected. Names inside a component manifest must
        # stay within this bundle. A matching snapshot is not a runtime test.
        folder = Path(root) / "vendor/soulsteads-platform"
        manifest = read_json(folder / "components.json")
        components = manifest["components"]
        require(manifest["schema_version"] == 1 and 0 < len(components) <= 100)
        require(manifest["repository"] == "https://github.com/soulsteads/soulsteads-platform")
        require(re.fullmatch(r"[a-f0-9]{40}", manifest["source_commit"]))
        for component in components.values():
            name = component["file"]
            require(re.fullmatch(r"[A-Za-z0-9_][A-Za-z0-9._-]*", name))
            path = folder / name
            require(not path.is_symlink() and path.is_file())
            with path.open("rb") as f:
                raw = f.read(LIMIT + 1)
            if (len(raw) > LIMIT or len(raw) != component["bytes"] or
                    hashlib.sha256(raw).hexdigest() != component["sha256"]):
                return "Platform files differ"
        return f"Platform {manifest['source_commit'][:10]} · {len(components)} files match"

    @staticmethod
    def installed(path, repo):
        receipt = read_json(path)
        tag = receipt["release"]
        require(re.fullmatch(r"v[0-9]+[.][0-9]+[.][0-9]+", tag))
        require(receipt["installed"] is True and receipt["archive_verified"] is True)
        directory = Path(receipt["install_directory"])
        require(directory == Path(path).parent and directory.name == f"{repo}-{tag}")
        return tag

    def catalog(self):
        snapshot = read_json(self.cfg["path"])
        releases = {r["selector"]: r["tag"] for r in snapshot["releases"]}
        channels = snapshot["channels"]
        require(0 < len(channels) <= 64)
        rows = []
        for selector, channel in channels.items():
            repo = channel["repo"]
            tag = releases.get(selector)
            details = ["Suite pin " + tag if tag else "No suite pin"]
            receipt = self.cfg.get("receipts", {}).get(selector)
            checkout = self.cfg.get("checkouts", {}).get(selector)
            state = "Installation unknown"
            if receipt:
                try:
                    installed = self.installed(receipt, repo)
                    details.append("Receipt " + installed)
                    state = ("Matches pin" if installed == tag else "Different pin") if tag else "Receipt recorded"
                except (OSError, ValueError, KeyError, TypeError, Denied):
                    state = "Receipt unavailable"
            if checkout:
                try:
                    details.append(self.platform(checkout))
                except (OSError, ValueError, KeyError, TypeError, Denied):
                    details.append("Platform check unavailable")
            rows.append(item(selector, state, " · ".join(details)))
        return {"items": rows}

    def report(self):
        # Independent publishers can expose a projection without a Manager SDK.
        raw = read_json(self.cfg["path"]) if "path" in self.cfg else self.http("/v1/widgets/" + self.cfg["id"])
        require(raw["version"] == 1 and raw["agent"] == self.target)
        require(-30 <= time.time() - raw["observed"] / 1000 <= 120)
        result = {"metrics": {}, "published": raw["observed"], "period": clean(raw.get("period"))}
        for key, value in list(raw.get("metrics", {}).items())[:32]:
            if isinstance(value, (str, int, float)):
                result["metrics"][clean(key, 64)] = clean(value)
        if self.cfg["view"] == "billing":
            return result
        for field in ("items", "reviews", "events"):
            result[field] = [item(r["title"], r.get("state"), r.get("detail"),
                                  **select(r, "id", "task", "session", "at", "expires"))
                             for r in raw.get(field, [])[:100]]
        return result
