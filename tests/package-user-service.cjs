// Only the fresh Manager unit already installed by the checked hosted fixture.
const assert = require("node:assert/strict");
const {execFileSync} = require("node:child_process");
const {randomBytes} = require("node:crypto");
const fs = require("node:fs");
const path = require("node:path");
const {pathToFileURL} = require("node:url");
const {chromium} = require("playwright");

const [root, url] = process.argv.slice(2);
let stage = "browser launch";
async function go() {
  assert.match(url, /^http:\/\/127\.0\.0\.1:[0-9]+$/);
  const browser = await chromium.launch({executablePath: process.env.CHROMIUM, chromiumSandbox: true});
  try {
    const page = await browser.newPage();
    page.setDefaultTimeout(8000);
    const launcher = path.join(root, "open-setup.html");
    const file = pathToFileURL(launcher).href;
    await page.route("**/*", route => {
      const request = route.request();
      if (new URL(request.url()).origin === url ||
          (request.url() === file && request.isNavigationRequest() && request.frame() === page.mainFrame()))
        return route.continue();
      return route.abort();
    });
    stage = "open private first-owner launcher";
    await page.goto(file);
    await page.getByRole("heading", {name:"Create your account", exact:true}).waitFor();
    assert.equal(page.url(), url + "/setup/open");
    assert.equal(await page.getByLabel("One-time enrollment code").count(), 0);
    assert.ok(!fs.existsSync(launcher));
    const password = "disposable owner " + randomBytes(16).toString("hex");
    stage = "register owner";
    await page.getByLabel("Username", {exact:true}).fill("owner");
    await page.getByLabel("Password", {exact:true}).fill(password);
    await page.getByRole("button", {name:"Create account", exact:true}).click();
    await page.getByRole("heading", {name:"Account created", exact:true}).waitFor();
    await page.getByRole("link", {name:"Sign in", exact:true}).click();
    await page.getByRole("heading", {name:"Sign in", exact:true}).waitFor();
    assert.equal(page.url(), url + "/");
    const record = fs.readFileSync(path.join(root, "owner-account.json"));
    assert.ok(JSON.parse(record).hash.startsWith("$argon2id$"));
    assert.ok(!record.includes(password));
    assert.ok(!fs.existsSync(path.join(root, "owner-enrollment.json")));
    async function signIn() {
      await page.getByLabel("Username", {exact:true}).fill("owner");
      await page.getByLabel("Password", {exact:true}).fill(password);
      const pending = page.waitForRequest(r => r.url() === url + "/api/fleet");
      await page.getByRole("button", {name:"Sign in",exact:true}).click();
      await page.getByRole("button", {name:"Sign out"}).waitFor();
      const header = (await pending).headers().authorization;
      assert.ok(header.startsWith("Bearer owner."));
      return header;
    }
    stage = "sign in";
    const header = await signIn();
    stage = "restart only fixture service";
    // Python preflight and copied binary/fragment checks have already passed.
    execFileSync("/usr/bin/systemctl", ["--user","restart","soulsteads-agent-manager.service"],
      {timeout:15000, stdio:"pipe"});
    stage = "wait for readiness after restart";
    let ready = false;
    for (let i = 0; i < 30 && !ready; i++) {
      try { ready = (await fetch(url + "/api/fleet", {signal: AbortSignal.timeout(1000)})).status === 401; }
      catch {}
      if (!ready) await new Promise(resolve => setTimeout(resolve, 500));
    }
    assert.ok(ready);
    stage = "verify old session revoked and owner preserved";
    assert.equal((await fetch(url + "/api/fleet", {headers:{authorization:header}})).status,401);
    assert.ok(fs.readFileSync(path.join(root,"owner-account.json")).equals(record));
    await page.reload();
    await page.getByRole("heading", {name:"Sign in", exact:true}).waitFor();
    const newHeader = await signIn();
    stage = "sign out";
    const logout = page.waitForResponse(r => r.url() === url + "/api/owner/logout");
    await page.getByRole("button", {name:"Sign out"}).click();
    assert.equal((await logout).status(),204);
    assert.equal((await fetch(url + "/api/fleet",{headers:{authorization:newHeader}})).status,401);
    console.log("PASS: real installed service private registration, sign-in, restart persistence and logout");
  } finally { await browser.close(); }
}
go().catch(() => {console.error("FAIL: packaged browser stage: " + stage);process.exitCode=1;});
