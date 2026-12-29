#!/usr/bin/env python3
"""Exercise account change and session invalidation against a disposable Manager."""
import http.client
import json
import os
from pathlib import Path
import secrets
import socket
import subprocess
import sys
import tempfile
import time

binary = Path(sys.argv[1]).resolve()
os.umask(0o077)
with tempfile.TemporaryDirectory(prefix="manager-account-change-") as directory:
    root = Path(directory)
    key = secrets.token_hex(32)
    (root / "key").write_text(key + "\n")
    (root / "node.toml").write_text("id='local'\n")
    (root / "fleet.toml").write_text("[[machine]]\nid='local'\nlocal='" + str(root / "node.toml") + "'\n")
    credentials = {"username": "owner", "password": "a synthetic initial password"}
    subprocess.run([binary, "account-setup-stdin", root], input=json.dumps(credentials),
                   text=True, capture_output=True, check=True)
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    origin = f"http://127.0.0.1:{port}"
    server = subprocess.Popen([binary, "serve", root, "--port", str(port)],
                              stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    def request(method, path, body=None, token=None):
        headers = {"Origin": origin, "Content-Type": "application/json"}
        if token:
            headers["Authorization"] = "Bearer " + token
        connection = http.client.HTTPConnection("127.0.0.1", port, timeout=5)
        connection.request(method, path, json.dumps(body) if body else None, headers)
        response = connection.getresponse()
        data = response.read()
        status = response.status
        connection.close()
        return status, data
    try:
        for _ in range(100):
            try:
                if request("GET", "/api/owner")[0] == 200:
                    break
            except OSError:
                time.sleep(.05)
        else:
            raise RuntimeError("Manager did not start")
        status, data = request("POST", "/api/owner/login", credentials)
        assert status == 200
        token = json.loads(data)["session"]
        change = {"current_password": "incorrect password", "username": "new-owner",
                  "new_password": "a synthetic replacement password"}
        saved = (root / "owner-account.json").read_bytes()
        time.sleep(.55)
        assert request("POST", "/api/owner/change", change, token)[0] == 400
        assert (root / "owner-account.json").read_bytes() == saved
        assert request("POST", "/api/owner/change", change, key)[0] == 401
        change["current_password"] = credentials["password"]
        time.sleep(.55)
        assert request("POST", "/api/owner/change", change, token)[0] == 200
        assert request("GET", "/api/settings", token=token)[0] == 401
        time.sleep(.55)
        assert request("POST", "/api/owner/login", credentials)[0] == 401
        time.sleep(.55)
        new = {"username": change["username"], "password": change["new_password"]}
        status, data = request("POST", "/api/owner/login", new)
        assert status == 200
        assert request("GET", "/api/settings", token=json.loads(data)["session"])[0] == 200
        print("PASS owner change, incorrect password, host-key rejection and stale-session invalidation")
    finally:
        server.terminate()
        server.wait(timeout=10)
