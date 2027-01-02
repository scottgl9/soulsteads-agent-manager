// Run only with the compiled test shim and a disposable initialized identity store.
const assert = require("node:assert/strict");
const { spawn, execFileSync } = require("node:child_process");
const { once } = require("node:events");
const { randomBytes, createHash } = require("node:crypto");
const http = require("node:http");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { chromium } = require("playwright");
const bin = path.resolve(process.argv[2]);
const profile = JSON.parse(fs.readFileSync(process.argv[3]));
const shim = fs.realpathSync(path.join(__dirname, "team-systemctl.py"));
assert.equal(execFileSync(bin, ["activation-fixture-path"], {encoding:"utf8"}).trim(), shim);
const root = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "team-browser-")));
const write = (name, data) => fs.writeFileSync(path.join(root, name), data, {mode:0o600});
const password = randomBytes(24).toString("hex");
const suffix = randomBytes(6).toString("hex");
const scope = "local/unit-" + suffix;
const cli = (...args) => execFileSync(bin, ["team",root,...args], {input:password,encoding:"utf8"});
async function run() {
  write("key",randomBytes(32).toString("hex"));
  write("fleet.toml","[[machine]]\nid='local'\nlocal='" + root + "/node.toml'\n");
  write("node.toml","id='local'\n[[resource]]\nid='unit-" + suffix +
    "'\nkind='workboard'\nunit='team-test.service'\ncontrol=true\n");
  write("team-access.json", JSON.stringify({...profile, applications:[]}));
  execFileSync(bin, ["account-setup-stdin",root], {input:JSON.stringify({username:"owner",password})});
  for (const role of ["operator","viewer","auditor"]) cli("create", role+suffix, "--password-stdin");
  const server = spawn(bin, ["serve",root,"--port","0"], {
    stdio:["ignore","pipe","inherit"], env:{...process.env,TEAM_TEST_HOME:root},
  });
  let browser;
  try {
    const [line] = await once(server.stdout,"data");
    const origin = line.toString().trim();
    browser = await chromium.launch({executablePath:process.env.CHROMIUM,chromiumSandbox:true});
    const page = await browser.newPage();
    page.setDefaultTimeout(15000);
    const failures = [];
    page.on("pageerror", e => failures.push(e.message));
    page.on("dialog", d => d.accept());
    const button = name => page.getByRole("button",{name,exact:true});
    const field = name => page.getByLabel(name,{exact:true});
    const login = async name => {
      await field("Username").fill(name);
      await field("Password").fill(password);
      await button("Sign in").click();
    };
    await page.goto(origin);
    await page.getByText("Team sign-in",{exact:true}).waitFor();
    await login("owner");
    await button("Settings").click();
    for (const role of ["operator","viewer","auditor"]) {
      await field("Team account").selectOption({label:role+suffix});
      await field("Team ID").fill("test");
      await field("Resource or application").selectOption(scope);
      await field("Role").selectOption(role);
      await button("Assign role").click();
      await page.getByText(role + suffix + " · test · " + scope + " · " + role, {exact:true}).waitFor();
    }
    const viewer = "viewer" + suffix;
    const label = viewer + " · test · " + scope + " · ";
    const assignment = page.locator(".team-assignments .row").filter({hasText:label});
    const changeRole = assignment.getByRole("button", {name:"Change role"});
    assert(await changeRole.isDisabled());
    await assignment.getByRole("combobox").selectOption("auditor");
    await changeRole.click();
    await page.getByText(label + "auditor", {exact:true}).waitFor();
    const access = JSON.parse(cli("access"));
    const user = access.accounts.find(a => a.username === viewer);
    const updated = access.bindings.find(g => g.account === user.id && g.scope === scope);
    assert.equal(updated.role, "auditor");
    cli("set-role", updated.id, "viewer");
    await button("Refresh access").click();
    await page.getByText(label + "viewer", {exact:true}).waitFor();
    console.log("PASS owner role change and CLI replacement visible after refresh");
    await page.goto(origin + "/team");
    await login("viewer" + suffix);
    await button("Check status").click();
    await page.getByText(/Service inactive/).waitFor();
    assert.equal(await button("Start").count(),0);
    await button("Sign out").click();
    await login("operator" + suffix);
    for (const action of ["Start","Restart","Stop"]) {
      await button("Check status").click();
      await button(action).click();
      await page.getByText(/Action verified/).waitFor();
    }
    assert.equal(fs.readFileSync(path.join(root,"actions"),"utf8"), "start\nrestart\nstop\n");
    await button("Sign out").click();
    await page.setViewportSize({width:375,height:740});
    await login("auditor"+suffix);
    await button("View activity").click();
    await page.getByText(/restart · verified/).waitFor();
    assert(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth));
    await button("Sign out").click();
    assert.deepEqual(failures,[]);
    console.log("PASS owner assignments, viewer isolation, simulated service actions, scoped mobile audit and logout");
    const stopped = once(server, "exit");
    server.kill();
    await stopped;
    await productSignIn(browser, new URL(origin).port);
  } finally {
    await browser?.close();
    if (!server.killed) server.kill();
  }
}

// Model the TLS proxy and two confidential products entirely inside the test.
// Only the loopback Manager listener receives traffic.
async function productSignIn(browser, port) {
  const manager = "https://manager.example.test";
  const username = "member" + suffix;
  const sha256 = value => createHash("sha256").update(value);
  const apps = ["board", "chat"].map(name => ({
    client_id: name + suffix,
    client_secret: randomBytes(32).toString("base64url"),
    redirect_uri: "https://" + name + ".example.test/callback",
  }));
  const applications = apps.map(({client_id, client_secret, redirect_uri}) =>
    ({client_id, redirect_uri, secret_sha256:sha256(client_secret).digest("hex")}));
  write("team-access.json", JSON.stringify({...profile, applications}));
  cli("create", username, "--password-stdin");
  const account = JSON.parse(cli("access")).accounts.find(a => a.username === username);
  for (const app of apps) cli("grant", account.id, "test", "member", "app:" + app.client_id);
  const server = spawn(bin, ["serve", root, "--port", port], {
    stdio:["ignore","pipe","inherit"], env:{...process.env, SOULSTEADS_MANAGER_HTTPS_ORIGIN:manager},
  });
  function request(path, method, headers, data) {
    return new Promise((resolve, reject) => {
      const req = http.request({host:"127.0.0.1", port, path, method,
        headers:{...headers, host:new URL(manager).host}}, res => {
        const chunks = [];
        res.on("data", chunk => chunks.push(chunk));
        res.on("end", () => resolve({status:res.statusCode, headers:res.headers, body:Buffer.concat(chunks)}));
        res.on("error", reject);
      });
      req.on("error", reject);
      req.end(data);
    });
  }
  async function product(app, endpoint, fields) {
    const {client_id, client_secret} = app;
    const reply = await request("/api/identity/" + endpoint, "POST",
      {"content-type":"application/x-www-form-urlencoded"},
      new URLSearchParams({client_id, client_secret, ...fields}).toString());
    assert.equal(reply.status, 200);
    return JSON.parse(reply.body);
  }
  try {
    await once(server.stdout, "data");
    const page = await browser.newPage();
    page.setDefaultTimeout(15000);
    await page.route("**/*", async route => {
      const req = route.request();
      const url = new URL(req.url());
      if (url.origin === manager) {
        const reply = await request(url.pathname + url.search, req.method(), await req.allHeaders(), req.postDataBuffer());
        if (reply.headers["set-cookie"]) reply.headers["set-cookie"] = reply.headers["set-cookie"][0];
        delete reply.headers["transfer-encoding"];
        return route.fulfill(reply);
      }
      if (apps.some(app => app.redirect_uri === url.origin + url.pathname)) {
        return route.fulfill({body:"Test product", contentType:"text/html"});
      }
      return route.abort();
    });
    const tokens = [];
    for (const app of apps) {
      const {client_id, redirect_uri} = app;
      const state = randomBytes(32).toString("base64url");
      const code_verifier = randomBytes(32).toString("base64url");
      const params = new URLSearchParams({client_id, redirect_uri, state, response_type:"code",
        code_challenge:sha256(code_verifier).digest("base64url"), code_challenge_method:"S256"});
      await page.goto(manager + "/team?" + params);
      if (!tokens.length) {
        await page.getByLabel("Username").fill(username);
        await page.getByLabel("Password").fill(password);
        await page.getByRole("button", {name:"Sign in",exact:true}).click();
      }
      await page.getByRole("button", {name:"Continue to " + new URL(redirect_uri).origin}).click();
      await page.waitForURL(redirect_uri + "**");
      const callback = new URL(page.url()).searchParams;
      assert.equal(callback.get("state"), state);
      const {access_token:token} = await product(app, "token", {
        code:callback.get("code"), grant_type:"authorization_code", redirect_uri, code_verifier,
      });
      const subject = await product(app, "introspect", {token});
      assert.equal(subject.sub, account.id);
      assert.equal(subject.aud, client_id);
      tokens.push({app, token});
    }
    assert.equal((await product(apps[1], "introspect", {token:tokens[0].token})).active, false);
    await page.goto(manager + "/team");
    await page.getByRole("button", {name:"Sign out"}).click();
    await page.locator("#submit:enabled").waitFor();
    for (const {app, token} of tokens) assert.equal((await product(app, "introspect", {token})).active, false);
    console.log("PASS one browser login, two product approvals, distinct audiences and shared logout");
  } finally {
    server.kill();
  }
}
run().catch(error=>{console.error(error);process.exitCode=1;}).finally(()=>fs.rmSync(root,{recursive:true,force:true}));
