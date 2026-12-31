// Run with MANAGER_BIN, CHROMIUM and Playwright. Never contacts a host engine.
"use strict";
const assert = require("node:assert/strict");
const { randomBytes } = require("node:crypto");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { spawn } = require("node:child_process");
const { once } = require("node:events");
const { test } = require("node:test");
const { chromium } = require("playwright");

test("the owner grants and revokes exact IDs, including missing containers", { timeout: 90000 }, async () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "manager-docker-settings-"));
  const socket = path.join(root, "engine.sock");
  const key = randomBytes(32).toString("hex");
  let id = "a".repeat(64);
  let reads = 0;
  const started = "2026-01-01T00:00:00Z";
  const engine = require("node:http").createServer((req, res) => {
    const pathname = req.url.split("?")[0];
    assert.equal(req.method, "GET");
    reads++;
    if (pathname === "/version") return res.end(JSON.stringify({ ApiVersion: "1.44", MinAPIVersion: "1.24" }));
    if (pathname === "/v1.44/info") return res.end(JSON.stringify({ ID: "test", CgroupDriver: "systemd" }));
    if (pathname === "/v1.44/containers/json")
      return res.end(JSON.stringify(req.url.includes("filters=") ? [] : [{ Id: id }]));
    if (pathname === `/v1.44/containers/${id}/json`) return res.end(JSON.stringify({
      Id: id, Name: "/worker", Image: "sha256:" + "b".repeat(64), Config: { Image: "worker:test" },
      State: { Status: "running", StartedAt: started, FinishedAt: "0001-01-01T00:00:00Z" }, Created: started,
    }));
    res.writeHead(404).end();
  });
  engine.listen(socket);
  await once(engine, "listening");
  const policy = path.join(root, "local.toml");
  const write = (name, data) => fs.writeFileSync(path.join(root, name), data, { mode: 0o600 });
  write("key", key);
  write("fleet.toml", `[[machine]]\nid="local"\nlocal="${policy}"\n`);
  write("local.toml", `id="local"\n[[resource]]\nid="console"\nkind="manager"\nport=7810\n[docker]\nobserve=true\nsocket="${socket}"\n`);
  const manager = spawn(process.env.MANAGER_BIN, ["serve", root, "--port", "0"], {
    stdio: ["ignore", "pipe", "inherit"],
  });
  let browser;
  try {
    const [line] = await once(manager.stdout, "data");
    browser = await chromium.launch({ executablePath: process.env.CHROMIUM, chromiumSandbox: true });
    const page = await browser.newPage();
    page.setDefaultTimeout(12000);
    const button = name => page.getByRole("button", {name, exact: true});
    const origin = line.toString().trim();
    await page.goto(origin);
    await page.getByLabel("Access key").fill(key);
    const ownerRequest = page.waitForRequest(r => r.url() === `${origin}/api/fleet`);
    await button("Sign in").click();
    const authorization = (await ownerRequest).headers().authorization;
    assert.ok(authorization.startsWith("Bearer owner."));
    const readSettings = (node, auth) => fetch(`${origin}/api/settings/docker/${node}`, {
      method: "POST", headers: { origin, "content-type": "application/json", ...(auth ? { authorization: auth } : {}) }, body: "{}",
    });
    const originalPolicy = fs.readFileSync(policy, "utf8");
    const fleetPath = path.join(root, "fleet.toml");
    const originalFleet = fs.readFileSync(fleetPath, "utf8");
    const beforeReads = reads;
    assert.equal((await readSettings("local")).status, 401);
    assert.equal((await readSettings("local", `Bearer ${key}`)).status, 401);
    assert.equal((await readSettings("not-enrolled", authorization)).status, 400);
    const alternate = path.join(root, "alternate.toml");
    write("alternate.toml", originalPolicy);
    try {
      write("fleet.toml", `[[machine]]\nid="local"\nlocal="${alternate}"\n`);
      const refusal = await readSettings("local", authorization);
      assert.equal(refusal.status, 400);
      assert.match((await refusal.json()).error, /Reload the current local inventory/);
      assert.equal(fs.readFileSync(alternate, "utf8"), originalPolicy);
    } finally { write("fleet.toml", originalFleet); }
    assert.equal(fs.readFileSync(policy, "utf8"), originalPolicy);
    assert.equal(reads, beforeReads);
    await button("Settings").click();
    const load = () => button("Load Docker settings").click();
    const allow = page.getByLabel("Allow stop");
    const save = () => button("Save container access").click();
    page.on("dialog", async dialog => {
      assert.match(dialog.message(), /Change Docker access on local/);
      await dialog.accept();
    });
    await load();
    await allow.check();
    fs.appendFileSync(policy, "# other operator\n");
    await save();
    await page.getByText(/Policy changed/).waitFor();
    await load();
    await allow.check();
    const original = id;
    id = "d".repeat(64);
    await save();
    await page.getByText(/Container no longer visible/).waitFor();
    assert.doesNotMatch(fs.readFileSync(policy, "utf8"), /docker.control/);
    await load();
    await allow.check();
    await save();
    await page.getByText("Current grant: stop", { exact: true }).waitFor();
    const granted = id;
    id = original;
    await load();
    await page.getByText("Current grant: none", { exact: true }).waitFor();
    await page.getByLabel("Docker container", { exact: true }).selectOption(granted);
    assert.equal(await allow.count(), 0);
    await button("Revoke container access").click();
    await page.getByText("Current grant: none", { exact: true }).waitFor();
    await button("Disable observation").click();
    await page.getByText(/Docker observation is off/).waitFor();
    const saved = fs.readFileSync(policy, "utf8");
    assert.match(saved, /# other operator/);
    assert.doesNotMatch(saved, /docker.control/);
  } finally {
    await browser?.close();
    engine.close();
    if (manager.exitCode === null && manager.signalCode === null) {
      manager.kill();
      await once(manager, "exit");
    }
    fs.rmSync(root, { recursive: true, force: true });
  }
});
