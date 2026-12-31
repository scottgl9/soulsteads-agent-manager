// Exercises a private Manager with a simulated tailscaled Unix socket.
// No system service manager, device login or external network required.
const assert = require("node:assert/strict");
const { execFile, spawn } = require("node:child_process");
const { randomBytes } = require("node:crypto");
const { once } = require("node:events");
const fs = require("node:fs");
const http = require("node:http");
const { tmpdir } = require("node:os");
const { join, resolve } = require("node:path");
const { promisify } = require("node:util");
const { chromium } = require("playwright");

async function main() {
  const bin = resolve(process.env.MANAGER_BIN || "target/debug/soulsteads-agent-manager");
  const home = fs.realpathSync(fs.mkdtempSync(join(tmpdir(), "manager-net-")));
  const root = join(home, ".soulsteads/manager");
  const socket = join(home, "ts.sock");
  const env = {...process.env, HOME:home, SOULSTEADS_TAILSCALE_SOCKET:socket};
  delete env.SOULSTEADS_MANAGER_HTTPS_ORIGIN;
  const run = async (exe, args) => (await promisify(execFile)(exe, args, {env})).stdout;
  const cli = async (...args) => JSON.parse(await run(bin, ["tailnet", root, ...args]));
  const install = (...args) => run("bash", ["install.sh", "--prepare", "--binary", bin, ...args]);
  const password = randomBytes(32).toString("base64url");
  const account = {username:"owner",password};
  const cloud = "https://controlplane.tailscale.com";
  const headscale = "https://headscale.example.test";
  const prefs = {ControlURL:cloud, Config:{PrivateNodeKey:"private-fixture"}, Persist:{fixture:true}};
  const device = {ID:"node1",HostName:"original",DNSName:"original.test.",TailscaleIPs:["100.64.0.2"]};
  const peer = {HostName:"workboard",DNSName:"workboard.test.",Online:true,TailscaleIPs:["100.64.0.1"]};
  const status = {BackendState:"NeedsLogin",Self:device,Peer:{p:peer},AuthURL:""};
  const local = http.createServer(async (req,res) => {
    const chunks = [];
    for await (const chunk of req) chunks.push(chunk);
    const args = chunks.length ? JSON.parse(Buffer.concat(chunks)) : {};
    const path = req.url.split("?")[0].replace(/^\/localapi\/v0\//,"");
    let result = {};
    switch (req.method+" "+path) {
      case "GET prefs": result = prefs; break;
      case "GET status": result = status; break;
      case "POST start":
        assert(!JSON.stringify(args).includes("private-fixture"));
        assert(!args.UpdatePrefs.Persist);
        assert(!args.AuthKey);
        Object.assign(prefs, args.UpdatePrefs);
        break;
      case "POST login-interactive":
        status.AuthURL = (prefs.ControlURL === cloud ? "https://login.tailscale.com" : prefs.ControlURL) + "/register/fixture";
        break;
      case "PATCH prefs":
        if (args.HostnameSet) device.HostName = args.Hostname;
        if (args.WantRunningSet) status.BackendState = args.WantRunning ? "Running" : "Stopped";
        break;
      case "POST logout": status.BackendState = "NeedsLogin"; status.AuthURL = ""; break;
      default: res.statusCode = 404;
    }
    res.end(JSON.stringify(result));
  });
  let manager, browser;
  try {
    await assert.rejects(install("--tailnet-hostname", "auto"));
    await assert.rejects(install("--bind-tailnet"));
    assert(!fs.existsSync(root));
    local.listen(socket);
    await once(local,"listening");
    await assert.rejects(install("--bind-tailnet", "--tailnet-hostname", "invalid.name"));
    await install("--bind-tailnet");
    const initial = await cli("status");
    assert.equal(initial.binding,"pending");
    assert.match(initial.hostname,/^soulsteads-manager-[0-9a-f]{12}$/);
    assert.equal(device.HostName,"original");
    assert.equal(fs.statSync(join(root,"tailnet.json")).mode & 0o777,0o600);
    await install("--reuse-state");
    assert.equal((await cli("status")).hostname, initial.hostname);
    await assert.rejects(cli("join","--login-server","http://insecure.invalid"));
    await cli("join");
    assert.equal(prefs.ControlURL,cloud);
    assert.equal(prefs.Hostname,initial.hostname);
    assert.equal((await cli("status")).authorization,null);
    status.AuthURL = "";
    const owner = spawn(bin,["account-setup-stdin",root],{env,stdio:["pipe","ignore","inherit"]});
    owner.stdin.end(JSON.stringify(account));
    assert.equal((await once(owner,"exit"))[0],0);
    manager = spawn(bin,["serve",root,"--port","0"],{env,stdio:["ignore","pipe","inherit"]});
    const origin = await Promise.race([once(manager.stdout,"data").then(([b]) => b.toString().trim()),
      once(manager,"exit").then(() => {throw Error("Manager exited");})]);
    const api = body => fetch(origin+"/api/tailnet",{method:"POST",headers:{"Content-Type":"application/json",Origin:origin},body:JSON.stringify(body)});
    assert.equal((await api({op:"join"})).status,401);
    browser = await chromium.launch({executablePath:process.env.CHROMIUM,chromiumSandbox:true});
    const page = await browser.newPage({viewport:{width:390,height:850}});
    page.setDefaultTimeout(15000);
    const errors = [];
    page.on("pageerror",e => errors.push(e.name));
    page.on("dialog",d => d.accept());
    const button = name => page.getByRole("button",{name,exact:true});
    await page.goto(origin+"/?view=machines");
    await page.getByLabel("Username",{exact:true}).fill(account.username);
    await page.getByLabel("Password",{exact:true}).fill(password);
    await button("Sign in").click();
    await button("Tailnet").click();
    const panel = page.locator("#tailnet");
    await panel.getByLabel("Provider").selectOption("Headscale");
    await panel.getByLabel("Headscale HTTPS origin").fill(headscale);
    assert.equal(await panel.getByLabel("Device hostname").inputValue(), initial.hostname);
    await panel.getByLabel("Device hostname").fill("manager-test");
    await button("Join network").click();
    await panel.getByText("Approve this device",{exact:false}).waitFor();
    assert.equal(prefs.ControlURL,headscale);
    assert.equal(prefs.Hostname,"manager-test");
    assert.equal((await cli("status")).authorization,null);
    assert(!fs.readFileSync(join(root,"tailnet.json"),"utf8").includes("/register/"));
    status.AuthURL = "";
    status.BackendState = "Running";
    device.HostName = prefs.Hostname;
    device.DNSName = "original.test.";
    await panel.getByText("Device hostname · manager-test",{exact:true}).waitFor();
    await panel.getByText("original.test",{exact:true}).waitFor();
    await panel.getByText(/Headscale assigned a different DNS name/).waitFor();
    device.DNSName = "manager-test.test.";
    await panel.getByRole("button",{name:"Refresh",exact:true}).click();
    await panel.getByText("manager-test.test",{exact:true}).waitFor();
    assert.equal(await panel.getByText(/assigned a different DNS name/).count(),0);
    await button("Use for SSH").click();
    const enrollment = page.locator("#machine-enrollment");
    assert.equal(await enrollment.locator("[name=host]").inputValue(),peer.TailscaleIPs[0]);
    assert.equal(await enrollment.locator("[name=id]").inputValue(),peer.HostName);
    assert.equal(await enrollment.locator("[name=hostKey]").inputValue(),"");
    assert.equal(await enrollment.locator("[name=confirmed]").isChecked(),false);
    await page.keyboard.press("Escape");
    await page.waitForFunction(() => !document.querySelector("#machine-enrollment"));
    await page.waitForTimeout(4200);
    assert.equal((await cli("status")).binding,"configured");
    await assert.rejects(cli("rename","WORKBOARD"));
    await cli("rename","auto");
    assert.equal(device.HostName,initial.hostname);
    await cli("disconnect");
    assert.equal((await cli("status")).binding,"paused");
    await cli("connect");
    assert.equal((await cli("status")).binding,"configured");
    device.ID="different-node";
    assert.equal((await cli("status")).binding,"paused");
    device.ID="node1";
    await cli("logout");
    assert.equal((await cli("status")).binding,"off");
    assert.deepEqual(errors,[]);
    console.log("PASS install, Tailscale and Headscale registration, DNS, owner controls, SSH handoff and profile changes");
  } finally {
    if (browser) await browser.close();
    if (manager && manager.exitCode === null) {
      const done = once(manager,"exit");
      manager.kill();
      await done;
    }
    local.close();
    fs.rmSync(home,{recursive:true,force:true});
  }
}
main().catch(error => { console.error(error.message); process.exitCode=1; });
