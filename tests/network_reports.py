"""Exercise the Unix adapter and an HTTPS publisher on an internal Docker network."""
import json
import os
from pathlib import Path
import secrets
import shutil
import subprocess
import sys
import tempfile
import time
import unittest

WIDGETS = Path(__file__).resolve().parents[1] / "scripts/widgets"
IMAGES = json.loads(Path(__file__).with_name("network-images.json").read_text())
sys.path.insert(0, str(WIDGETS))
from report_file import publish


def docker(*args, script=None):
    return subprocess.run(["docker", *args], check=True, timeout=90, text=True,
                          input=script, stdout=subprocess.PIPE).stdout.strip()


def certificates(root, server, client):
    def openssl(*args):
        subprocess.run(["openssl", *args], check=True, cwd=root, timeout=20, capture_output=True)

    # The client CA key and the CSR stay outside both mounts.
    for name in ("reports", "manager-ca", "manager"):
        extra = [] if name == "manager" else ["-x509", "-days", "1"]
        if name == "reports":
            extra += ["-addext", "subjectAltName=DNS:reports"]
        openssl("req", "-new", "-newkey", "rsa:2048", "-nodes", "-subj", "/CN=" + name,
                "-keyout", name + ".key", "-out", name + ".pem", *extra)
    openssl("x509", "-req", "-in", "manager.pem", "-CA", "manager-ca.pem", "-CAkey",
            "manager-ca.key", "-set_serial", "1", "-days", "1", "-out", "manager.crt")
    shutil.copy(root / "manager-ca.pem", server)
    shutil.copy(root / "reports.pem", server / "server.crt")
    shutil.copy(root / "reports.key", server / "server.key")
    shutil.copy(root / "reports.pem", client / "server.pem")
    (client / "identity.pem").write_bytes((root / "manager.crt").read_bytes() +
                                          (root / "manager.key").read_bytes())


SOCKET = """
import json, socket
with socket.socket(socket.AF_UNIX) as s:
    s.connect('/state/widgets.sock')
    s.sendall(json.dumps(REQUEST).encode())
    s.shutdown(socket.SHUT_WR)
    print(s.makefile().read())
"""


class NetworkReports(unittest.TestCase):
    def start(self, *args):
        uid, gid = os.getuid(), os.getgid()
        container = docker("run", "-d", "--network", self.network, "--user", f"{uid}:{gid}",
                           "--cap-drop", "ALL", "--security-opt", "no-new-privileges",
                           "--read-only", *args)
        self.addCleanup(docker, "rm", "-f", container)
        return container

    def client(self, script):
        return docker("exec", "-i", self.adapter, "python", "-B", "-", script=script)

    def request(self, **req):
        return json.loads(self.client("REQUEST = " + repr(req) + "\n" + SOCKET))

    def test_authenticated_report_and_reconnection(self):
        self.assertNotEqual(os.getuid(), 0, "Run as a regular user")
        prev = os.umask(0o077)
        self.addCleanup(os.umask, prev)
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        root = Path(temp.name)
        server, client = root / "server", root / "client"
        server.mkdir()
        client.mkdir()
        certificates(root, server, client)
        shutil.copy(WIDGETS / "reports.nginx.conf", server / "nginx.conf")
        entry = dict(id="spend", node="east", resource="router", agent="atlas", kind="report",
                     view="billing", origin="https://reports:8443", ca_file="/client/server.pem",
                     client_identity="/client/identity.pem")
        (client / "config.json").write_text(json.dumps(dict(version=1, sources=[entry])))

        def update(amount, age=0):
            publish(server / "spend.json", dict(version=1, publisher="router-billing", agent="atlas",
                    observed=int((time.time() - age) * 1000), metrics={"Reconciled spend (USD)": amount}))

        update("$0.003500")
        self.network = "reports-" + secrets.token_hex(8)
        docker("network", "create", "--internal", self.network)
        self.addCleanup(docker, "network", "rm", self.network)
        peer = self.start("--network-alias", "reports", "--network-alias", "wrongname",
                          "--tmpfs", "/tmp:rw,nosuid,noexec", "-v", f"{server}:/reports:ro",
                          "--entrypoint", "nginx", IMAGES["nginx"], "-c", "/reports/nginx.conf",
                          "-g", "daemon off;")
        self.adapter = self.start("--tmpfs", f"/state:uid={os.getuid()},gid={os.getgid()},mode=0700",
                                  "-v", f"{client}:/client:ro", "-v", f"{WIDGETS}:/app:ro",
                                  IMAGES["python"], "python", "-B", "/app/serve.py", "/state",
                                  "/client/config.json")
        self.client("""
from pathlib import Path
import time
for _ in range(100):
    if Path('/state/widgets.sock').is_socket():
        break
    time.sleep(.05)
""")
        manifest = self.request(op="manifest")
        self.assertNotIn("/client", str(manifest))
        read = dict(op="read", source="spend", binding=manifest["sources"][0]["binding"])

        def expect(amount):
            for _ in range(20):
                result = self.request(**read)
                if "data" in result:
                    self.assertEqual(result["data"]["metrics"], {"Reconciled spend (USD)": amount})
                    return
                time.sleep(.1)
            self.fail(f"Missing report {result}")

        expect("$0.003500")
        self.client("""
import http.client, ssl
context = ssl.create_default_context(cafile='/client/server.pem')
conn = http.client.HTTPSConnection('reports', 8443, context=context, timeout=4)
conn.request('GET', '/v1/widgets/spend')
assert conn.getresponse().status == 400
context.load_cert_chain('/client/identity.pem')
conn = http.client.HTTPSConnection('wrongname', 8443, context=context, timeout=4)
try:
    conn.connect()
except ssl.SSLCertVerificationError as error:
    assert 'hostname mismatch' in str(error).lower()
else:
    raise AssertionError('Unexpected DNS identity')
""")
        update("$0.003500", age=180)
        self.assertEqual(self.request(**read), {"version": 1, "error": "denied"})
        docker("stop", "-t", "1", peer)
        self.assertEqual(self.request(**read), {"version": 1, "error": "unavailable"})
        update("$0.012300")
        docker("start", peer)
        expect("$0.012300")


if __name__ == "__main__":
    unittest.main()
