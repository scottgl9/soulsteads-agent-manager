const assert=require("node:assert/strict");
const {selectedArtifacts,verify}=require("./managed-lineup-provenance.cjs");
const full=selectedArtifacts(false,["gateway","router","python","native","forge"]);
assert.deepEqual(Object.keys(full),["manager","workboard","messaging","acp-fixture","gateway","router","skillstore-python-src","skillstore-native","forge"]);
assert.deepEqual(selectedArtifacts(true,[]),{manager:"manager",workboard:"workboard"});
assert.deepEqual(selectedArtifacts(true,["native"]),{manager:"manager",workboard:"workboard","skillstore-python-src":"skillstore","skillstore-native":"skillstore"});
assert.throws(()=>selectedArtifacts(true,["native","native"]));
assert.throws(()=>selectedArtifacts(false,["unknown"]));
const make=sel=>({schema_version:1,revisions:Object.fromEntries([...new Set(Object.values(sel))].map(x=>[x,"a".repeat(40)])),artifacts:Object.fromEntries(Object.keys(sel).map(x=>[x,"b".repeat(64)]))});
const expected=make(full),options={boardOnly:false,consoles:["gateway"],login:"password",browserTls:"fixture-exception"};
const receipt=verify(expected,structuredClone(expected),full,options);
assert.equal(receipt.kind,"lineup-input-observation");
assert.deepEqual(receipt.options,options);
let p=structuredClone(expected);p.revisions.manager="c".repeat(40);assert.throws(()=>verify(expected,p,full,options),/revision mismatch/);
p=structuredClone(expected);p.artifacts["acp-fixture"]="c".repeat(64);assert.throws(()=>verify(expected,p,full,options),/artifact mismatch/);
p=structuredClone(expected);delete p.artifacts["skillstore-python-src"];assert.throws(()=>verify(expected,p,full,options),/keys/);
p=structuredClone(expected);p.artifacts.extra="b".repeat(64);assert.throws(()=>verify(expected,p,full,options),/keys/);
p=structuredClone(expected);p.revisions.manager="latest";assert.throws(()=>verify(expected,p,full,options),/revision/);
p=structuredClone(expected);p.artifacts.manager="not-digest";assert.throws(()=>verify(expected,p,full,options),/digest/);
p=structuredClone(expected);p.schema_version=2;assert.throws(()=>verify(expected,p,full,options),/schema/);
assert.throws(()=>verify(null,expected,full,options),/object/);
const partial=selectedArtifacts(true,[]);assert.equal(verify(make(partial),make(partial),partial,{boardOnly:true}).kind,"lineup-input-observation");
console.log("PASS pure synthetic managed-lineup provenance metadata assertions");

 // Exercise the actual runner prefix using only stubbed process/filesystem.
 // Stop at the observation boundary, before profile read, child execution or browser
 // import. No credential from the real process or filesystem is read by this fixture.
const vm=require("node:vm");
const lineupSource=require("node:fs").readFileSync(require("node:path").join(__dirname,"managed-lineup.cjs"),"utf8");
function custody(env, expectedLogin, valid=true, totp=false) {
  const stop=new Error("stubbed observation boundary");
  const fakeEnv={UNRELATED_FIXTURE_FLAG:"retained",...env};
  const fakeProcess={env:fakeEnv,argv:["node","fixture","unused-profile","--board-only","--qualification-manifest=unused-manifest"]};
  if(totp) fakeProcess.argv.push("--totp");
  let observed=false;
  const fakeRequire=name=>{
    if(name==="node:fs") return {readFileSync(){throw new Error("profile read before receipt");}};
    if(name==="node:child_process") return {
      spawn(){throw new Error("unexpected target process");},
      execFileSync(){throw new Error("unexpected metadata subprocess");}
    };
    if(name==="playwright") throw new Error("browser import before receipt");
    if(name==="./managed-lineup-provenance.cjs") return {observe(args) {
      observed=true;
      for(const key of ["TEAM_LDAP_UUID","TEAM_LDAP_PASSWORD","FORGE_TEST_DATABASE_URL"]) {
        assert.equal(Object.hasOwn(fakeEnv,key),false,key+" remained in child environment");
      }
      assert.equal(fakeEnv.UNRELATED_FIXTURE_FLAG,"retained");
      assert.equal(args.options.login,expectedLogin);
      assert.equal(args.options.totp,totp);
      assert.equal(args.expectedPath,"unused-manifest");
      throw stop;
    }};
    assert.ok(name.startsWith("node:"),"unexpected module");
    return require(name);
  };
  assert.throws(()=>new vm.Script(lineupSource).runInNewContext({
    require:fakeRequire, process:fakeProcess, __dirname, console
  }),valid?error=>error===stop:/Set both TEAM_LDAP_UUID and TEAM_LDAP_PASSWORD/);
  assert.equal(observed,valid);
  for(const key of ["TEAM_LDAP_UUID","TEAM_LDAP_PASSWORD","FORGE_TEST_DATABASE_URL"]) assert.equal(Object.hasOwn(fakeEnv,key),false);
}
custody({TEAM_LDAP_UUID:"synthetic-uuid",TEAM_LDAP_PASSWORD:"synthetic-password",FORGE_TEST_DATABASE_URL:"synthetic-database-url"},"ldaps");
custody({FORGE_TEST_DATABASE_URL:"synthetic-database-url"},"password");
custody({},"password",true,true);
custody({TEAM_LDAP_UUID:"synthetic-uuid"},"ldaps",false);
console.log("PASS managed-lineup prefix credential custody controls (stubbed observation)");
