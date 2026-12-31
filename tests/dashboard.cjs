const assert = require("node:assert/strict");
const { spawn, execFileSync } = require("node:child_process");
const { randomBytes, createHash } = require("node:crypto");
const { once } = require("node:events");
const fs = require("node:fs");
const { createServer } = require("node:http");
const os = require("node:os");
const path = require("node:path");
const { createInterface } = require("node:readline");
const { test } = require("node:test");
const playwright = require("playwright");

async function consoleUrl(manager) {
  const lines = createInterface({ input: manager.stdout });
  try {
    const [url] = await once(lines, "line", {
      signal: AbortSignal.timeout(5000),
    });
    assert.match(url, /^http:\/\/127\.0\.0\.1:\d+$/);
    return url;
  } finally {
    lines.close();
  }
}

const {MANAGER_BIN, MESSAGING_BIN, WORKBOARD_BIN, HARNESS_BIN, ACP_BIN} = process.env;
const messagingFixture = Boolean(MESSAGING_BIN && ACP_BIN);
assert.equal(Boolean(MESSAGING_BIN), Boolean(ACP_BIN), "Provide both Messaging and its ACP fixture, or neither");
if (process.env.MANAGER_REQUIRE_MESSAGING_DASHBOARD === "1") {
  assert(messagingFixture, "The required Messaging dashboard fixture must not be skipped");
}
const wait = ms => new Promise(resolve => setTimeout(resolve, ms));
async function port() {
  const server = createServer().listen(0, "127.0.0.1");
  await once(server, "listening");
  const value = server.address().port;
  await new Promise(resolve => server.close(resolve));
  return value;
}

test("dashboard keeps source grants, layouts and private panels separate", async t => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "sam-widgets-"));
  const file = name => path.join(root, name);
  const write = (name, content) => fs.writeFileSync(file(name), content, {mode:0o600});
  const env = {HOME:root, PATH:"/usr/bin:/bin", TOKIO_WORKER_THREADS:"2"};
  const children = [];
  function run(bin, args, extra = {}) {
    const child = spawn(bin, args, {cwd:root, env:{...env,...extra}, stdio:["ignore","pipe","inherit"]});
    children.push(child);
    return child;
  }
  let browser, frames = 0, searches = 0, lists = 0, reject = false, idle = true;
  const server = createServer(async (req,res) => {
    let body = "";
    for await (const chunk of req) body += chunk;
    const json = body && JSON.parse(body);
    res.setHeader("content-type","application/json");
    if (req.url === "/v1/chat/completions") {
      res.end(JSON.stringify({choices:[{index:0,message:{role:"assistant",content:"Done"},finish_reason:"stop"}],
        usage:{prompt_tokens:12,completion_tokens:2,total_tokens:14}}));
    } else if (req.url === "/api" && json.op === "frame") {
      frames++;
      if (idle) return res.end(JSON.stringify({png:null}));
      if (reject) res.writeHead(403);
      res.end(JSON.stringify({tab:"Example tab",png:"iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII="}));
    } else if (req.url === "/v1/default/banks/team/memories/recall") {
      searches++;
      res.end(JSON.stringify({results:[{text:"Private memory",type:"fact",document_id:"notes"}]}));
    } else if (req.url === "/v1/default/banks/team/memories/list?limit=10&state=valid") {
      lists++;
      res.end(JSON.stringify({items:[{text:"Team update", fact_type:"world", document_id:"team-notes"}]}));
    } else if (req.url === "/v1/default/banks/team/stats") {
      res.end(JSON.stringify({bank_id:"team",total_documents:2,pending_operations:1,failed_operations:0}));
    } else if (req.url === "/status") {
      res.end(JSON.stringify({requests_total:42,routes:{fast:{state:"ready",last_probe:{latency_ms:31}}}}));
    } else if (req.url === "/v1/console/inventory") {
      res.end(JSON.stringify({approvals:[-3,120].map(ttl => ({
        route:ttl < 0 ? "Expired review" : "Review export",agent:"atlas",expires_in_seconds:ttl,approved:false,stale_policy:false
      }))}));
    } else if (req.url === "/api" && json.method === "runs") {
      res.end(JSON.stringify({result:{runs:[{run_id:"run-1",work_id:"deploy",status:"failed",failure:{step:"compile"}},
        {run_id:"run-2",work_id:"deploy",status:"PENDING"}]}}));
    } else if (req.url === "/api" && json.method === "approvals") {
      res.end(JSON.stringify({result:{approvals:[{run_id:"run-2",state:"pending",actionable:true,
        title:"Review staging rollout",expires_ms:Date.now()+120000}]}}));
    } else if (req.url === "/api" && json.method === "inspect" && json.params.run_id === "run-1") {
      res.end(JSON.stringify({result:{run_id:"run-1",work_id:"deploy",steps:[{function_name:"build binary",error:"redacted"}],
        output:{artifacts:[{name:"build.log"}]}}}));
    } else if (req.url === "/api" && json.method === "schedules") {
      res.end(JSON.stringify({result:[{context:{work_id:"deploy"},schedule_name:"nightly",status:"ACTIVE"}]}));
    } else res.writeHead(404).end();
  }).listen(0,"127.0.0.1");
  await once(server,"listening");
  t.after(async () => {
    await browser?.close();
    for (const c of children.reverse()) if (c.exitCode === null && !c.signalCode) {
      c.kill();
      await once(c,"exit").catch(() => {});
    }
    server.close();
    fs.rmSync(root,{recursive:true,force:true});
  });
  const key = randomBytes(32).toString("hex");
  fs.mkdirSync(file("manager"),{mode:0o700});
  write("manager/key",key);
  const origin = "http://127.0.0.1:" + server.address().port;
  const sources = [];
  const credentials = {FIXTURE:key};
  const add = (kind, cfg = {}) => sources.push({id:kind,node:"east",resource:kind,agent:"atlas",kind,...cfg});
  for (const kind of ["computer","gateway","router","forge","hindsight"])
    add(kind, {origin,credential_env:"FIXTURE",...(kind === "hindsight" ? {bank:"team",browse:true,scope:"Team only"} : {})});
  const event = {title:"Session resumed",id:"same",at:Date.now(),session:"session-1"};
  write("report.json",JSON.stringify({version:1,agent:"external",observed:Date.now(),
    items:[{title:"Independent session",state:"running"}],events:[event,event]}));
  add("report",{resource:"hermes",target:"external",path:file("report.json"),view:"sessions"});
  const request_id = randomBytes(16).toString("hex");
  write("audit.jsonl",JSON.stringify({timestamp:"2025-01-01T00:00:00Z",
    span:{request_id,endpoint:"chat"},fields:{message:"request body completed",class:"batch",total_tokens:11}}));
  write("charges.jsonl",JSON.stringify({agent:"atlas",request_id,cost_microusd:3500}));
  execFileSync("/usr/bin/python3",["-B",path.resolve(__dirname,"../scripts/widgets/billing_report.py"),
    "atlas",file("spend.json"),"--audit",file("audit.jsonl"),"--receipts",file("charges.jsonl"),
    "--since","2025-01-01T00:00:00Z","--until","2025-01-02T00:00:00Z","--class","batch"],{cwd:root,env});
  add("report",{id:"spend",resource:"router",path:file("spend.json"),view:"billing"});
  if (process.env.WIDGET_CGROUP) {
    execFileSync("/usr/bin/python3",["-B",path.resolve(__dirname,"../scripts/widgets/resource_report.py"),
      "atlas",file("usage.json"),"service="+process.env.WIDGET_CGROUP,"--once","--interval","1"],{cwd:root,env});
    add("report",{id:"usage",resource:"hermes",path:file("usage.json"),view:"performance"});
  }
  if (process.env.HERMES_PYTHON) {
    const home = file("profile");
    fs.mkdirSync(home,{mode:0o700});
    const python = process.env.HERMES_PYTHON;
    execFileSync(python, ["-I","-B","-c",`
from persistence_assembly import open_persistence, profile_scope
from persistence.conversation.sessions import NewSession
with open_persistence(profile_scope(), eager=True) as db:
    db.sessions.create(NewSession(session_id="hermes-001", source="cli", model="Hermes demo",
                                  system_prompt="Private instructions"))
`], {cwd:root,env:{...env,HERMES_HOME:home}});
    execFileSync(python, ["-I","-B",path.resolve(__dirname,"../scripts/widgets/hermes_report.py"),
      home,"atlas",file("hermes.json")],{cwd:root,env});
    add("report",{id:"runtime",resource:"runtime",path:file("hermes.json"),view:"sessions"});
  }
  if (messagingFixture) {
    const chat = "http://127.0.0.1:" + await port();
    for (const dir of ["work","state","state/build"]) fs.mkdirSync(file(dir),{mode:0o700});
    write("messaging.json",JSON.stringify({stateDir:file("state"),
      agents:[{id:"build",config:{rateLimitSeconds:0,acp:{command:ACP_BIN,args:["--echo-prompt"]}}}],
      privateWorkspace:{directory:file("work"),owner:"fixture",origin:chat,browserLogin:true,agents:["build"]}}));
    credentials.CHAT = execFileSync(MESSAGING_BIN,["workspace","issue-key","--directory",file("work")],{env,cwd:root,encoding:"utf8"}).trim();
    run(MESSAGING_BIN,["--serve","--config",file("messaging.json")]);
    add("messaging",{target:"build",send:true,origin:chat,credential_env:"CHAT"});
    add("messaging",{id:"delivery",view:"delivery",target:"build",origin:chat,credential_env:"CHAT"});
  }
  if (WORKBOARD_BIN) {
    const board = "127.0.0.1:" + await port();
    fs.mkdirSync(file("board"),{mode:0o700});
    const extra = {WORKBOARD_DB:file("board/board.db"),WORKBOARD_ACTOR:"coordinator"};
    const operation = data => execFileSync(WORKBOARD_BIN,["run",JSON.stringify(data)],{cwd:root,env:{...env,...extra}});
    for (const id of ["coordinator","atlas"]) operation({op:"agent_register",id,name:id});
    operation({op:"project_create",key:"AG",name:"Dashboard"});
    operation({op:"issue_create",project:"AG",kind:"story",title:"Test board task",acceptance_criteria:["Pass"]});
    operation({op:"issue_transition",key:"AG-1",state:"ready",expected_revision:1});
    extra.WORKBOARD_ACTOR = "atlas";
    operation({op:"issue_claim",project:"AG",lease_seconds:900});
    credentials.VIEWER = "wbv_" + randomBytes(32).toString("hex");
    run(WORKBOARD_BIN,["web","--listen",board],{...extra,
      WORKBOARD_DASHBOARD_VIEWER_KEY_SHA256:createHash("sha256").update(credentials.VIEWER).digest("hex")});
    add("workboard",{project:"AG",origin:"http://" + board,credential_env:"VIEWER"});
  }
  if (HARNESS_BIN) {
    fs.mkdirSync(file("project"));
    write("agent.toml",'[agent]\nid="atlas"\n[provider]\nmodel="fixture"\nbase_url="'+origin+'/v1"\n[grants]\nworkspace="'+file("project")+'"\n');
    const child = run(HARNESS_BIN,["--home",file("home"),"--config",file("agent.toml"),"run","Test"]);
    assert.equal((await once(child,"exit"))[0],0);
    add("harness",{home:file("home"),config:file("agent.toml"),binary:HARNESS_BIN});
  }
  write("suite.json", JSON.stringify({channels:{messaging:{repo:"soulsteads-agent-messaging"}},
    releases:[{selector:"messaging",tag:"v0.7.0"}]}));
  sources.push({id:"suite",node:"east",resource:"manager",kind:"manager",path:file("suite.json")});
  const policy = (id,resources) => {
    write(id+".toml",'id="'+id+'"\n'+resources.map(kind =>
      '[[resource]]\nid="'+kind+'"\nkind="'+kind+'"\nport='+server.address().port+(kind === "manager" ? "\n" : '\nagents=["atlas","scout"]\n')).join(""));
  };
  policy("east",[...new Set(sources.map(s => s.resource))]);
  policy("west",["router"]);
  write("manager/fleet.toml",["east","west","missing"].map(id =>
    '[[machine]]\nid="'+id+'"\ngroup="Lab"\nlocal="'+file(id+".toml")+'"\n').join("") +
    sources.filter(s => ["workboard","messaging","computer","forge"].includes(s.id)).map(s =>
      '[[app]]\nnode="east"\nresource="'+s.resource+'"\nname="'+s.kind+'"\nurl="'+s.origin+'/"\n'+
      (s.kind==="messaging"?'chat_agents={atlas="build"}\n':"")).join(""));
  write("widgets.json",JSON.stringify({version:1,sources}));
  run("/usr/bin/python3",["-B",path.resolve(__dirname,"../scripts/widgets/serve.py"),file("manager"),file("widgets.json")],credentials);
  const url = await consoleUrl(run(MANAGER_BIN,["serve",file("manager"),"--port","0"]));
  browser = await playwright.chromium.launch({executablePath:process.env.CHROMIUM,chromiumSandbox:true,env});
  const page = await browser.newPage();
  page.setDefaultTimeout(15000);
  const errors = [];
  page.on("pageerror",err => { errors.push(err.message); console.error(err.message); });
  const click = name => page.getByRole("button",{name,exact:true}).click();
  const see = str => page.locator(".widgets").getByText(str,{exact:false}).first().waitFor();
  const addWidget = async id => {
    await page.getByLabel("Widget type").selectOption(id);
    await click("Add widget");
  };
  async function holdFleet(check, map = fleet => fleet) {
    let release, seen, deadline;
    const pending = new Promise(resolve => { release = resolve; });
    const intercepted = new Promise((resolve, reject) => {
      seen = resolve;
      deadline = setTimeout(() => reject(Error("Fleet refresh was not intercepted")), 15000);
    });
    await page.route("**/api/fleet", async route => {
      const response = await route.fetch();
      const fleet = await response.json();
      clearTimeout(deadline);
      seen();
      await pending;
      await route.fulfill({response, json:map(fleet)});
    }, {times:1});
    try {
      await page.locator("#refresh").click();
      await intercepted;
      await see("Actions paused.");
      await check();
    } finally {
      clearTimeout(deadline);
      release();
    }
  }
  async function login() {
    await page.goto(url);
    await page.getByLabel("Access key").fill(key);
    await click("Sign in");
    await click("Dashboard");
  }
  const unauthorized = await page.request.post(url + "/api/widgets", {
    headers:{Origin:url}, data:{op:"manifest"}
  });
  assert.equal(unauthorized.status(),401);
  await login();
  const scope = page.getByLabel("Dashboard scope");
  await scope.selectOption("agent:atlas");
  await see("Independent session");
  // A browser cannot select an endpoint or change the operation vocabulary.
  const malformed = await page.request.post(url + "/api/widgets", {
    headers:{Origin:url,Authorization:"Bearer "+key}, data:{op:"control",url:"https://example.invalid"}
  });
  assert.equal(malformed.status(),422);
  await see("Review export");
  assert.equal(await page.getByText("Expired review").count(),0);
  await see("Session resumed");
  assert.equal(await page.getByText(/Session resumed/).count(),1);
  await see("Current links unknown");
  await see("Review staging rollout");
  if (process.env.HERMES_PYTHON) {
    await see("Hermes demo");
    assert.equal(await page.getByText("Private instructions").count(),0);
  }
  if (HARNESS_BIN) await see("7d runs");
  if (WORKBOARD_BIN) {
    await see("Test board task");
    assert.match(await page.getByRole("link",{name:/Open AG-1/}).getAttribute("href"),/project=AG&issue=AG-1/);
  }
  if (messagingFixture) {
    await click("Open conversation");
    const prompt = page.getByLabel("Message",{exact:true});
    await prompt.fill("Hello from Manager");
    await click("Send");
    await page.waitForFunction(() => document.querySelector(".widget-turn p:last-child")?.textContent.includes("Hello from Manager"));
    assert.equal(await prompt.inputValue(),"");
    await addWidget("delivery");
    const delivery = page.getByRole("region",{name:"Channel delivery"});
    await delivery.getByText(/1 completed · 0 running/).waitFor();
    await delivery.getByText("Load session",{exact:true}).waitFor();
    assert.equal(await delivery.getByText("Hello from Manager").count(),0);
    const send = page.getByRole("button",{name:"Send",exact:true});
    let pausedSends = 0;
    const observeSend = request => {
      if (new URL(request.url()).pathname === "/api/widgets" &&
          request.method() === "POST" && request.postDataJSON().op === "send") pausedSends++;
    };
    page.on("request", observeSend);
    try {
      await prompt.fill("Unsent during refresh");
      await holdFleet(async () => {
        assert(await send.isDisabled());
        await send.dispatchEvent("click");
        assert.equal(await prompt.inputValue(),"Unsent during refresh");
        assert.equal(pausedSends,0);
      });
      await see("Inventory checked. Check the conversation before sending.");
      assert(await send.isDisabled());
      await click("Check conversation");
      await page.waitForFunction(() => {
        const button = [...document.querySelectorAll(".widget button")].find(b => b.textContent === "Send");
        return button && !button.disabled;
      });
      assert.equal(await prompt.inputValue(),"Unsent during refresh");
      await holdFleet(async () => {
        assert(await send.isDisabled());
        await send.dispatchEvent("click");
        assert.equal(pausedSends,0);
      }, fleet => fleet.map(machine => machine.id === "east"
        ? {...machine, online:false, resources:[]} : machine));
      await see("Source disconnected.");
      assert(await send.isDisabled());
      assert.equal(await prompt.inputValue(),"Unsent during refresh");
      assert.equal(await page.locator(".widget-turn").count(),0);
      assert.equal(pausedSends,0);
      await click("Close");
      await page.locator("#refresh").click();
      await click("Open conversation");
      await page.waitForFunction(() => document.querySelectorAll(".widget-turn").length === 1);
      assert.equal(pausedSends,0);
    } finally {
      page.off("request", observeSend);
    }
    // Admit a second turn at the real service, then drop its HTTP acknowledgement.
    let sends = 0;
    await page.route("**/api/widgets", async route => {
      if (route.request().postDataJSON().op !== "send") return route.continue();
      sends++;
      await route.fetch();
      await route.abort();
    });
    await prompt.fill("Unconfirmed draft");
    await click("Send");
    await see("Send unconfirmed");
    assert.equal(await prompt.inputValue(),"Unconfirmed draft");
    await click("Check conversation");
    await page.waitForFunction(() => document.querySelectorAll(".widget-turn").length === 2);
    assert.equal(sends,1);
    await click("Close");
    await page.unroute("**/api/widgets");
    await click("Open conversation");
    await page.waitForFunction(() => document.querySelectorAll(".widget-turn").length === 2);
    let releaseAck, admitted, deadline;
    const ack = new Promise(resolve => { releaseAck = resolve; });
    const accepted = new Promise((resolve,reject) => {
      admitted = resolve;
      deadline = setTimeout(() => reject(Error("Send was not admitted")),15000);
    });
    let dispatches = 0;
    await page.route("**/api/widgets", async route => {
      if (route.request().postDataJSON().op !== "send") return route.continue();
      dispatches++;
      const response = await route.fetch();
      clearTimeout(deadline);
      admitted();
      await ack;
      await route.fulfill({response});
    });
    try {
      await prompt.fill("Acknowledgement during refresh");
      await click("Send");
      await accepted;
      await holdFleet(async () => {
        assert(await send.isDisabled());
        assert.equal(dispatches,1);
      }, fleet => fleet.map(machine => machine.id === "east"
        ? {...machine, online:false, resources:[]} : machine));
      await see("Source disconnected. Send status unknown.");
      releaseAck();
      await page.locator("#refresh").click();
      await click("Check conversation");
      await page.waitForFunction(() => document.querySelectorAll(".widget-turn").length === 3);
      assert.equal(await prompt.inputValue(),"Acknowledgement during refresh");
      await see("Check the transcript before sending again.");
      const dialog = page.waitForEvent("dialog");
      const attempt = click("Send");
      const confirm = await dialog;
      assert.match(confirm.message(), /last send was not confirmed/);
      await confirm.dismiss();
      await attempt;
      assert.equal(dispatches,1,"no automatic replay or retry without confirmation");
    } finally {
      clearTimeout(deadline);
      releaseAck();
      await page.unroute("**/api/widgets");
    }
    await click("Close");
    t.diagnostic("Manager Messaging dashboard control passed");
  } else {
    t.diagnostic("Messaging dashboard chat control omitted (both fixture binaries required)");
  }
  await click("Edit layout");
  await page.getByRole("button",{name:"Widen Fleet health"}).press("Enter");
  await click("Move earlier Applications");
  await click("Remove Workboard");
  await click("Done editing");
  if (process.env.WIDGET_CGROUP) {
    await addWidget("performance");
    await see("Average CPU cores");
    await see("Current memory (MiB)");
  }
  assert.equal(await page.getByText("$0.003500").count(),0);
  await addWidget("billing");
  await see("$0.003500");
  assert.equal(await page.getByRole("region",{name:"Model spend"}).getByText("$0.003500").count(),2);
  assert.equal(await page.getByText(request_id).count(),0);
  await addWidget("metrics");
  await see("probe 31 ms");
  await addWidget("workflows");
  await see("compile");
  await see("nightly");
  const forgeLink = page.getByRole("link",{name:"Open run in Forge"}).first();
  assert.equal(await forgeLink.getAttribute("href"),origin + "/#/runs/run-1");
  assert.equal(await forgeLink.getAttribute("rel"),"noopener noreferrer");
  await page.getByRole("button",{name:"Inspect run"}).first().click();
  await see("build binary");
  await see("build.log");
  await addWidget("preview");
  assert.equal(frames,0);
  await click("Start preview");
  await see("No active browser session");
  idle = false;
  await click("Start preview");
  await page.locator(".widget-results img").waitFor();
  let frameRequests = 0;
  const observeFrame = request => {
    if (new URL(request.url()).pathname === "/api/widgets" &&
        request.method() === "POST" && request.postDataJSON().op === "frame") frameRequests++;
  };
  page.on("request", observeFrame);
  try {
    await holdFleet(async () => {
      assert.equal(await page.locator(".widget-results img").count(),0);
      const count = frameRequests;
      await wait(1600);
      assert.equal(frameRequests,count,"preview does not poll during unresolved inventory");
    });
  } finally {
    page.off("request", observeFrame);
  }
  await page.locator(".widget-results img").waitFor();
  await click("Stop preview");
  const count = frames;
  await wait(1600);
  assert.equal(frames,count);
  await click("Start preview");
  const handoff = page.getByRole("link",{name:/Open Computer for control/});
  await handoff.waitFor();
  assert.equal(await handoff.getAttribute("href"),origin + "/");
  assert.equal(await handoff.getAttribute("rel"),"noopener noreferrer");
  const [viewer] = await Promise.all([page.waitForEvent("popup"),handoff.click()]);
  await viewer.close();
  await see("Preview stopped.");
  assert.equal(await page.locator(".widget-results img").count(),0);
  const stopped = frames;
  await wait(1600);
  assert.equal(frames,stopped);
  reject = true;
  await click("Start preview");
  await see("Access denied");
  await addWidget("knowledge");
  assert.equal(searches,0);
  assert.equal(lists,0);
  await click("Recent memories");
  await see("Team update");
  await see("pending operations");
  assert.equal(lists,1);
  await page.getByRole("region",{name:"Memory search"}).getByRole("button",{name:"Close"}).click();
  assert.equal(await page.getByText("Team update").count(),0);
  await page.getByLabel("Memory query").fill("secret search");
  await click("Search");
  await see("Private memory");
  await scope.selectOption("agent:scout");
  await page.locator("#widget-tasks").waitFor();
  assert.equal(await page.getByText("Private memory").count(),0);
  assert.equal(await page.getByText("Independent session").count(),0);
  assert.equal(await page.getByText("$0.003500").count(),0);
  await addWidget("catalog");
  await page.goto(url);
  await click("Dashboard");
  await scope.selectOption("agent:atlas");
  await page.locator("#widget-metrics").waitFor();
  assert.equal(await page.locator(".widget h2").first().innerText(),"Applications");
  assert.equal(await page.locator("#widget-tasks").count(),0);
  assert.equal(await page.locator(".widget.wide #widget-fleet").count(),1);
  fs.renameSync(file("report.json"),file("paused"));
  await scope.selectOption("machine:east");
  await see("Unavailable");
  await see("Review export");
  await addWidget("catalog");
  await see("Suite pin v0.7.0");
  fs.renameSync(file("paused"),file("report.json"));
  await scope.selectOption("workspace:Lab");
  await see("Independent session");
  await scope.selectOption("agent:scout");
  await page.locator("#widget-catalog").waitFor();
  assert.equal(await page.getByText("Suite pin v0.7.0").count(),0);
  await page.setViewportSize({width:360,height:760});
  assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
  const saved = await page.evaluate(() => JSON.stringify(localStorage));
  for (const val of [...Object.values(credentials),"secret search","Private memory","Hello from Manager"])
    assert(!saved.includes(val));
  await page.route("**/api/widgets", route => route.fulfill({status:401, body:""}));
  await scope.selectOption("agent:atlas");
  await page.getByLabel("Access key").waitFor();
  assert.equal(await page.locator(".widgets").count(),0);
  assert.deepEqual(errors,[]);
});
