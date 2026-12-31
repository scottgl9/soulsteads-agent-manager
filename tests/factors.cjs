// Disposable Manager + HTTPS ingress. Pass a fresh test profile for team/SSO coverage.
// --initialized reuses a disposable schema, always with a new account.
const assert = require("node:assert/strict");
const {spawn, execFileSync} = require("node:child_process");
const {once} = require("node:events");
const {randomBytes, createHash} = require("node:crypto");
const fs = require("node:fs");
const http = require("node:http");
const https = require("node:https");
const net = require("node:net");
const {join, resolve} = require("node:path");
const {chromium} = require("playwright");

const bin = resolve(process.argv[2] || "target/debug/soulsteads-agent-manager");
const profile = process.argv[3] && JSON.parse(fs.readFileSync(process.argv[3]));
const root = fs.realpathSync(fs.mkdtempSync(join(require("node:os").tmpdir(), "manager-mfa-")));
const write = (name, data) => fs.writeFileSync(join(root,name), data, {mode:0o600});
const host = "manager.example.test";
const local = "127.0.0.1";
const random = () => randomBytes(32).toString("base64url");
const password = random();
const {TEAM_LDAP_UUID:ldapId, TEAM_LDAP_PASSWORD:ldap} = process.env;
delete process.env.TEAM_LDAP_UUID;
delete process.env.TEAM_LDAP_PASSWORD;
assert.equal(!!ldapId,!!ldap);
const username = "test" + randomBytes(5).toString("hex");
const secret = random();
const sha256 = value => createHash("sha256").update(value).digest();
const app = {client_id:"board", redirect_uri:"https://board.example.test/callback",
  secret_sha256:sha256(secret).toString("hex")};
const cli = (...args) => execFileSync(bin, ["team",root,...args], {input:password,encoding:"utf8"});
const sleep = ms => new Promise(done => setTimeout(done, ms));

const {code,enrollAuthenticator} = require("./totp-fixture.cjs");

async function run() {
  write("key",randomBytes(32).toString("hex"));
  write("fleet.toml","[[machine]]\nid='local'\nlocal='" + root + "/node.toml'\n");
  write("node.toml","id='local'\n[[resource]]\nid='board'\nkind='workboard'\nunit='synthetic.service'\n");
  execFileSync(bin, ["account-setup-stdin",root], {input:JSON.stringify({username:"owner",password})});
  if (profile) {
    write("team-access.json", JSON.stringify({...profile,applications:[app]}));
    if (!process.argv.includes("--initialized")) cli("init");
    cli("create",username,"--password-stdin");
    const account = cli("list").trim().split("\n").map(JSON.parse).find(a=>a.username===username);
    cli("grant",account.id,"alpha","member","app:board");
    if (ldap) {
      let ivy = cli("list").trim().split("\n").map(JSON.parse).find(a=>a.username==="ivy");
      if (ivy) {
        assert.equal(ivy.provider,"openldap");
        cli("reset-factors","ivy");
      } else {
        cli("create","ivy","--ldap-entry-uuid",ldapId);
        ivy = cli("list").trim().split("\n").map(JSON.parse).find(a=>a.username==="ivy");
        cli("grant",ivy.id,"alpha","member","app:board");
      }
    }
  }
  execFileSync("openssl", ["req","-x509","-newkey","rsa:2048","-nodes","-days","1",
    "-subj","/CN="+host,"-addext","subjectAltName=DNS:"+host,"-keyout","key.pem","-out","cert.pem"],
    {cwd:root,stdio:"ignore"});
  const reserve = net.createServer().listen(0,local);
  await once(reserve,"listening");
  const port = reserve.address().port;
  await new Promise(done=>reserve.close(done));
  const ingress = https.createServer({key:fs.readFileSync(join(root,"key.pem")),cert:fs.readFileSync(join(root,"cert.pem"))},
    (req,res)=>{
      const upstream = http.request({host:local,port,path:req.url,method:req.method,headers:req.headers},r=>{
        res.writeHead(r.statusCode,r.headers);
        r.pipe(res);
      });
      upstream.on("error",()=>{res.writeHead(502);res.end();});
      req.pipe(upstream);
    }).listen(0,local);
  await once(ingress,"listening");
  const origin = "https://" + host + ":" + ingress.address().port;
  async function api(path,body,status=200,cookie) {
    const form = path.startsWith("identity/");
    const headers = {Host:new URL(origin).host, ...(form ? {"Content-Type":"application/x-www-form-urlencoded"}
      : {Origin:origin,"Content-Type":"application/json"})};
    if (cookie && path.startsWith("owner/")) headers.Authorization = "Bearer " + cookie;
    else if (cookie) headers.Cookie = cookie;
    const req = http.request({host:local,port,path:"/api/"+path,method:"POST",headers});
    const response = once(req,"response");
    req.end(form ? new URLSearchParams(body).toString() : JSON.stringify(body));
    const [res] = await response;
    const chunks = [];
    for await (const chunk of res) chunks.push(chunk);
    assert.equal(res.statusCode,status,path);
    if (status!==200) return;
    const data = JSON.parse(Buffer.concat(chunks));
    if (data.challenge) assert(!data.session && !res.headers["set-cookie"]);
    return data;
  }
  let manager, browser;
  async function start() {
    manager = spawn(bin, ["serve",root,"--port",String(port)], {stdio:["ignore","pipe","inherit"],
      env:{...process.env,SOULSTEADS_MANAGER_HTTPS_ORIGIN:origin}});
    await Promise.race([once(manager.stdout,"data"),once(manager,"exit").then(()=>{throw Error("Manager exited");})]);
  }
  async function stop() {
    if (manager && manager.exitCode===null && manager.signalCode===null) {
      const done = once(manager,"exit");
      manager.kill();
      await done;
    }
  }
  try {
    await start();
    browser = await chromium.launch({executablePath:process.env.CHROMIUM,chromiumSandbox:true,
      args:["--no-proxy-server","--host-resolver-rules=MAP "+host+" "+local]});
    const context = await browser.newContext({ignoreHTTPSErrors:true});
    const page = await context.newPage();
    const cdp = await context.newCDPSession(page);
    await cdp.send("WebAuthn.enable");
    await cdp.send("WebAuthn.addVirtualAuthenticator",{options:{protocol:"ctap2",transport:"internal",
      hasResidentKey:true,hasUserVerification:true,isUserVerified:true,automaticPresenceSimulation:true}});
    const errors = [];
    page.on("pageerror",e=>errors.push(e.name));
    page.on("dialog",d=>d.accept());
    page.setDefaultTimeout(12000);
    const button = name => page.getByRole("button",{name,exact:true});
    const field = name => page.getByLabel(name,{exact:true});
    const methods = async owner => {
      if (owner) await button("Settings").click();
      await button("Manage sign-in methods").click();
    };
    const login = async (name,useKey=false)=>{
      if (name==="owner") await sleep(550);
      await field("Username").fill(name);
      if (!useKey) await field("Password").fill(name==="ivy" ? ldap : password);
      await button(useKey?"Sign in with a passkey":"Sign in").click();
    };
    const register = async ()=>{
      await field("Passkey name").fill("Laptop");
      await button("Add passkey").click();
      await field("Username").waitFor();
    };
    const enroll = async ()=>{
      const {key,previous} = await enrollAuthenticator(page);
      assert.equal(await page.locator(".factor-dialog").count(),0);
      assert.equal(fs.statSync(join(root,"authenticator.key")).mode & 0o777,0o600);
      return {key,previous};
    };
    const signInCode = async (name,key)=>{
      await login(name);
      await field("Six-digit authenticator code").fill(code(key));
      await button("Verify").click();
    };
    if (process.argv.includes("--policy")) {
      assert(profile);
      const policy = (...args)=>JSON.parse(execFileSync(bin,["mfa-policy",root,...args]));
      const member = cli("list").trim().split("\n").map(JSON.parse).find(a=>a.username===username);
      assert(!policy().policy.owner);
      await page.goto(origin+"/team");
      await login(username);
      await button("Manage sign-in methods").waitFor();
      async function teamCookie() {
        const found=(await context.cookies(origin)).find(c=>c.name==="__Host-soulsteads-manager-team");
        assert(found);
        return found.name+"="+found.value;
      }
      const oldSession=await teamCookie();
      const binding=(await api("team",{op:"session"},200,oldSession)).assignments[0].id;
      const verifier=random();
      const request={response_type:"code",client_id:app.client_id,redirect_uri:app.redirect_uri,
        code_challenge_method:"S256",code_challenge:sha256(verifier).toString("base64url"),state:random()};
      const callback=new URL((await api("team",{op:"authorize",binding,request},200,oldSession)).redirect);
      const client={client_id:app.client_id,client_secret:secret};
      const token=await api("identity/token",{...client,grant_type:"authorization_code",code_verifier:verifier,
        code:callback.searchParams.get("code"),redirect_uri:app.redirect_uri});
      const active=async()=>(await api("identity/introspect",{...client,token:token.access_token})).active;
      assert(await active());
      await page.goto(origin);
      await login("owner");
      await button("Settings").click();
      await button("Manage verification policy").click();
      await field("Manager owner").check();
      await field("app:board").check();
      await button("Save verification policy").click();
      await field("Username").waitFor();
      assert(policy().policy.owner && policy().policy.applications.includes("board"));
      await api("team",{op:"session"},401,oldSession);
      assert(!await active());
      console.log("PASS activating policy ends earlier Manager and product access");
      await login("owner");
      await page.getByRole("dialog",{name:"Verification required"}).waitFor();
      await register();
      await page.getByText(/Method added/).waitFor();
      await login("owner",true);
      await methods(true);
      await page.getByText("Laptop",{exact:true}).waitFor();
      assert.equal(await button("Remove passkey").count(),0);
      execFileSync(bin,["owner-factors",root,"--reset"]);
      await stop();
      await start();
      const pending=await api("owner/login",{username:"owner",password});
      assert(pending.enroll);
      await api("owner/verify",{op:"enroll",ticket:pending.challenge,action:{op:"status"}},401);
      console.log("PASS owner enrollment, passwordless MFA and recovery without disabling policy");
      await page.goto(origin+"/team");
      await login(username);
      await page.getByRole("dialog",{name:"Verification required"}).waitFor();
      const team=await enroll();
      await page.getByText(/Method added/).waitFor();
      await signInCode(username,team.key);
      await methods(false);
      await page.getByText("Authenticator enabled",{exact:true}).waitFor();
      const cookie=await teamCookie();
      const manage=(action,status)=>api("team",{op:"factors",action},status,cookie);
      const state=await manage({op:"status"},200);
      assert(state.totp && state.required);
      await manage({op:"remove",id:state.totp},409);
      cli("reset-factors",username);
      assert((await api("team/login",{username,password})).enroll);
      policy("--role","operator");
      assert((await api("team/login",{username,password})).ok);
      for (const [flag,target] of [["--administrator",member.id],["--purchase-approver",member.id],["--role","member"]]) {
        policy(flag,target);
        assert((await api("team/login",{username,password})).enroll);
      }
      policy("--clear");
      assert(!await active());
      assert((await api("team/login",{username,password})).ok);
      assert.deepEqual(errors,[]);
      console.log("PASS managed app, administrator, approver and role selection, last factor protection and opt-out");
      return;
    }
    const oldOwner = (await api("owner/login",{username:"owner",password})).session;
    assert(oldOwner);
    await page.goto(origin);
    await login("owner");
    await methods(true);
    await register();
    await api("owner/factors",{op:"status"},401,oldOwner);
    await login("owner",true);
    await methods(true);
    await button("Remove passkey").waitFor();
    console.log("PASS owner passkey enrollment and passwordless login");
    const owner = await enroll();
    assert(!fs.readFileSync(join(root,"owner-account.json"),"utf8").includes(owner.key));
    await stop();
    await start();
    const pending = await api("owner/login",{username:"owner",password});
    assert(pending.totp && pending.options);
    const proof = {op:"finish",challenge:pending.challenge,proof:{method:"totp",value:owner.previous}};
    await api("owner/verify",proof,401);
    proof.proof.value = code(owner.key);
    await api("owner/verify",proof,401);
    await signInCode("owner",owner.key);
    await methods(true);
    await button("Remove authenticator").click();
    await field("Username").waitFor();
    await login("owner");
    await button("Settings").waitFor();
    const counts = () => JSON.parse(execFileSync(bin,["owner-factors",root]));
    assert.deepEqual(counts(),{totp:false,passkeys:1});
    execFileSync(bin,["owner-factors",root,"--reset"]);
    assert.deepEqual(counts(),{totp:false,passkeys:0});
    await sleep(550);
    assert((await api("owner/login",{username:"owner",password})).session);
    console.log("PASS owner TOTP persistence, replay denial, removal and host recovery");
    if (profile) {
      await page.goto(origin+"/team");
      await login(username);
      await methods(false);
      const team = await enroll();
      const first = await api("team/login",{username,password});
      assert(first.totp && !first.options);
      await api("team/verify",{op:"finish",challenge:first.challenge,proof:{method:"totp",value:team.previous}},401);
      await api("team",{op:"session"},401);
      await signInCode(username,team.key);
      await methods(false);
      const cookies = await context.cookies(origin);
      const cookie = cookies.find(c=>c.name==="__Host-soulsteads-manager-team");
      assert(cookie && cookie.secure && cookie.httpOnly);
      const session = cookie.name+"="+cookie.value;
      const binding = (await api("team",{op:"session"},200,session)).assignments[0].id;
      const verifier = random();
      const request = {response_type:"code",client_id:app.client_id,redirect_uri:app.redirect_uri,
        code_challenge_method:"S256",code_challenge:sha256(verifier).toString("base64url"),state:random()};
      const authorize = {op:"authorize",binding,request};
      await api("team",authorize,401);
      const callback = new URL((await api("team",authorize,200,session)).redirect);
      const client = {client_id:app.client_id,client_secret:secret};
      const exchange = await api("identity/token",{...client,grant_type:"authorization_code",code_verifier:verifier,
        code:callback.searchParams.get("code"),redirect_uri:app.redirect_uri});
      const active = async ()=>(await api("identity/introspect",{...client,token:exchange.access_token})).active;
      assert(await active());
      await register();
      await api("team",{op:"session"},401,session);
      assert(!await active());
      console.log("PASS team TOTP, managed sign-in and session/token revocation");
      await login(username,true);
      await methods(false);
      await button("Remove passkey").waitFor();
      const step = await api("team/login",{username,password});
      assert(step.totp && step.options.publicKey.userVerification==="required");
      const passkey = await api("team/verify",{op:"passkey",username});
      assert(passkey.options && !passkey.totp);
      await api("team/verify",{op:"finish",challenge:passkey.challenge,proof:{method:"totp",value:code(team.key,1)}},401);
      cli("reset-factors",username);
      await api("team/verify",{op:"finish",challenge:step.challenge,proof:{method:"totp",value:code(team.key,1)}},401);
      assert((await api("team/login",{username,password})).ok);
      console.log("PASS team passwordless login, recovery and pending sign-in invalidation");
      if (ldap) {
        await context.clearCookies();
        await page.goto(origin+"/team");
        await login("ivy");
        await methods(false);
        await register();
        await api("team/verify",{op:"passkey",username:"ivy"},401);
        await login("ivy");
        await methods(false);
        await button("Remove passkey").waitFor();
        const directory = await enroll();
        await signInCode("ivy",directory.key);
        await methods(false);
        await button("Remove authenticator").waitFor();
        cli("reset-factors","ivy");
        console.log("PASS OpenLDAP remains mandatory with a passkey or TOTP");
      }
    }
    assert.deepEqual(errors,[]);
  } finally {
    if (browser) await browser.close();
    ingress.close();
    await stop();
  }
}
run().catch(error=>{
  // Browser input diagnostics can include synthetic passwords and one-time codes.
  console.error(error.name,error.stack?.split("\n").find(line=>line.includes("factors.cjs:")));
  process.exitCode=1;
}).finally(()=>{
  fs.rmSync(root,{recursive:true,force:true});
});
