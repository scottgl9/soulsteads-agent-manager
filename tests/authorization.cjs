// Use a new, empty PostgreSQL profile. To include OpenLDAP supply TEAM_LDAP_UUID,
// TEAM_LDAP_PASSWORD and TEAM_LDAP_GROUP for a disposable ivy group member.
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
const {chromium} = require("playwright");
const {X509Certificate} = require("node:crypto");
const [manager,gateway,profileFile]=process.argv.slice(2).map(f=>resolve(f));
const profile=JSON.parse(fs.readFileSync(profileFile));
const ldap=process.env.TEAM_LDAP_UUID;
const ldapPassword=process.env.TEAM_LDAP_PASSWORD;
const group=process.env.TEAM_LDAP_GROUP;
for(const key of ["TEAM_LDAP_UUID","TEAM_LDAP_PASSWORD","TEAM_LDAP_GROUP"]) delete process.env[key];
assert.equal(!!ldap,!!ldapPassword);
assert.equal(!!ldap,!!group);
const root=fs.realpathSync(fs.mkdtempSync(join(require("node:os").tmpdir(),"managed-access-")));
const file=name=>join(root,name);
const read=name=>fs.readFileSync(file(name),"utf8");
const save=(name,data)=>fs.writeFileSync(file(name),typeof data==="string"?data:JSON.stringify(data),{mode:0o600});
const random=()=>randomBytes(32).toString("base64url");
const password=random(), secret=random();
const hash=value=>createHash("sha256").update(value).digest();
const run=(bin,args,input)=>execFileSync(bin,args,{input,cwd:root,encoding:"utf8",stdio:"pipe"});
const cli=(...args)=>run(manager,["team",root,...args],password);
const access=()=>JSON.parse(cli("access"));
const sync=()=>JSON.parse(cli("sync-groups"));
const children=[],listeners=[];
let disconnected=false,browser;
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
function certificates(){
  const ssl=(...args)=>run("openssl",args);
  ssl("req","-x509","-newkey","rsa:2048","-nodes","-days","1","-keyout","tls.key","-out","tls.crt",
    "-subj","/CN=127.0.0.1","-addext","basicConstraints=critical,CA:FALSE",
    "-addext","subjectAltName=IP:127.0.0.1,DNS:*.example.test");
  ssl("req","-x509","-newkey","rsa:2048","-nodes","-days","1","-keyout","ca.key","-out","ca.pem",
    "-subj","/CN=Fixture CA","-addext","basicConstraints=critical,CA:TRUE");
  for(const name of ["server","client"]){
    save(name+".ext","basicConstraints=critical,CA:FALSE\nsubjectAltName=IP:127.0.0.1\nextendedKeyUsage="+name+"Auth\n");
    ssl("req","-new","-nodes","-newkey","rsa:2048","-subj","/CN="+name,"-keyout",name+".key","-out",name+".csr");
    ssl("x509","-req","-in",name+".csr","-CA","ca.pem","-CAkey","ca.key","-CAcreateserial",
      "-days","1","-extfile",name+".ext","-out",name+".pem");
  }
  return hash(new X509Certificate(read("client.pem")).raw).toString("hex");
}
async function test(){
  const fingerprint=certificates();
  const host="127.0.0.1";
  const ma={host,port:await port()},ga={host,port:await port()},agent={host,port:await port()};
  const mgr=await proxy(host,ma), origin=await proxy("gateway.example.test",ga);
  const client_id="gateway", scope="app:gateway";
  const app={client_id,workloads:true,roles:{viewer:false,operator:false,privileged:true},
    redirect_uri:origin+"/auth/manager/callback",secret_sha256:hash(secret).toString("hex")};
  save("key",randomBytes(32).toString("hex"));
  save("node.toml","id='local'\n[[resource]]\nid='board'\nkind='workboard'\nunit='synthetic.service'\n");
  save("fleet.toml","[[machine]]\nid='local'\nlocal='"+file("node.toml")+"'\n");
  run(manager,["account-setup-stdin",root],JSON.stringify({username:"owner",password}));
  save("team-access.json",{...profile,applications:[app]});
  cli("init");
  cli("create","sam","--password-stdin");
  const id=access().accounts[0].id;
  const grant=(...extra)=>cli("grant",id,"alpha","member",scope,...extra);
  assert.throws(()=>grant());
  assert.throws(()=>grant("--product-role","unknown"));
  grant("--product-role","viewer");
  const binding=access().bindings[0].id;
  if(ldap){
    cli("create","ivy","--ldap-entry-uuid",ldap);
    const map=(name,role)=>cli("map-group","openldap",name,"alpha","member",scope,"--product-role",role);
    map(group,"operator");
    assert.equal(sync().granted,1);
    assert.equal(sync().renewed,1);
    const derived=access().bindings.find(b=>b.directory_rule);
    assert.equal(derived.product_role,"operator");
    assert.throws(()=>cli("set-product-role",derived.id,"viewer"));
    map("cn=missing,"+group,"viewer");
    const failure=sync();
    assert.equal(failure.failures,1);
    assert.equal(failure.revoked,1);
    assert.equal(access().bindings[0].id,binding);
    cli("unmap-group",access().authorization.groups.find(g=>g.group_key!==group).id);
    assert.equal(sync().granted,1);
    console.log("PASS OpenLDAP grants, renewal and failed lookups preserve independent manual access");
  }
  const team=start(manager,["serve",root,"--port",String(ma.port)],{SOULSTEADS_MANAGER_HTTPS_ORIGIN:mgr});
  await ready(team,ma);
  fs.mkdirSync(file("gw"),{mode:0o700});
  const key=random();
  save("gw/bootstrap",key+"\n");
  save("gw/policy.json",{routes:{read:{method:"GET",url:"https://example.com/status"},
    extra:{method:"GET",url:"https://example.com/extra"}},agents:{worker:["read","extra"]}});
  const env={GATEWAY_OPERATOR_DB:file("gw/operators.sqlite3"),GATEWAY_ADMIN_KEY_FILE:file("gw/bootstrap"),
    GATEWAY_ADMIN_BIND:host+":"+ga.port,GATEWAY_AGENT_BIND:host+":"+agent.port,SOULSTEADS_WEB_UI:"true"};
  const initial=start(gateway,[file("gw/policy.json")],env);
  await ready(initial,ga);
  async function create(path,token,body){
    const response=await fetch("http://"+host+":"+ga.port+path,{method:"POST",
      headers:{Authorization:"Bearer "+token,"Content-Type":"application/json"},body:JSON.stringify(body)});
    assert.equal(response.status,201,path);
    return response.json().catch(()=>null);
  }
  const owner=await create("/v1/auth/setup",key,{username:"admin",password:random()});
  for(const role of ["viewer","operator"]) await create("/v1/users",owner.token,{username:"sam-"+role,password:random(),role});
  await stop(initial);
  save("gw/manager-auth.json",{manager_origin:mgr,product_origin:origin,client_id,client_secret:secret,
    issuer:profile.audience,team:"alpha",ca_pem:read("tls.crt"),
    principals:["viewer","operator"].map(role=>({subject:id,role,account:"sam-"+role}))});
  save("gw/manager-workloads.required","");
  save("gw/tls.json",{chain:file("server.pem"),private_key:file("server.key"),client_ca:file("ca.pem"),workloads:{[fingerprint]:"worker"}});
  const managed={...env,GATEWAY_HTTPS_ORIGIN:origin};
  const missing=start(gateway,[file("gw/policy.json")],managed);
  await once(missing,"exit");
  assert.match(missing.diagnostic,/requires GATEWAY_TLS_CONFIG/);
  const gw=start(gateway,[file("gw/policy.json")],{...managed,GATEWAY_TLS_CONFIG:file("gw/tls.json")});
  await ready(gw,ga);
  await ready(gw,agent);
  async function agentRequest(route,bearer){
    const req=https.request({...agent,key:read("client.key"),cert:read("client.pem"),ca:read("ca.pem"),
      method:route?"POST":"GET",path:route?"/v1/workload/keys":"/v1/client.py",
      headers:route?{"Content-Type":"application/json"}:{Authorization:"Bearer "+bearer}});
    const reply=once(req,"response");
    req.end(route?JSON.stringify({routes:[route],ttl_seconds:90}):undefined);
    const [response]=await reply;
    const chunks=[];
    for await(const chunk of response) chunks.push(chunk);
    return {status:response.statusCode,key:response.statusCode===201?JSON.parse(Buffer.concat(chunks)).key:undefined};
  }
  const denied=res=>assert([401,403,503].includes(res.status),"unexpected status "+res.status);
  const register=kind=>cli("register-workload",client_id,"alpha",kind,"worker",fingerprint,"--route","read","--route","outside");
  denied(await agentRequest("read"));
  register("agent");
  denied(await agentRequest("extra"));
  denied(await agentRequest("outside"));
  const issued=await agentRequest("read");
  assert.equal(issued.status,201);
  assert.equal((await agentRequest(null,issued.key)).status,200);
  disconnected=true;
  denied(await agentRequest(null,issued.key));
  disconnected=false;
  cli("revoke-workload",access().authorization.workloads[0].id);
  denied(await agentRequest(null,issued.key));
  register("service");
  denied(await agentRequest(null,issued.key));
  assert.equal((await agentRequest("read")).status,201);
  console.log("PASS real Gateway mTLS, intersected policies, Manager outage, revocation and re-registration");
  browser=await chromium.launch({executablePath:process.env.CHROMIUM,chromiumSandbox:true,
    args:["--no-proxy-server","--host-resolver-rules=MAP *.example.test 127.0.0.1"]});
  const context=await browser.newContext({ignoreHTTPSErrors:true});
  const page=await context.newPage();
  const errors=[];
  page.on("pageerror",e=>errors.push(e.message));
  page.setDefaultTimeout(12000);
  const api=async(path,data,status=200)=>{
    const reply=await context.request.post(mgr+"/api/"+path,{headers:{Origin:mgr},data});
    assert.equal(reply.status(),status,path);
    if(status===200) return reply.json();
  };
  const form=async(path,fields)=>{
    // The confidential client never sends browser cookies to a backchannel.
    const req=https.request(mgr+"/api/identity/"+path,{ca:read("tls.crt"),method:"POST",
      headers:{"Content-Type":"application/x-www-form-urlencoded"}});
    const pending=once(req,"response");
    req.end(new URLSearchParams({client_id,client_secret:secret,...fields}).toString());
    const [reply]=await pending;
    const chunks=[];
    for await(const chunk of reply) chunks.push(chunk);
    assert.equal(reply.statusCode,200,path);
    return JSON.parse(Buffer.concat(chunks));
  };
  async function issue(username,pwd,role){
    assert((await api("team/login",{username,password:pwd})).ok);
    const assignment=(await api("team",{op:"session"})).assignments[0];
    assert.equal(assignment.product_role,role);
    const verifier=random();
    const request={response_type:"code",client_id,redirect_uri:app.redirect_uri,code_challenge_method:"S256",
      code_challenge:hash(verifier).toString("base64url"),state:random()};
    const redirect=new URL((await api("team",{op:"authorize",binding:assignment.id,request})).redirect);
    const result=await form("token",{grant_type:"authorization_code",code_verifier:verifier,
      code:redirect.searchParams.get("code"),redirect_uri:app.redirect_uri});
    const inspect=protocol=>form("introspect",{token:result.access_token,...protocol});
    assert.equal((await inspect()).active,false);
    assert.equal((await inspect({role_protocol:"1"})).product_role,role);
    return async()=>assert.equal((await inspect({role_protocol:"1"})).active,false);
  }
  if(ldap){
    const inactive=await issue("ivy",ldapPassword,"operator");
    cli("unmap-group",access().authorization.groups[0].id);
    await inactive();
    await api("team",{op:"session"},401);
    console.log("PASS removal of a directory mapping ends active browser and product access");
  }
  const status=()=>page.evaluate(async()=>(await fetch("/v1/auth/status")).json());
  async function connect(role){
    await page.goto(origin+"/console");
    await page.getByText("Sign in with Agent Manager").click();
    await page.getByText("Direct assignment",{exact:true}).waitFor();
    await page.getByText("Share your account ID, team and role ("+role+") with "+origin+".",{exact:true}).waitFor();
    await page.getByRole("button",{name:"Continue to "+origin,exact:true}).click();
    await page.waitForURL(origin+"/console");
    const state=await status();
    assert.equal(state.role,role);
    assert.equal(state.username,"sam-"+role);
    return state.binding;
  }
  const inactive=await issue("sam",password,"viewer");
  const old=await connect("viewer");
  const admin=await browser.newPage({ignoreHTTPSErrors:true});
  admin.on("pageerror",e=>errors.push(e.message));
  admin.on("dialog",d=>d.accept());
  await admin.goto(mgr+"/");
  await admin.getByLabel("Username",{exact:true}).fill("owner");
  await admin.getByLabel("Password",{exact:true}).fill(password);
  await admin.getByRole("button",{name:"Sign in",exact:true}).click();
  const panel=admin.locator(".team-access");
  const button=name=>panel.getByRole("button",{name,exact:true});
  const field=name=>panel.getByLabel(name,{exact:true});
  const fits=async()=>assert(await admin.evaluate(()=>document.documentElement.scrollWidth<=innerWidth));
  await admin.getByRole("button",{name:"Team access",exact:true}).click();
  await panel.getByText("Accounts and sign-in access").click();
  await panel.getByText("PostgreSQL password",{exact:true}).waitFor();
  await field("Filter accounts and assignments").fill("nobody");
  assert.equal(await panel.locator(".access-grant:visible").count(),0);
  await field("Filter accounts and assignments").fill("sam");
  assert.equal(await panel.locator(".access-grant:visible").count(),1);
  await field("Filter accounts and assignments").clear();
  await button("Applications").click();
  await panel.getByRole("region",{name:"Applications",exact:true}).getByText("privileged · MFA required",{exact:true}).waitFor();
  await admin.setViewportSize({width:375,height:800});
  await fits();
  if(ldap){
    await button("Directory groups").click();
    await field("Directory group").fill(group);
    await field("Group team ID").fill("alpha");
    await field("Group resource or application").selectOption(scope);
    assert.equal(await field("Group product role").inputValue(),"");
    await field("Group product role").selectOption("viewer");
    await button("Map group").click();
    await button("Sync groups now").click();
    await panel.getByText(/Refresh complete/).waitFor();
    await panel.getByRole("region",{name:"Directory groups",exact:true}).getByText("1 assigned",{exact:true}).waitFor();
    await fits();
    await button("Remove mapping").click();
    await panel.getByText("No mappings",{exact:true}).waitFor();
    assert.equal(access().authorization.groups.length,0);
  }
  await button("Agents and services").click();
  await panel.getByText("Client certificate · SHA-256").click();
  await panel.getByText(fingerprint,{exact:true}).waitFor();
  await fits();
  await button("Revoke identity").click();
  await panel.getByText("Access updated.",{exact:true}).waitFor();
  await button("Revoke identity").waitFor({state:"detached"});
  assert.equal(access().authorization.workloads.length,0);
  await field("Workload team").fill("alpha");
  await field("Identity type").selectOption("service");
  await field("Gateway workload name").fill("worker");
  await field("Certificate fingerprint (SHA-256)").fill(fingerprint);
  await field("Allowed routes (comma separated)").fill("read");
  await button("Register identity").click();
  await panel.getByText("Registered",{exact:true}).waitFor();
  assert.equal((await agentRequest("read")).status,201);
  await button("People and roles").click();
  await fits();
  await admin.setViewportSize({width:1280,height:900});
  console.log("PASS owner access page, search, mobile group and certificate management and live reauthorization");
  await admin.getByRole("button",{name:"Settings",exact:true}).click();
  await panel.getByText("Accounts and sign-in access").click();
  await admin.getByLabel("New product role for sam · alpha · app:gateway · viewer").selectOption("operator");
  await admin.getByRole("button",{name:"Change product role"}).click();
  await admin.getByLabel("New product role for sam · alpha · app:gateway · operator").waitFor();
  await admin.close();
  await inactive();
  await api("team",{op:"session"},401);
  const stale=await page.evaluate(async token=>(await fetch("/v1/console/inventory",
    {headers:{Authorization:"Bearer "+token}})).status,old);
  assert([401,403].includes(stale));
  await issue("sam",password,"operator");
  await connect("operator");
  cli("set-product-role",access().bindings[0].id,"privileged");
  assert((await api("team/login",{username:"sam",password})).enroll);
  assert.deepEqual(errors,[]);
  console.log("PASS browser role change, old-client denial, terminated sessions and MFA on selected roles");
}
test().catch(e=>{
  console.error("Authorization check failed",e.stack?.split("\n").slice(0,6).join("\n"));
  process.exitCode=1;
}).finally(async()=>{
  await browser?.close();
  for(const p of children.reverse()) await stop(p);
  for(const s of listeners){s.close();s.closeAllConnections();}
  fs.rmSync(root,{recursive:true,force:true});
});
