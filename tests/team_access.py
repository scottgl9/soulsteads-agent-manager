"""Run against a new disposable identity schema and a private Manager test root.
See docs/team-access.md. No real host operations are dispatched by this test.
"""
import base64
from contextlib import contextmanager
import hashlib
import http.client
import json
import os
from pathlib import Path
import secrets
import socket
import subprocess
import sys
import tempfile
from urllib.parse import parse_qs, urlencode, urlsplit
import uuid

binary = Path(sys.argv[1]).resolve()
profile = json.loads(Path(sys.argv[2]).read_text())
os.umask(0o077)
origin = "https://manager.example.test"
owner = {"username": "test-owner", "password": secrets.token_hex(24)}
password = secrets.token_hex(24)
clients = {"board": secrets.token_urlsafe(32), "chat": secrets.token_urlsafe(32)}
apps = [
    {"client_id": name, "redirect_uri": f"https://{name}.example.test/callback",
     "secret_sha256": hashlib.sha256(secret.encode()).hexdigest()}
    for name, secret in clients.items()
]


def cli(*args, data=None, success=True):
    result = subprocess.run([binary, "team", root, *args], input=data, capture_output=True, text=True)
    assert (result.returncode == 0) == success, (args[0], result.stderr)
    return result.stdout


@contextmanager
def serve():
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    proc = subprocess.Popen([binary, "serve", root, "--port", str(port)],
                            env={**os.environ, "SOULSTEADS_MANAGER_HTTPS_ORIGIN": origin},
                            stdout=subprocess.PIPE, text=True)
    try:
        assert proc.stdout.readline().strip()

        def api(path, body=None, *, status=200, bearer=None, cookie=None, form=False, extra=None):
            headers = {"Host": urlsplit(origin).netloc}
            if form:
                headers["Content-Type"] = "application/x-www-form-urlencoded"
                payload = urlencode(body)
            else:
                headers.update({"Origin": origin, "Content-Type": "application/json"})
                payload = json.dumps(body) if body else None
            if bearer:
                headers["Authorization"] = "Bearer " + bearer
            if cookie:
                headers["Cookie"] = cookie
            headers.update(extra or {})
            conn = http.client.HTTPConnection("127.0.0.1", port, timeout=20)
            conn.request("POST" if body else "GET", "/api/" + path, payload, headers)
            reply = conn.getresponse()
            data = reply.read()
            conn.close()
            assert reply.status == status, (path, reply.status, status)
            if status != 200:
                return None
            if path == "team/login":
                assert json.loads(data) == {"ok": True}
                session = reply.getheader("Set-Cookie")
                assert all(x in session for x in ("HttpOnly", "Secure", "SameSite=Strict", "__Host-"))
                return session.split(";")[0]
            return json.loads(data)
        yield api
    finally:
        proc.terminate()
        proc.wait(timeout=10)


def login(name, status=200, secret=password):
    return api("team/login", {"username": name, "password": secret}, status=status)


def session(cookie, status=200):
    return api("team", {"op": "session"}, cookie=cookie, status=status)


def handoff(cookie, binding, *, pending=False):
    verifier = secrets.token_urlsafe(32)
    challenge = base64.urlsafe_b64encode(hashlib.sha256(verifier.encode()).digest()).decode().rstrip("=")
    request = {"client_id": "board", "response_type": "code", "redirect_uri": apps[0]["redirect_uri"],
               "code_challenge_method": "S256", "code_challenge": challenge, "state": secrets.token_urlsafe(24)}
    body = {"op": "authorize", "binding": binding, "request": request}
    api("team", {**body, "request": {**request, "redirect_uri": apps[1]["redirect_uri"]}}, cookie=cookie, status=400)
    callback = urlsplit(api("team", body, cookie=cookie)["redirect"])
    query = parse_qs(callback.query)
    assert callback.netloc == "board.example.test" and query["state"] == [request["state"]]
    exchange = {"client_id": "board", "client_secret": clients["board"], "grant_type": "authorization_code",
                "code": query["code"][0], "redirect_uri": request["redirect_uri"], "code_verifier": verifier}
    if pending:
        return exchange
    api("identity/token", {**exchange, "code_verifier": secrets.token_urlsafe(32)}, form=True, status=401)
    api("identity/token", exchange, form=True, cookie=cookie, status=403)
    result = api("identity/token", exchange, form=True)
    assert 0 < result["expires_in"] <= 900
    api("identity/token", exchange, form=True, status=401)
    token = {"client_id": "board", "client_secret": clients["board"], "token": result["access_token"]}
    subject = api("identity/introspect", token, form=True)
    assert subject["active"] and subject["aud"] == "board" and subject["team"] == "alpha"
    assert subject["sub"] == accounts["member"] and "role" not in subject
    wrong = {**token, "client_id": "chat", "client_secret": clients["chat"]}
    assert api("identity/introspect", wrong, form=True) == {"active": False}
    return token


with tempfile.TemporaryDirectory(prefix="manager-rbac-") as temp:
    root = Path(temp).resolve()
    (root / "key").write_text(secrets.token_hex(32))
    node = root / "node.toml"
    initial = """id='here'
[[resource]]
id='board'
kind='workboard'
unit='synthetic.service'
control=true
[[resource]]
id='chat'
kind='messaging'
path='/private/test/path'
"""
    node.write_text(initial)
    (root / "fleet.toml").write_text(f"[[machine]]\nid='here'\nlocal='{node}'\n")
    subprocess.run([binary, "account-setup-stdin", root], input=json.dumps(owner), text=True, check=True)
    with serve() as api:
        assert "team_access" not in api("owner")
        api("team/login", owner, status=401)
        assert api("owner/login", owner)["session"].startswith("owner.")
    print("PASS unmanaged login and absence of team API", flush=True)
    cfg = root / "team-access.json"
    cfg.write_text(json.dumps({**profile, "applications": apps}))
    cli("init")
    cli("init", success=False)
    for user in ["viewer", "operator", "auditor", "member", "unassigned"]:
        cli("create", user, "--password-stdin", data=password)
    if "TEAM_LDAP_UUID" in os.environ:
        cli("create", "ivy", "--ldap-entry-uuid", os.environ["TEAM_LDAP_UUID"])
    accounts = {row["username"]: row["id"] for row in map(json.loads, cli("list").splitlines())}
    cli("grant", accounts["operator"], "alpha", "operator", "here/board")
    cli("grant", accounts["auditor"], "alpha", "auditor", "here/board")
    cli("grant", accounts["member"], "alpha", "member", "app:board")
    cli("grant", accounts["member"], "alpha", "operator", "app:chat", success=False)
    cli("grant", accounts["operator"], "alpha", "operator", "here/chat", success=False)
    if "ivy" in accounts:
        cli("grant", accounts["ivy"], "beta", "viewer", "here/chat")
    with serve() as api:
        admin = api("owner/login", owner)["session"]
        assert api("owner")["team_access"]
        settings = api("team-access", bearer=admin)
        target = next(t for t in settings["targets"] if t["scope"] == "here/board")
        grant = {"op": "grant", "account": accounts["viewer"], "team": "alpha", "role": "viewer",
                 "scope": target["scope"], "policy": target["policy"]}
        api("team-access", {**grant, "team": "other"}, status=409, bearer=admin)
        api("team-access", grant, bearer=admin)
        login("viewer", 401, "wrong")
        login("unassigned", 401)
        if "ivy" in accounts:
            login("ivy", 401, "wrong")
            ivy = login("ivy", secret=os.environ["TEAM_LDAP_PASSWORD"])
            assert session(ivy)["assignments"][0]["team"] == "beta"
            print("PASS OpenLDAP authentication and assignment", flush=True)
        viewer, operator, auditor, member = map(login, ("viewer", "operator", "auditor", "member"))
        v, o, a, m = [session(c)["assignments"][0]["id"] for c in (viewer, operator, auditor, member)]
        for path in ["fleet", "history", "apps", "team-access", "storage", "settings", "vault"]:
            api(path, cookie=operator, status=401)
        for path in ["act", "owner/change", "app-login/here/board", "native-install/here/workboard/preview"]:
            api(path, {"op": "unused"}, cookie=operator, status=401)
        api("team", {"op": "session"}, cookie=viewer, status=403, extra={"Origin": "https://wrong.test"})
        for foreign in (o, str(uuid.uuid4())):
            api("team", {"op": "inspect", "binding": foreign}, cookie=viewer, status=404)
        api("team", {"op": "inspect", "binding": m}, cookie=member, status=403)
        assert "actions" not in api("team", {"op": "inspect", "binding": v}, cookie=viewer)
        assert "actions" in api("team", {"op": "inspect", "binding": o}, cookie=operator)
        for cookie, binding, action in [(viewer, v, "start"), (auditor, a, "restart"), (operator, o, "check")]:
            api("team", {"op": "control", "action": action, "revision": "0"*64, "binding": binding,
                         "ticket": str(uuid.uuid4())}, cookie=cookie, status=403)
        api("team", {"op": "history", "binding": v}, cookie=viewer, status=403)
        assert api("team", {"op": "history", "binding": a}, cookie=auditor)["events"] == []
        node.write_text(initial + "# changed\n")
        api("team", {"op": "inspect", "binding": o}, cookie=operator, status=404)
        change = {"op": "set_role", "binding": v, "role": "auditor"}
        api("team-access", change, status=409, bearer=admin)
        node.write_text(initial)
        print("PASS resource, role, origin, private API and policy isolation", flush=True)
        api("team-access", change, cookie=operator, status=401)
        cli("set-role", v, "member", success=False)
        api("team-access", {**change, "role": "member"}, bearer=admin, status=400)
        api("team-access", {**change, "binding": m}, bearer=admin, status=409)
        api("team-access", {**change, "role": "viewer"}, bearer=admin, status=409)
        assert session(viewer)["assignments"][0]["id"] == v
        api("team-access", change, bearer=admin)
        session(viewer, 401)
        api("team-access", change, bearer=admin, status=409)
        cli("revoke", v, success=False)
        viewer = login("viewer")
        replacement = session(viewer)["assignments"][0]
        assert replacement["role"] == "auditor" and replacement["id"] != v
        assert replacement["scope"] == "here/board" and replacement["team"] == "alpha"
        assert api("team", {"op": "history", "binding": replacement["id"]}, cookie=viewer)["events"] == []
        cli("set-role", replacement["id"], "viewer")
        session(viewer, 401)
        viewer = login("viewer")
        v = session(viewer)["assignments"][0]["id"]
        api("team", {"op": "history", "binding": v}, cookie=viewer, status=403)
        cli("grant", accounts["unassigned"], "beta", "viewer", "here/chat")
        readonly = session(login("unassigned"))["assignments"][0]
        api("team-access", {**change, "binding": readonly["id"], "role": "operator"}, bearer=admin, status=400)
        cli("revoke", readonly["id"])
        print("PASS atomic role edits, stale assignment rejection and host policy", flush=True)
        second = login("member")
        token = handoff(member, m)
        pending = handoff(second, m, pending=True)
        signout = {"op": "revoke_sessions", "account": accounts["member"]}
        api("team-access", signout, cookie=operator, status=401)
        api("team-access", {**signout, "account": str(uuid.uuid4())}, bearer=admin, status=409)
        def active_sessions():
            roster = api("team-access", bearer=admin)["accounts"]
            return next(a["sessions"] for a in roster if a["username"] == "member")
        assert active_sessions() == 2
        api("team-access", signout, bearer=admin)
        assert active_sessions() == 0
        session(member, 401)
        session(second, 401)
        assert not api("identity/introspect", token, form=True)["active"]
        api("identity/token", pending, form=True, status=401)
        assert session(operator)["username"] == "operator"
        member = login("member")
        assert session(member)["assignments"][0]["id"] == m
        print("PASS owner sign-out across sessions, product tokens and pending approvals", flush=True)
        token = handoff(member, m)
        api("identity/revoke", token, form=True)
        assert not api("identity/introspect", token, form=True)["active"]
        token = handoff(member, m)
        api("team", {"op": "logout"}, cookie=member)
        assert not api("identity/introspect", token, form=True)["active"]
        session(member, 401)
        print("PASS managed product handoff, isolation, one-use codes and logout", flush=True)
        api("team-access", {"op": "revoke", "binding": v}, bearer=admin)
        session(viewer, 401)
        api("team-access", {"op": "set_enabled", "account": accounts["operator"], "enabled": False}, bearer=admin)
        session(operator, 401)
        cli("enable", "operator")
        session(operator, 401)
        cli("reset-password", "auditor", "--password-stdin", data=secrets.token_hex(24))
        session(auditor, 401)
        audit = cli("audit")
        assert password not in audit and "role_denied" in audit and "unassigned_resource" in audit
        entries = list(map(json.loads, audit.splitlines()))
        edits = [(e["actor"], e["role"]) for e in entries if e["event"] == "set_role"]
        assert edits == [("manager-host", "viewer"), ("manager-owner", "auditor")]
        assert any(e["event"] == "revoke_sessions" and e["account"] == accounts["member"]
                   and e["actor"] == "manager-owner" for e in entries)
    with serve() as api:
        session(operator, 401)
        assert session(login("operator"))["username"] == "operator"
    cfg.write_text(json.dumps({**profile, "audience":"manager.different-installation"}))
    cli("list", success=False)
    with serve() as api:
        login("operator", 503)
    cfg.write_text(json.dumps({**profile, "postgres": {**profile["postgres"], "port": 1}}))
    with serve() as api:
        login("operator", 503)
        assert api("owner/login", owner)["session"].startswith("owner.")
    print("PASS revocation across restart, password reset, database outage and owner recovery")
