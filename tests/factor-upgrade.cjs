// Use empty, disposable PostgreSQL schemas, one per supported upgrade path.
const assert = require("node:assert/strict");
const fs = require("node:fs");
const {join, resolve} = require("node:path");
const {randomBytes, randomUUID} = require("node:crypto");
const {execFileSync, spawnSync} = require("node:child_process");
const {Client} = require("pg");
const [bin, v1, v2, v3] = process.argv.slice(2);
const sql = file => fs.readFileSync(join(__dirname,"../src/identity",file),"utf8");

async function check(version, file) {
  const profile = JSON.parse(fs.readFileSync(file));
  const db = new Client({...profile.postgres,user:"soulsteads_identity",
    options:"-c search_path=soulsteads_identity",ssl:{ca:profile.postgres.ca_pem}});
  const root = fs.mkdtempSync(join(require("node:os").tmpdir(),"manager-upgrade-"));
  const cli = (...args)=>spawnSync(resolve(bin),["team",root,...args],{encoding:"utf8"});
  try {
    const owner = {username:"owner",password:randomBytes(24).toString("hex")};
    execFileSync(resolve(bin),["account-setup-stdin",root],{input:JSON.stringify(owner)});
    fs.writeFileSync(join(root,"team-access.json"), JSON.stringify(profile),{mode:0o600});
    await db.connect();
    assert.equal((await db.query("SELECT 1 FROM pg_tables WHERE schemaname=current_schema()")).rowCount,0);
    await db.query("BEGIN");
    await db.query(sql("schema.sql"));
    await db.query("INSERT INTO schema_version VALUES (1,$1)",[profile.audience]);
    if (version>=2) await db.query(sql("providers.sql"));
    if (version>=3) await db.query(sql("factors.sql"));
    const id = randomUUID(), binding = randomUUID(), digest = randomBytes(32);
    await db.query("INSERT INTO accounts(id,username,ldap_uuid) VALUES ($1,'user1',$2)",[id,randomUUID()]);
    await db.query("INSERT INTO resources VALUES ($1,'app:board','alpha')",[profile.audience]);
    await db.query("INSERT INTO bindings VALUES ($1,$2,$3,'app:board','alpha','member',repeat('0',64))",
      [binding,id,profile.audience]);
    await db.query("INSERT INTO sessions(digest,audience,account,revision,expires_at"+(version>=2?",provider_tag":"")+") VALUES ($1,$2,$3,1,now()+interval '1 hour'"+
      (version>=2?",'fixture'":"") + ")",[digest,profile.audience,id]);
    await db.query("INSERT INTO product_access VALUES ($1,$2,$3,NULL,now()+interval '10 minutes')",
      [randomBytes(32),digest,binding]);
    await db.query("COMMIT");
    assert.notEqual(cli("list").status,0);
    assert.equal(cli("upgrade").status,0);
    assert.notEqual(cli("upgrade").status,0);
    const entry = JSON.parse(cli("list").stdout);
    assert(entry.id===id && entry.enabled && !entry.totp && entry.passkeys===0);
    assert.equal((await db.query("SELECT id FROM bindings WHERE account=$1",[id])).rows[0].id,binding);
    assert.equal((await db.query("SELECT 1 FROM sessions")).rowCount,0);
    assert.equal((await db.query("SELECT 1 FROM product_access")).rowCount,0);
    assert.equal((await db.query("SELECT version FROM schema_version")).rows[0].version,4);
    console.log("PASS v"+version+" upgrade preserves identity and bindings and terminates sessions and tokens");
  } finally {
    await db.end();
    fs.rmSync(root,{recursive:true,force:true});
  }
}
check(1,v1).then(()=>check(2,v2)).then(()=>v3 && check(3,v3)).catch(error=>{
  console.error("Upgrade check failed",error.code||error.name,error.stack?.split("\n").find(l=>l.includes("factor-upgrade.cjs")));
  process.exitCode=1;
});
