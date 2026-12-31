"""Serve a versioned widget manifest to one private Manager over a Unix socket."""
import argparse
import json
import os
from pathlib import Path
import re
import secrets
import signal
import socketserver
import stat
import threading
import time

from providers import Provider, Denied

ID = re.compile(r"[a-zA-Z0-9][a-zA-Z0-9._-]{0,63}")
VIEWS = {"messaging": "chat", "workboard": "tasks", "harness": "sessions",
         "gateway": "reviews", "router": "metrics", "forge": "workflows",
         "computer": "preview", "hindsight": "knowledge", "skillstore": "catalog",
         "home": "catalog", "manager": "catalog", "memory": "knowledge"}
REPORTS = {"sessions", "tasks", "reviews", "metrics", "workflows", "activity",
           "catalog", "network", "performance", "delivery"}


def private(path, directory=False):
    info = path.lstat()
    check = stat.S_ISDIR if directory else stat.S_ISREG
    if not check(info.st_mode) or info.st_uid != os.getuid() or info.st_mode & 0o077:
        raise ValueError("Use an owned private directory (0700) and configuration (0600)")


class Registry:
    def __init__(self, config):
        if config.get("version") != 1 or not 1 <= len(config["sources"]) <= 64:
            raise ValueError("Expected version 1 with 1 to 64 sources")
        self.sources = {}
        for entry in config["sources"]:
            key = entry["id"]
            fields = ("id", "node", "resource")
            if entry["kind"] == "manager":
                if "agent" in entry or "target" in entry:
                    raise ValueError("Manager inventory is machine scoped")
            else:
                fields += ("agent",)
            if key in self.sources or not all(ID.fullmatch(entry[k]) for k in fields):
                raise ValueError("Check unique source IDs and exact node, resource and agent IDs")
            view = VIEWS.get(entry["kind"])
            if entry["kind"] == "messaging":
                view = entry.get("view", "chat")
                if view not in ("chat", "delivery"):
                    raise ValueError("Expected a chat or delivery view")
            if entry["kind"] == "report" and entry["view"] in REPORTS:
                view = entry["view"]
            if not view:
                raise ValueError("Unsupported provider")
            send = entry.get("send", False)
            if type(send) is not bool or (send and view != "chat"):
                raise ValueError("Only Messaging permits an explicit send grant")
            methods = {"preview": ["frame"], "knowledge": ["search"]}.get(view, ["read"])
            browse = entry.get("browse", False)
            if type(browse) is not bool or (browse and entry["kind"] != "hindsight"):
                raise ValueError("Only Hindsight permits an explicit browse grant")
            if browse:
                methods.append("recent")
            if entry["kind"] == "forge":
                methods.append("inspect")
            info = {k: entry[k] for k in (*fields, "kind")}
            info.update(view=view, label=entry.get("label", key), binding=secrets.token_hex(16),
                        operations=methods + (["send"] if send else []))
            if view == "knowledge":
                info["scope"] = entry.get("scope", "Sharing unknown")
            if view == "chat":
                info["target"] = entry["target"]
            self.sources[key] = (info, Provider(entry), threading.Lock())

    def handle(self, req):
        op = req["op"]
        if op == "manifest":
            return {"sources": [info for info, _, _ in self.sources.values()]}
        info, provider, lock = self.sources[req["source"]]
        # Restarting or reconfiguring the provider invalidates every old binding.
        if req.get("binding") != info["binding"] or op not in info["operations"]:
            raise Denied()
        if not lock.acquire(blocking=False):
            return {"error": "busy"}
        try:
            data = provider.request(op, req)
            return {"data": data, "observed": int(time.time() * 1000)}
        finally:
            lock.release()


class Server(socketserver.ThreadingUnixStreamServer):
    request_queue_size = 16


class Handler(socketserver.StreamRequestHandler):
    def handle(self):
        self.request.settimeout(10)
        try:
            raw = self.rfile.read(32769)
            if len(raw) > 32768:
                raise Denied()
            result = self.server.registry.handle(json.loads(raw))
            payload = json.dumps({"version": 1, **result}, allow_nan=False, ensure_ascii=False).encode()
            if len(payload) > 3 * 1024 * 1024:
                raise ValueError()
        except Denied:
            payload = b'{"version":1,"error":"denied"}'
        except Exception:
            # Never echo a private endpoint, response, key, message or exception.
            payload = b'{"version":1,"error":"unavailable"}'
        try:
            self.wfile.write(payload)
        except OSError:
            pass


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("directory", type=Path, help="Manager state directory")
    cli.add_argument("config", type=Path, help="Private provider configuration")
    cli.add_argument("--check", action="store_true")
    args = cli.parse_args()
    os.umask(0o077)
    private(args.directory, True)
    private(args.config)
    registry = Registry(json.loads(args.config.read_text()))
    if args.check:
        print(f"Validated {len(registry.sources)} widget sources offline")
        return
    path = args.directory / "widgets.sock"
    def terminate(*_):
        raise SystemExit()
    signal.signal(signal.SIGTERM, terminate)
    with Server(str(path), Handler) as server:
        server.registry = registry
        inode = path.stat().st_ino
        try:
            server.serve_forever()
        except KeyboardInterrupt:
            pass
        finally:
            if path.exists() and path.lstat().st_ino == inode:
                path.unlink()


if __name__ == "__main__":
    main()
