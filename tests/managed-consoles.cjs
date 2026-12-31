// Product-specific setup and assertions for the disposable managed lineup.
const assert = require("node:assert/strict");
const fs = require("node:fs");
const {join} = require("node:path");
const {randomBytes} = require("node:crypto");

exports.prepare = async function({root, binaries, proxy, port, run, save, start, ready, stop, names}) {
  const products = [];
  for (const name of names) {
    const target = {host:"127.0.0.1",port:await port()};
    const origin = await proxy(name + ".example.test", target);
    const directory = join(root, name);
    const secret = () => randomBytes(32).toString("hex");
    const file = path => join(directory,path);
    const product = {name, origin, home:"/", account:"alex"};
    const launch = async (bin,args,env) => {
      const child = start(bin,args,env);
      await ready(child,target);
      // Forge binds its port before preparing its workflow database.
      // Require a real HTTP response before starting a browser session.
      const status = await new Promise((resolve,reject)=>{
        const check = require("node:http").get({...target,path:product.home,
          headers:{Host:new URL(origin).host}},res=>{res.resume();resolve(res.statusCode);});
        check.setTimeout(45000,()=>check.destroy(new Error("Startup timed out")));
        check.on("error",reject);
      }).catch(error=>{
        const output = (child.diagnostic||"").replace(/postgres(ql)?:\/\/[^\s]+/g,"[database]");
        throw new Error(name+" startup "+error.message+" "+output.slice(-500));
      });
      assert.equal(status,200,name+" ready");
      product.child=child;
    };
    const bind = String(target.port);
    if (name === "gateway") {
      product.home = "/console";
      const bin = join(binaries,"soulsteads-agent-gateway/target/debug/soulsteads-agent-gateway");
      fs.mkdirSync(directory);
      const bootstrap = secret();
      save("gateway/bootstrap",bootstrap+"\n");
      save("gateway/config.json",{
        routes:{"fixture-read":{method:"GET",url:"https://example.com/status"}},
        agents:{"fixture-agent":["fixture-read"]}
      });
      const args = [file("config.json")];
      const env = {GATEWAY_OPERATOR_DB:file("operator.sqlite3"),GATEWAY_ADMIN_KEY_FILE:file("bootstrap"),
        GATEWAY_ADMIN_BIND:"127.0.0.1:"+bind,GATEWAY_AGENT_BIND:"127.0.0.1:0"};
      const initial = start(bin,args,env);
      await ready(initial,target);
      const create = async (path,token,data) => {
        const response = await fetch("http://127.0.0.1:"+bind+path,{method:"POST",
          headers:{Authorization:"Bearer "+token,"Content-Type":"application/json"},body:JSON.stringify(data)});
        assert.equal(response.status,201,"Gateway provisioning "+path+" returned "+response.status);
        return response.json().catch(()=>null);
      };
      const admin = await create("/v1/auth/setup",bootstrap,{username:"admin",password:secret()});
      await create("/v1/users",admin.token,{username:"alex",password:secret(),role:"viewer"});
      await stop(initial);
      product.launch = () => launch(bin,args,{...env,GATEWAY_HTTPS_ORIGIN:origin});
      product.verify = async (request,page) => {
        const {value} = await request("/v1/auth/status");
        assert.equal(value.mode,"manager");
        assert.equal(value.role,"viewer");
        assert.equal(value.username,"alex");
        const headers = {Authorization:"Bearer "+value.binding};
        assert.equal((await request("/v1/console/inventory","GET",undefined,headers)).status,200);
        assert.equal((await request("/v1/users","GET",undefined,headers)).status,403);
        assert.equal((await request("/v1/auth/login","POST",{})).status,403);
        await page.locator("#lock").waitFor({state:"visible"});
        return () => request("/v1/auth/session","DELETE",undefined,headers);
      };
    } else if (name === "router") {
      const bin = join(binaries,"soulsteads-model-router/target/debug/soulsteads-router");
      product.home = "/dashboard";
      run(bin,["dashboard","setup-owner-stdin",directory],JSON.stringify({username:"alex",password:secret()}));
      save("router.key",secret());
      save("policy.yaml",[
        "bind: 127.0.0.1","listener_mode: loopback","port: "+await port(),
        "refresh_seconds: 3600","affinity_lease_seconds: 60","codex: {enabled: false, alias: fixture-cloud}",
        "credentials:", "  - {name: operator, key_file: "+join(root,"router.key")+", aliases: [local-chat], class: test, operator: true}",
        "routes:","  - {name: local, kind: local, base_url: 'http://127.0.0.1:1/v1', model: example, safe_concurrency: 1, context_limit: 1024, adapter_version: fixture, capabilities: [text], enabled: true}",
        "aliases:", "  local-chat: {context_limit: 1024, capabilities: [text], routes: [{route: local, priority: 1}]}",""
      ].join("\n"));
      product.launch = () => launch(bin,["./policy.yaml"],{SOULSTEADS_ROUTER_DASHBOARD_PORT:bind,
        SOULSTEADS_ROUTER_DASHBOARD_STATE_DIR:directory,SOULSTEADS_ROUTER_DASHBOARD_ORIGIN:origin});
      product.verify = async request => {
        assert.equal((await request("/dashboard/status")).status,200);
        assert.equal((await request("/dashboard/login","POST",{})).status,403);
        assert.equal((await request("/dashboard/login/key","POST",{})).status,403);
        assert.equal((await request("/dashboard/account/credentials","POST",{})).status,403);
        return () => request("/dashboard/logout","POST",{});
      };
    } else if (name === "python" || name === "native") {
      const repo = join(binaries,"soulsteads-agent-skillstore");
      const python = join(repo,"src");
      const setup = args => run("env",["PYTHONPATH="+python,"python3","-m","skillstore",...args]);
      setup(["init",directory,"--reviewer","alex"]);
      for(const kind of ["human","agent"]) {
        setup(["--store",directory,"--kind",kind,"token",kind==="human"?"alex":"machine",
          "--token-file",join(root,name+"-"+kind)]);
      }
      const args = ["--store",directory,"serve","--host","127.0.0.1","--port",bind,"--private-read"];
      const env = {SKILLSTORE_HTTPS_ORIGIN:origin,PYTHONPATH:python};
      product.launch = () => name==="python" ? launch("python3",["-m","skillstore",...args],env)
        : launch(join(repo,"rust/target/debug/skillstore-rust"),args,env);
      product.verify = async (request,page) => {
        const selector = await page.locator("html").getAttribute("data-manager");
        assert.match(selector,/^[a-zA-Z0-9_-]{32}$/);
        const headers = {"X-Skillstore-Session":selector};
        const rpc = {method:"info",params:{}};
        assert.equal((await request("/v1/browser/rpc","POST",rpc,headers)).status,200);
        assert.equal((await request("/v1/browser/session","POST",{},{"X-Skillstore-Session":"connect"})).status,403);
        assert.equal((await request("/v1/browser/rpc","POST",rpc,{"X-Skillstore-Session":"other"})).status,403);
        for(const kind of ["human","agent"]) {
          const token = fs.readFileSync(join(root,name+"-"+kind),"utf8").trim();
          const res = await fetch("http://127.0.0.1:"+bind+"/v1/rpc",{method:"POST",
            headers:{Authorization:"Bearer "+token,"Content-Type":"application/json"},body:JSON.stringify(rpc)});
          assert.equal(res.status,kind==="human"?403:200);
        }
        await page.locator("#disconnect").waitFor({state:"visible"});
        return () => request("/v1/browser/logout","POST",{},headers);
      };
    } else if (name === "forge") {
      assert.ok(process.env.FORGE_TEST_DATABASE_URL,"Set FORGE_TEST_DATABASE_URL to an empty disposable database");
      const bin = join(binaries,"soulsteads-agent-forge/target/debug/soulsteads-forge");
      run(bin,["--home",directory,"init"]);
      const config = JSON.parse(fs.readFileSync(file("config.json")));
      config.actors.alex = {token:secret(),capabilities:["read"],types:[]};
      save("forge/config.json",config);
      product.launch = () => launch(bin,["--home",directory,"serve","--host","127.0.0.1","--port",bind],
        {SOULSTEADS_FORGE_HTTPS_ORIGIN:origin,FORGE_DATABASE_URL:process.env.FORGE_TEST_DATABASE_URL});
      product.verify = async (request,page) => {
        const {value} = await request("/api/browser/account");
        assert.equal(value.mode,"manager");
        const headers = {Authorization:"ForgeSession "+value.binding};
        const snapshot = await request("/api","POST",{method:"snapshot",params:{}},headers);
        assert.equal(snapshot.status,200);
        assert.equal(snapshot.value.ok,true);
        const denied = await request("/api","POST",{method:"register",
          params:{work_id:"example",definition:{type:"echo",input:{text:"test"}}}},headers);
        assert.equal(denied.status,403);
        assert.equal(denied.value.ok,false);
        assert.match(denied.value.error,/authority|capability|permission|register/i);
        assert.equal((await request("/api/browser/session","POST",{})).status,403);
        assert.equal((await request("/api/browser/account/login","POST",{})).status,403);
        await page.locator("#sign-out").waitFor({state:"visible"});
        return () => request("/api/browser/session","DELETE",undefined,headers);
      };
    } else throw Error("Unknown product "+name);
    products.push(product);
  }
  return products;
};
