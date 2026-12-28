// Run with Playwright and a sandbox-capable Chromium against the installed Manager.
const assert = require("node:assert/strict");
const { spawn } = require("node:child_process");
const { randomBytes } = require("node:crypto");
const { once } = require("node:events");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { chromium } = require("playwright");

const bin = path.resolve(process.env.MANAGER_BIN || "target/debug/soulsteads-agent-manager");
const root = fs.mkdtempSync(path.join(os.tmpdir(), "manager-session-"));
const key = randomBytes(32).toString("hex");
const password = "fixture passphrase " + randomBytes(12).toString("hex");
const storageKey = "manager-session";

function fixture(mode) {
  const folder = fs.mkdtempSync(path.join(root, mode + "-"));
  const write = (file, text) => fs.writeFileSync(path.join(folder, file), text, { mode: 0o600 });
  write("key", key);
  write("node.toml", "id='local'\n[[resource]]\nid='test-console'\nkind='manager'\nport=7810\n");
  write("fleet.toml", `[[machine]]\nid='local'\nlocal='${folder}/node.toml'\n`);
  return folder;
}
async function serve(folder, port = 0) {
  const child = spawn(bin, ["serve", folder, "--port", String(port)], { stdio: ["ignore", "pipe", "inherit"] });
  const [chunk] = await once(child.stdout, "data");
  return { child, url: String(chunk).trim() };
}
async function stop(child) {
  if (child.exitCode !== null || child.signalCode !== null) return;
  const exited = once(child, "exit");
  child.kill();
  await exited;
}
function button(page, name) {
  return page.getByRole("button", { name, exact: true });
}
async function signIn(page, mode, credential) {
  const sign = button(page, "Sign in");
  await sign.waitFor();
  if (mode === "legacy") await page.getByLabel("Access key").fill(credential);
  else {
    await page.getByLabel("Username", { exact: true }).fill("owner");
    await page.getByLabel("Password", { exact: true }).fill(credential);
  }
  await sign.click();
}
async function inventory(page) {
  await page.locator("#shell").waitFor({ state: "visible", timeout: 3500 });
  await page.waitForFunction(() => !document.querySelector("#refresh").disabled);
}
async function tabState(page) {
  return page.evaluate(key => ({
    token: sessionStorage.getItem(key), keys: Object.keys(sessionStorage),
    persistent: localStorage.length, cookies: document.cookie,
  }), storageKey);
}
const auth = token => ({ Authorization: "Bearer " + token });

async function exercise(browser, mode) {
  const folder = fixture(mode);
  let { child, url } = await serve(folder);
  const context = await browser.newContext();
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", error => errors.push(error.message));
  page.setDefaultTimeout(6000);
  try {
    if (mode === "account") {
      const setup = await fetch(url + "/api/owner/setup", {
        method: "POST", headers: { ...auth(key), Origin: url, "Content-Type": "application/json" },
        body: JSON.stringify({ username: "owner", password }),
      });
      assert.equal(setup.status, 200);
    } else {
      const foreign = await fetch(url + "/api/owner/legacy-login", {
        method: "POST", headers: { ...auth(key), Origin: "http://127.0.0.1:1" },
      });
      assert.equal(foreign.status, 403);
    }
    await page.goto(url);
    await signIn(page, mode, "incorrect");
    await page.locator("#problem").getByText(/not accepted/).waitFor();
    assert.equal((await tabState(page)).token, null);
    if (mode === "account") await new Promise(resolve => setTimeout(resolve, 550));
    await signIn(page, mode, mode === "account" ? password : key);
    await inventory(page);
    await page.reload();
    await inventory(page); // Baseline fails here: it returns to sign-in.
    const first = await tabState(page);
    assert.match(first.token || "", /^owner\.[a-f0-9]{64}$/);
    assert.deepEqual(first.keys, [storageKey]);
    assert.equal(first.persistent, 0);
    assert.equal(first.cookies, "");
    assert(!JSON.stringify(first).includes(key) && !JSON.stringify(first).includes(password));
    assert(!page.url().includes(first.token));
    if (mode === "account") {
      const paths = "**/api/{fleet,apps,history}";
      await page.route(paths, route => route.fulfill({ status: 503 }));
      await page.reload();
      await inventory(page);
      await page.getByText("Manager unavailable. Refresh to try again.", { exact: false }).waitFor();
      assert.equal((await tabState(page)).token, first.token);
      assert.equal((await fetch(url + "/api/fleet", { headers: auth(first.token) })).status, 200);
      await page.unroute(paths);
      await button(page, "Refresh").click();
      await page.getByText("test-console", { exact: true }).first().waitFor();
      await inventory(page);
      assert.equal((await tabState(page)).token, first.token);
    }
    const newTab = await context.newPage();
    await newTab.goto(url);
    await button(newTab, "Sign in").waitFor();
    assert.equal((await tabState(newTab)).token, null);
    await newTab.close();

    if (mode === "legacy") {
      await button(page, "Vault").click();
      await page.getByRole("heading", { name: "Set up the local vault", exact: true }).waitFor();
      const vaultPassphrase = "private fixture vault " + randomBytes(12).toString("hex");
      await page.getByLabel("Vault passphrase").fill(vaultPassphrase);
      await button(page, "Create vault").click();
      await page.getByText("Vault created and unlocked.", { exact: true }).waitFor();
      const request = page.waitForRequest(item => item.url().endsWith("/api/fleet"));
      await page.reload();
      await inventory(page);
      await page.getByRole("heading", { name: "Unlock the local vault", exact: true }).waitFor();
      assert.equal((await request).headers()["x-manager-vault-session"], undefined);
      assert.equal((await tabState(page)).token, first.token);
      assert(!JSON.stringify(await tabState(page)).includes(vaultPassphrase));
      await button(page, "Overview").click();
    }

    await page.route("**/api/fleet", async route => {
      const reply = await route.fetch();
      await pending;
      await route.fulfill({ response: reply });
    });
    let release;
    const pending = new Promise(resolve => { release = resolve; });
    const fleet = page.waitForRequest(request => request.url().endsWith("/api/fleet"));
    await button(page, "Refresh").click();
    await fleet;
    const logout = page.waitForResponse(response => response.url().endsWith("/api/owner/logout"));
    await button(page, "Sign out").click();
    assert.equal((await logout).status(), 204);
    release();
    await page.unrouteAll({ behavior: "wait" });
    assert.equal((await fetch(url + "/api/fleet", { headers: auth(first.token) })).status, 401);
    assert.equal((await tabState(page)).token, null);
    await page.reload();
    await button(page, "Sign in").waitFor();

    await signIn(page, mode, mode === "account" ? password : key);
    await inventory(page);
    const next = (await tabState(page)).token;
    let trusted = key;
    assert.notEqual(next, first.token);
    if (mode === "legacy") {
      const migration = await fetch(url + "/api/owner/setup", {
        method: "POST", headers: { ...auth(key), Origin: url, "Content-Type": "application/json" },
        body: JSON.stringify({ username: "owner", password }),
      });
      assert.equal(migration.status, 200);
      assert.equal((await fetch(url + "/api/fleet", { headers: auth(next) })).status, 401);
      await page.reload();
      await page.getByLabel("Username", { exact: true }).waitFor();
      assert.equal((await tabState(page)).token, null);
    } else {
      await stop(child);
      trusted = randomBytes(32).toString("hex");
      fs.writeFileSync(path.join(folder, "key"), trusted, { mode: 0o600 });
      const restarted = await serve(folder, new URL(url).port);
      child = restarted.child;
      assert.equal(restarted.url, url);
      await page.reload();
      await button(page, "Sign in").waitFor();
      assert.equal((await tabState(page)).token, null);
      assert.equal((await fetch(url + "/api/fleet", { headers: auth(next) })).status, 401);
      assert.equal((await fetch(url + "/api/fleet", { headers: auth(key) })).status, 401);
    }
    assert.equal((await fetch(url + "/api/fleet", { headers: auth(trusted) })).status, 200);
    assert.deepEqual(errors, []);
    console.log(`PASS ${mode}: reload, isolated tab, logout during pending inventory, revocation, API key compatibility`);
  } finally { await context.close(); await stop(child); }
}

async function storageDisabled(browser) {
  const { child, url } = await serve(fixture("legacy"));
  const page = await browser.newPage();
  await page.addInitScript(() => Object.defineProperty(window, "sessionStorage", {
    get() { throw new DOMException("Fixture denies storage", "SecurityError"); },
  }));
  try {
    await page.goto(url);
    await signIn(page, "legacy", key);
    await inventory(page);
    await page.reload();
    await button(page, "Sign in").waitFor();
    console.log("PASS storage disabled: in-memory access works, reload requests sign-in");
  } finally { await page.close(); await stop(child); }
}

async function desktop(mode) {
  const folder = fixture(mode);
  const profile = fs.mkdtempSync(path.join(root, "desktop-"));
  const userAgent = "Mozilla/5.0 AppleWebKit/605.1.15 SoulsteadsDesktop/manager";
  const marker = { "X-Soulsteads-Desktop": "1", "User-Agent": userAgent };
  let { child, url } = await serve(folder);
  const port = new URL(url).port;
  let context;
  const errors = [];
  async function launch(native = true) {
    if (context) await context.close();
    context = await chromium.launchPersistentContext(profile, {
      executablePath: process.env.CHROMIUM, chromiumSandbox: true,
      userAgent: native ? userAgent : undefined,
    });
    context.setDefaultTimeout(6000);
    context.on("weberror", error => errors.push(error.error().message));
    const page = context.pages()[0];
    await page.goto(url);
    return page;
  }
  const setup = async () => {
    const response = await fetch(url + "/api/owner/setup", {
      method: "POST", headers: { ...auth(key), Origin: url, "Content-Type": "application/json" },
      body: JSON.stringify({ username: "owner", password }),
    });
    assert.equal(response.status, 200);
  };
  const form = async page => {
    await page.locator("#signin-submit:enabled").waitFor();
    assert(await page.locator("#shell").isHidden());
  };
  const emptyStorage = async page => {
    const state = await tabState(page);
    assert(state.token === null && !state.keys.length && !state.persistent && !state.cookies,
      "desktop sign-in must not store proof in web storage");
  };
  try {
    if (mode === "account") await setup();
    const credential = mode === "account" ? password : key;
    let page = await launch();
    const login = page.waitForResponse(r => r.url().endsWith("login"));
    await signIn(page, mode, credential);
    await inventory(page);
    const binding = (await (await login).json()).session;
    await emptyStorage(page);
    assert(/^desktop\.[a-f0-9]{64}$/.test(binding));
    const cookies = await context.cookies();
    assert.equal(cookies.length, 1);
    const cookie = cookies[0];
    assert(cookie.httpOnly && cookie.sameSite === "Strict" && cookie.path === "/api");
    assert.equal(cookie.name, "soulsteads-manager-desktop-" + port);
    assert(cookie.expires > Date.now() / 1000 && cookie.expires <= Date.now() / 1000 + 28801);
    assert(/^owner\.[a-f0-9]{64}$/.test(cookie.value) && !cookie.value.includes(key));
    const bound = { ...marker, Cookie: cookie.name + "=" + cookie.value, Authorization: "DesktopSession " + binding };
    const status = async headers => (await fetch(url + "/api/fleet", { headers })).status;
    assert.equal(await status(bound), 200);
    assert.equal(await status({ ...marker, Cookie: bound.Cookie }), 401);
    assert.equal(await status({ ...marker, Authorization: bound.Authorization }), 401);
    assert.equal(await status(auth(cookie.value)), 401);
    assert.equal(await status({ ...bound, Authorization: "DesktopSession desktop." + "0".repeat(64) }), 401);
    assert.equal((await fetch(url + "/api/owner/logout", { method: "POST", headers: bound })).status, 403);
    const bindingResponse = await fetch(url + "/api/owner", { headers: { ...marker, Cookie: bound.Cookie } });
    assert(!bindingResponse.headers.has("set-cookie"));
    const resumed = await bindingResponse.json();
    assert(resumed.desktop_binding === binding && !JSON.stringify(resumed).includes(cookie.value));
    if (mode === "account") {
      await button(page, "Vault").click();
      await page.getByLabel("Vault passphrase").fill("fixture vault " + randomBytes(18).toString("hex"));
      await button(page, "Create vault").click();
      await page.getByText("Vault created and unlocked.", { exact: true }).waitFor();
    }
    page = await launch();
    await inventory(page);
    await emptyStorage(page);
    assert.equal((await context.cookies())[0].expires, cookie.expires);
    if (mode === "account") {
      await button(page, "Vault").click();
      await page.getByRole("heading", { name: "Unlock the local vault", exact: true }).waitFor();
      // The inventory notice is intentionally hidden in these views.
      // Sign-out failures need an independent, reachable recovery action.
      for (const view of ["Vault", "Storage", "Containers"]) {
        if (view !== "Vault") await button(page, view).click();
        await page.route("**/api/owner/logout", route => route.fulfill({ status: 503 }), { times: 1 });
        await button(page, "Sign out").click();
        await page.getByText(/Could not confirm sign-out/).waitFor();
        await button(page, "Retry sign-out").waitFor();
        assert(await page.locator("#shell").isVisible());
        assert.equal(await status(bound), 200);
      }
      await page.route("**/api/owner", route => route.fulfill({ status: 503 }), { times: 1 });
      await page.reload();
      await button(page, "Try again").click();
      await inventory(page);
      await emptyStorage(page);
    }
    // Even a browser with the same cookie jar must not resume a desktop session.
    await form(await launch(false));
    page = await launch();
    await inventory(page);
    const stale = await context.newPage();
    await stale.goto(url);
    await inventory(stale);
    await page.route("**/api/owner/logout", route => route.abort(), { times: 1 });
    await button(page, "Sign out").click();
    await button(page, "Retry sign-out").waitFor();
    const logout = page.waitForResponse(r => r.url().endsWith("/api/owner/logout"));
    await button(page, "Retry sign-out").click();
    assert.equal((await logout).status(), 204);
    assert.equal(await status(bound), 401);
    assert.equal((await context.cookies()).length, 0);
    await signIn(page, mode, credential);
    await inventory(page);
    await stale.bringToFront();
    // Headless browsers can keep both pages visible throughout the test.
    await stale.evaluate(() => window.dispatchEvent(new Event("focus")));
    await form(stale);
    await stale.getByText("Your session ended. Sign in again.", { exact: true }).waitFor();
    page = await launch();
    await inventory(page);
    if (mode === "legacy") {
      await setup();
    } else {
      await stop(child);
      ({ child } = await serve(folder, port));
    }
    await form(await launch());
    assert.deepEqual(errors, []);
    console.log(`PASS desktop ${mode}: relaunch, browser isolation, Vault lock, logout, stale window, invalidation`);
  } finally { await context?.close(); await stop(child); }
}

async function desktopTimeouts(browser) {
  const folder = fixture("desktop-timeouts");
  const { child, url } = await serve(folder);
  const context = await browser.newContext({userAgent: "Mozilla/5.0 AppleWebKit/605.1.15 SoulsteadsDesktop/manager"});
  const page = await context.newPage();
  page.setDefaultTimeout(9000);
  const hang = async (pattern, predicate = () => true, forward = false) => {
    let started, release;
    const began = new Promise(resolve => { started = resolve; });
    const held = new Promise(resolve => { release = resolve; });
    const handler = async route => {
      if (!predicate(route.request())) return route.continue();
      if (forward) assert((await route.fetch()).ok());
      started(); await held;
      await route.abort().catch(() => {});
    };
    await page.route(pattern, handler);
    return { began, async end() { release(); await page.unroute(pattern, handler); } };
  };
  try {
    const setup = await fetch(url + "/api/owner/setup", {
      method:"POST", headers:{...auth(key), Origin:url, "Content-Type":"application/json"},
      body:JSON.stringify({username:"owner", password}),
    });
    assert.equal(setup.status, 200);
    await page.addInitScript(() => {
      const fetch = window.fetch.bind(window);
      window.fetch = (url, options) => {
        if (url === "/api/owner" && !window.heldOwnerStatus) {
          // Simulate a renderer transport that neither resolves nor rejects on abort.
          return new Promise(resolve => {
            window.heldOwnerStatus = {
              signal: options.signal,
              release: () => resolve(new Response(JSON.stringify({mode:"legacy"}))),
            };
          });
        }
        return fetch(url, options);
      };
    });
    const checking = page.getByText(/Checking (your )?sign-in…/);
    const checkPending = async () => {
      await page.locator("#signin").getByRole("status").getByText("Checking your sign-in…", {exact:true}).waitFor();
      assert.equal(await checking.count(), 1);
    };
    await page.goto(url);
    await checkPending();
    await button(page, "Try again").waitFor();
    await page.getByText("Check the Manager service and try again.", {exact:true}).waitFor();
    assert(await page.evaluate(() => window.heldOwnerStatus.signal.aborted));
    let resumeRetry;
    const retryHeld = new Promise(resolve => { resumeRetry = resolve; });
    await page.route("**/api/owner", async route => {
      await retryHeld;
      await route.continue();
    }, {times:1});
    await button(page, "Try again").click();
    await checkPending();
    await page.evaluate(async () => {
      window.heldOwnerStatus.release();
      await new Promise(resolve => setTimeout(resolve, 0));
    });
    await checkPending();
    assert(await button(page, "Sign in").isHidden());
    resumeRetry();
    await page.getByLabel("Username", {exact:true}).waitFor();
    let pending = await hang("**/api/owner/login");
    await signIn(page, "account", password); await pending.began;
    await page.getByText("Signing in…", {exact:true}).waitFor();
    await page.getByText("Could not confirm sign-in. Check the Manager service, then try again.", {exact:true}).waitFor();
    await pending.end();
    await page.route("**/api/owner/login", route => route.fulfill({status:503}), {times:1});
    const unavailable = page.waitForResponse(response => response.url().endsWith("/api/owner/login") && response.status() === 503);
    await signIn(page, "account", password); await unavailable;
    await page.getByText("Could not confirm sign-in. Check the Manager service, then try again.", {exact:true}).waitFor();
    await signIn(page, "account", password); await inventory(page);
    await button(page, "Vault").click();
    await page.getByLabel("Vault passphrase").fill("fixture vault " + randomBytes(18).toString("hex"));
    await button(page, "Create vault").click();
    await page.getByText("Vault created and unlocked.", {exact:true}).waitFor();
    // The lock may finish on the host even though its reply is lost. The
    // retry must accept the already-locked lease and still revoke the owner.
    pending = await hang("**/api/vault", request => request.method() === "POST" && request.postDataJSON()?.op === "lock", true);
    await button(page, "Sign out").click(); await pending.began;
    await page.locator('#signout-problem').getByText("Signing out…", {exact:true}).waitFor();
    await button(page, "Retry sign-out").waitFor();
    assert(await page.locator("#shell").isVisible());
    await pending.end();
    pending = await hang("**/api/owner/logout");
    await button(page, "Retry sign-out").click(); await pending.began;
    await page.locator('#signout-problem').getByText("Signing out…", {exact:true}).waitFor();
    await button(page, "Retry sign-out").waitFor();
    assert(await page.locator("#shell").isVisible());
    await pending.end();
    await button(page, "Retry sign-out").click();
    await button(page, "Sign in").waitFor();
    assert.equal((await context.cookies()).length, 0);
    console.log("PASS desktop timeouts: status, sign-in, Vault lock and sign-out recover without losing the binding");
  } finally { await context.close(); await stop(child); }
}

async function main() {
  const browser = await chromium.launch({ executablePath: process.env.CHROMIUM, chromiumSandbox: true });
  try {
    const selection = process.argv[2];
    if (!selection || selection === "legacy") await exercise(browser, "legacy");
    if (!selection || selection === "account") await exercise(browser, "account");
    if (!selection) await storageDisabled(browser);
    if (!selection || selection === "desktop") {
      await desktop("account");
      await desktop("legacy");
      await desktopTimeouts(browser);
    }
  } finally { await browser.close(); }
}
main().catch(error => { console.error(error); process.exitCode = 1; })
  .finally(() => fs.rmSync(root, { recursive: true, force: true }));
