// Run with a disposable, initialized team database and sibling product builds.
// No real provider, agent or external proxy is contacted.
const assert = require("node:assert/strict");
const {spawn, execFileSync} = require("node:child_process");
const {randomBytes, createHash} = require("node:crypto");
const {once} = require("node:events");
const fs = require("node:fs");
const http = require("node:http");
const https = require("node:https");
const net = require("node:net");
const {join, resolve} = require("node:path");
const {setTimeout:pause} = require("node:timers/promises");
const binaries = resolve(__dirname, "../../");
const binary = (product, name) => join(binaries, "soulsteads-agent-" + product, "target/debug", name);
const manager = binary("manager", "soulsteads-agent-manager");
const board = binary("workboard", "soulsteads-workboard");
const chat = binary("messaging", "soulsteads-messaging");
const fixture = process.env.ACP_FIXTURE || binary("messaging", "acp-fixture");
const boardOnly = process.argv.includes("--board-only");
const names = process.argv.find(arg=>arg.startsWith("--consoles="))?.split("=")[1].split(",").filter(Boolean)
  ?? (boardOnly ? [] : ["gateway","router","python","native","forge"]);
const expectedPath=process.argv.find(arg=>arg.startsWith("--qualification-manifest="))?.slice("--qualification-manifest=".length);
// Keep disposable provider credentials out of child processes and browser
// environments. Only the selected login form and the Forge service need them.
const {TEAM_LDAP_UUID:ldapId, TEAM_LDAP_PASSWORD:ldapPassword,
  FORGE_TEST_DATABASE_URL:forgeDatabase} = process.env;
delete process.env.TEAM_LDAP_UUID;
delete process.env.TEAM_LDAP_PASSWORD;
delete process.env.FORGE_TEST_DATABASE_URL;
assert.ok((!ldapId && !ldapPassword) || (ldapId && ldapPassword),
  "Set both TEAM_LDAP_UUID and TEAM_LDAP_PASSWORD for the disposable ivy user");
const productRoles=process.argv.includes("--product-roles");
const options={productRoles,boardOnly,consoles:names,ownerSignout:process.argv.includes("--owner-signout"),
  login:ldapId?"ldaps":"password",totp:process.argv.includes("--totp"),browserTls:"fixture-exception"};
const receipt=require("./managed-lineup-provenance.cjs").observe({
  binaries,manager,board,chat,fixture,boardOnly,names,expectedPath,options
});
console.log(JSON.stringify(receipt));
const profile = JSON.parse(fs.readFileSync(process.argv[2]));
const {chromium} = require("playwright");
const root = fs.mkdtempSync(join(fs.realpathSync(process.env.TEST_HOME || require("node:os").homedir()), "sso-"));
process.umask(0o077);
const save = (file, data) => fs.writeFileSync(join(root,file), typeof data==="string"?data:JSON.stringify(data));
const run = (bin, args, input) => execFileSync(bin, args, {cwd:root, input, encoding:"utf8", stdio:"pipe",timeout:45000});
const children=[], listeners=[];
let disconnected=false;
const suffix = randomBytes(6).toString("hex");
const username = ldapId ? "ivy" : "alex"+suffix;
const password = randomBytes(24).toString("hex");
const boardPassword = randomBytes(24).toString("hex");
const cli = (...args) => run(manager,["team",root,...args],password);
function start(bin,args,env={}) {
  const childEnv={...process.env,TOKIO_WORKER_THREADS:"2",...env};
  const proc=spawn(bin,args,{cwd:root,env:childEnv,stdio:["ignore","pipe","pipe"]});
  children.push(proc);
  for(const stream of [proc.stdout,proc.stderr]) stream.on("data", chunk => {proc.diagnostic=(proc.diagnostic||"")+chunk.toString().slice(-500);});
  return proc;
}
async function stop(proc) {
  if (proc.exitCode!==null || proc.signalCode!==null) return;
  const exited=once(proc,"exit");
  proc.kill();
  const timer=setTimeout(()=>proc.kill("SIGKILL"),5000);
  try {await exited;} finally {clearTimeout(timer);}
}
async function port(){
  const s=net.createServer().listen(0,"127.0.0.1");
  await once(s,"listening");
  const p=s.address().port;
  await new Promise(done=>s.close(done));
  return p;
}
async function proxy(host,upstream){
  const server=https.createServer({key:fs.readFileSync(join(root,"tls.key")),cert:fs.readFileSync(join(root,"tls.crt"))},(req,res)=>{
    if(disconnected && host==="127.0.0.1"){res.writeHead(503);res.end();return;}
    const forward=http.request({...upstream,method:req.method,path:req.url,headers:req.headers},response=>{
      res.writeHead(response.statusCode,response.headers);
      response.pipe(res);
    });
    forward.on("error",()=>{res.writeHead(502);res.end();});
    req.pipe(forward);
  }).listen(0,"127.0.0.1");
  listeners.push(server);
  await once(server,"listening");
  return "https://"+host+":"+server.address().port;
}
async function ready(proc,target) {
  for(let i=0;i<300;i++) {
    if(proc.exitCode!==null) throw new Error(proc.diagnostic||"Product exited");
    const ok=await new Promise(done=>{
      const s=net.connect(target);
      s.once("connect",()=>{s.destroy();done(true);});
      s.once("error",()=>done(false));
    });
    if(ok) return;
    await pause(100);
  }
  throw new Error("Product did not start");
}
let browser;
async function test(){
  for(const dir of ["humans","work","agents","agents/research"])fs.mkdirSync(join(root,dir),{mode:0o700});
  run("openssl",["req","-x509","-newkey","rsa:2048","-nodes","-days","1","-keyout","tls.key","-out","tls.crt",
    "-subj","/CN=127.0.0.1","-addext","basicConstraints=critical,CA:FALSE",
    "-addext","subjectAltName=IP:127.0.0.1,DNS:*.example.test"]);
  const ca_pem=fs.readFileSync(join(root,"tls.crt"),"utf8");
  const ma={host:"127.0.0.1",port:await port()};
  const ba={host:"127.0.0.1",port:await port()};
  const socketPath=join(root,"work/workspace.sock");
  const mgr=await proxy("127.0.0.1",ma);
  const wb=await proxy("board.example.test",ba);
  const msg=await proxy("chat.example.test",{socketPath});
  const clients=["board","chat"].map((name,i)=>({
    client_id:name+suffix,product_origin:[wb,msg][i],client_secret:randomBytes(32).toString("base64url")
  }));
  const products = await require("./managed-consoles.cjs").prepare({
    root,binaries,proxy,port,run,save,start,ready,stop,names,forgeDatabase
  });
  for(const p of products) clients.push({client_id:p.name+suffix,product_origin:p.origin,
    client_secret:randomBytes(32).toString("base64url")});
  const applications=clients.map(c=>({client_id:c.client_id,redirect_uri:c.product_origin+"/auth/manager/callback",
    ...(productRoles?{roles:{assigned:false}}:{}),secret_sha256:createHash("sha256").update(c.client_secret).digest("hex")}));
  save("key",randomBytes(32).toString("hex"));
  save("node.toml","id='local'\n[[resource]]\nid='board'\nkind='workboard'\npath='/test'\n");
  save("fleet.toml","[[machine]]\nid='local'\nlocal='"+join(root,"node.toml")+"'\n");
  run(manager,["account-setup-stdin",root],JSON.stringify({username:"owner",password:boardPassword}));
  save("team-access.json",{...profile,applications,
    active_directory:{url:"ldaps://127.0.0.1:1",people_dn:"dc=example,dc=test",upn_suffix:"example.test"},
    google:{client_id:"fixture.apps.googleusercontent.com",
    client_secret:randomBytes(32).toString("hex"),hosted_domain:"example.test"}});
  if(ldapId){
    cli("create",username,"--ldap-entry-uuid",ldapId);
    assert.throws(()=>cli("reset-password",username,"--password-stdin"));
  } else {
    cli("create",username,"--password-stdin");
  }
  cli("create","ad"+suffix,"--ad-object-guid",require("node:crypto").randomUUID());
  cli("create","oidc"+suffix,"--google-subject",randomBytes(12).toString("hex"));
  for (const user of ["ad"+suffix,"oidc"+suffix]) {
    assert.throws(()=>cli("reset-password",user,"--password-stdin"));
  }
  const id=JSON.parse(cli("access")).accounts.find(a=>a.username===username).id;
  for(const [i,c] of clients.entries()){
    cli("grant",id,"alpha","member","app:"+c.client_id,...(productRoles?["--product-role","assigned"]:[]));
    save((i===0?"humans":i===1?"work":products[i-2].name)+"/manager-auth.json",{...c,manager_origin:mgr,issuer:profile.audience,
      team:"alpha",ca_pem,principals:[{subject:id,...(productRoles?{role:"assigned"}:{}),account:i===0?"alex":i===1?"fixture-owner":products[i-2].account}]});
  }
  const team= start(manager,["serve",root,"--port",String(ma.port)],{SOULSTEADS_MANAGER_HTTPS_ORIGIN:mgr});
  const human=["--human-auth-dir",join(root,"humans")];
  run(board,[...human,"accounts","bootstrap","admin"],boardPassword);
  run(board,[...human,"accounts","--as","admin","create","alex","board-viewer"],boardPassword+"\n"+boardPassword);
  const boardArgs=[...human,"web","--human-origin",wb,"--db",join(root,"board.db"),"--listen","127.0.0.1:"+ba.port];
  const work=start(board,boardArgs);
  await ready(team,ma);
  await ready(work,ba);
  if(!boardOnly){
    save("gateway.json",{stateDir:join(root,"agents"),
      agents:[{id:"research",config:{rateLimitSeconds:0,acp:{command:fixture,args:["--echo-prompt"]}}}],
      privateWorkspace:{directory:join(root,"work"),owner:"fixture-owner",origin:msg,agents:["research"]}});
    const messaging=start(chat,["--serve","--config",join(root,"gateway.json")]);
    await ready(messaging,{path:socketPath});
  }
  for(const product of products){
    console.log("Starting",product.name);
    await product.launch();
  }
  browser=await chromium.launch({executablePath:process.env.CHROMIUM,chromiumSandbox:true,
    args:["--no-proxy-server","--host-resolver-rules=MAP *.example.test 127.0.0.1"]});
  // Chromium trusts the disposable ingress in this isolated context. Product
  // backchannels independently validate the TLS certificate with ca_pem.
  const context=await browser.newContext({ignoreHTTPSErrors:true});
  const page=await context.newPage();
  const errors=[];
  page.on("pageerror",e=>errors.push(e.message));
  page.on("response",r=>{if(!disconnected && r.status()>=500)errors.push([r.status(),new URL(r.url()).pathname]);});
  page.setDefaultTimeout(45000);
  const request=async(path,method="GET",body,custom={})=>page.evaluate(async({path,method,body,custom})=>{
    const headers={"Content-Type":"application/json",...custom};
    const binding=sessionStorage.getItem("workboard-human-binding");
    if(binding) headers["X-Workboard-Session-Binding"]=binding;
    const response=await fetch(path,{method,headers,body:JSON.stringify(body)});
    return {status:response.status,value:await response.json().catch(()=>null)};
  },{path,method,body,custom});
  const approve=origin=>page.getByRole("button",{name:"Continue to "+origin,exact:true}).click();
  const google=await context.request.get(mgr+"/auth/google/start",{maxRedirects:0});
  assert.equal(google.status(),303);
  const consent=new URL(google.headers().location);
  assert.equal(consent.origin,"https://accounts.google.com");
  assert.equal(consent.searchParams.get("code_challenge_method"),"S256");
  assert.equal(consent.searchParams.get("hd"),"example.test");
  assert.equal(consent.searchParams.get("redirect_uri"),mgr+"/auth/google/callback");
  const fail=await context.request.get(mgr+"/auth/google/callback?state=wrong&code=unused");
  assert.equal(fail.status(),401);
  const stale=await context.request.get(mgr+"/auth/google/callback?state="+consent.searchParams.get("state")+"&code=unused");
  assert.equal(stale.status(),401);
  for(const [user,status] of [["ad"+suffix,503],["oidc"+suffix,401]]) {
    const login=await context.request.post(mgr+"/api/team/login",{headers:{Origin:mgr},data:{username:user,password}});
    assert.equal(login.status(),status);
  }
  console.log("PASS external accounts cannot reset to passwords, Google redirect and callback state, AD outage");
  let authenticator;
  if(options.totp){
    await page.goto(mgr+"/team");
    await page.getByLabel("Username").fill(username);
    await page.getByLabel("Password").fill(ldapPassword || password);
    await page.getByRole("button",{name:"Sign in",exact:true}).click();
    await page.getByRole("button",{name:"Manage sign-in methods"}).click();
    authenticator=await require("./totp-fixture.cjs").enrollAuthenticator(page);
  }
  await page.goto(wb+"/");
  await page.getByText("Sign in with Agent Manager").click();
  await page.waitForURL(wb+"/human**");
  assert.equal((await request("/api/human/login","POST",{})).status,403);
  assert.equal((await request("/api/human/enroll","POST",{})).status,403);
  await page.getByText("Sign in with Agent Manager").click();
  await page.getByText("Sign in with Google").waitFor();
  await page.getByLabel("Username").fill(username);
  await page.getByLabel("Password").fill(ldapPassword || password);
  await page.getByRole("button",{name:"Sign in",exact:true}).click();
  if(authenticator){
    await page.getByLabel("Six-digit authenticator code").fill(require("./totp-fixture.cjs").code(authenticator.key));
    assert.equal(await page.getByRole("button",{name:"Continue to "+wb}).count(),0);
    await page.getByRole("button",{name:"Verify",exact:true}).click();
  }
  await approve(wb);
  await page.waitForURL(wb+"/");
  const session=await request("/api/session");
  assert.equal(session.status,200);
  assert.equal(session.value.human.role,"board_viewer");
  assert.equal((await request("/api/overview")).status,200);
  assert.equal((await request("/api/human/commands","POST",{})).status,403);
  assert.equal((await request("/api/human/accounts")).status,403);
  console.log("PASS",ldapId ? "OpenLDAP" : "PostgreSQL password",authenticator ? "with TOTP through Manager" : "sign-in through Manager");
  console.log("PASS actual Workboard viewer login, local sign-in disabled, role enforcement");
  if(!boardOnly){
    await page.goto(msg+"/");
    await page.getByText("Sign in with Agent Manager").click();
    await approve(msg);
    await page.waitForURL(msg+"/");
    const ws=await request("/api/workspace");
    assert.deepEqual(ws.value.agents,["research"]);
    assert.equal((await request("/api/conversations")).status,200);
    assert.equal((await request("/owner/login","POST",{})).status,403);
    assert.equal((await request("/api/owner/credentials","POST",{})).status,403);
    assert.equal((await request("/api/configuration")).status,403);
    await page.getByRole("button",{name:"Sign out",exact:true}).click();
    await page.waitForURL(msg+"/login");
    assert.equal((await request("/api/workspace")).status,401);
    await page.getByText("Sign in with Agent Manager").click();
    await approve(msg);
    await page.waitForURL(msg+"/");
    console.log("PASS actual Messaging workspace, isolated logout and SSO without password re-entry");
  }
  for(const product of products){
    const home=product.origin+product.home;
    const connect=async()=>{
      assert.equal(product.child.exitCode,null,product.name+" exited");
      await page.goto(home);
      await page.getByText("Sign in with Agent Manager").click();
      await approve(product.origin);
      await page.waitForURL(home);
    };
    console.log("Testing",product.name);
    await connect();
    const logout=await product.verify(request,page);
    const result=await logout();
    assert.ok([200,204,303].includes(result.status),product.name+" logout "+result.status);
    await connect();
    console.log("PASS",product.name,"managed login, product permissions, logout and SSO");
  }
  await page.goto(wb+"/");
  assert.equal((await request("/api/session")).status,200);
  disconnected=true;
  assert.equal((await request("/api/session")).status,503);
  assert.equal((await request("/api/human/login","POST",{})).status,403);
  const offline = async url => {
    // Chromium reports a navigation error for an empty 503 document.
    // Assert the actual HTTP status before it substitutes an error page.
    const probe = await context.newPage();
    const [response] = await Promise.all([
      probe.waitForResponse(r=>r.url()===url && r.request().isNavigationRequest()),
      probe.goto(url).catch(error=>{
        if(!error.message.includes("ERR_HTTP_RESPONSE_CODE_FAILURE")) throw error;
      })
    ]);
    assert.equal(response.status(),503,url+" outage");
    await probe.close();
  };
  if(!boardOnly) await offline(msg+"/");
  for(const p of products) await offline(p.origin+p.home);
  disconnected=false;
  console.log("PASS Manager outage denies managed requests and local sign-in stays disabled");
  const ownerSignOut=process.argv.includes("--owner-signout");
  if(ownerSignOut){
    const admin=await browser.newPage({ignoreHTTPSErrors:true});
    admin.on("pageerror",e=>errors.push(e.message));
    admin.on("dialog",d=>d.accept());
    await admin.goto(mgr+"/");
    await admin.getByLabel("Username",{exact:true}).fill("owner");
    await admin.getByLabel("Password",{exact:true}).fill(boardPassword);
    await admin.getByRole("button",{name:"Sign in",exact:true}).click();
    await admin.getByRole("button",{name:"Settings",exact:true}).click();
    await admin.getByText("Accounts and sign-in access").click();
    const row=admin.locator(".team-assignments details .row").filter({hasText:username+" · "});
    await row.getByText(username+" · 1 active session",{exact:true}).waitFor();
    if(authenticator) await row.getByText("Authenticator",{exact:true}).waitFor();
    await row.getByRole("button",{name:"Sign out everywhere"}).click();
    await row.getByText(username+" · 0 active sessions",{exact:true}).waitFor();
    await admin.close();
    await page.goto(mgr+"/team");
    await page.locator("#submit:enabled").waitFor();
  } else {
    await page.goto(mgr+"/team");
    await page.getByRole("button",{name:"Sign out"}).click();
    await page.locator("#submit:enabled").waitFor();
  }
  await page.goto(wb+"/");
  assert.equal((await request("/api/session")).status,401);
  if(!boardOnly){
    await page.goto(msg+"/");
    await page.waitForURL(msg+"/login");
    assert.equal((await request("/api/workspace")).status,401);
  }
  for(const p of products){
    await page.goto(p.origin+p.home);
    await page.getByText("Sign in with Agent Manager").waitFor();
  }
  assert.deepEqual(errors,[]);
  console.log("PASS",ownerSignOut ? "owner sign-out" : "centralized logout","revoked all connected products");
  await stop(work);
  fs.renameSync(join(root,"humans/manager-auth.json"),join(root,"held.json"));
  const missing=start(board,boardArgs);
  const timer=setTimeout(()=>missing.kill(),10000);
  const [rc]=await once(missing,"close");
  clearTimeout(timer);
  assert.notEqual(rc,null);
  assert.notEqual(rc,0);
  assert.match(missing.diagnostic||"",/manager-auth/);
  console.log("PASS missing profile after cutover prevents startup");
}
test().catch(e=>{console.error(e.stack);process.exitCode=1;}).finally(async()=>{
  await browser?.close();
  for(const server of listeners){server.closeAllConnections();server.close();}
  for(const child of children.reverse())await stop(child);
  fs.rmSync(root,{recursive:true,force:true});
});
