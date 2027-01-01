// Bind the disposable lineup to independently supplied artifact evidence.
// This records observation, not a proof that a binary was built from its named source.
const assert = require("node:assert/strict");
const fs = require("node:fs");
const {join, relative} = require("node:path");
const {createHash} = require("node:crypto");
const {execFileSync} = require("node:child_process");

const repos = {
  manager:"soulsteads-agent-manager", workboard:"soulsteads-agent-workboard",
  messaging:"soulsteads-agent-messaging", gateway:"soulsteads-agent-gateway",
  router:"soulsteads-model-router", skillstore:"soulsteads-agent-skillstore",
  forge:"soulsteads-agent-forge"
};

function selectedArtifacts(boardOnly, names) {
  assert.ok(Array.isArray(names) && new Set(names).size === names.length &&
    names.every(n=>["gateway","router","python","native","forge"].includes(n)),
    "invalid or duplicate console selection");
  const selected = {manager:"manager", workboard:"workboard"};
  if (!boardOnly) Object.assign(selected,{messaging:"messaging", "acp-fixture":"messaging"});
  for (const name of names) {
    if (name==="python" || name==="native") {
      selected["skillstore-python-src"]="skillstore";
      if(name==="native") selected["skillstore-native"]="skillstore";
    } else selected[name]=name;
  }
  return selected;
}

function keys(value, expected, label) {
  assert.ok(value && typeof value==="object" && !Array.isArray(value), label+" must be an object");
  assert.deepEqual(Object.keys(value).sort(), [...expected].sort(), label+" keys");
}
function verify(expected, observed, selected, options) {
  const sources = [...new Set(Object.values(selected))];
  const artifacts = Object.keys(selected);
  for (const [label,data] of [["expected",expected],["observed",observed]]) {
    keys(data,["schema_version","revisions","artifacts"],label);
    assert.equal(data.schema_version,1,label+" schema");
    keys(data.revisions,sources,label+" revisions");
    keys(data.artifacts,artifacts,label+" artifacts");
    for(const source of sources) assert.match(data.revisions[source],/^[0-9a-f]{40}$/,label+" revision "+source);
    for(const artifact of artifacts) assert.match(data.artifacts[artifact],/^[0-9a-f]{64}$/,label+" digest "+artifact);
  }
  for(const source of sources) assert.equal(observed.revisions[source],expected.revisions[source],source+" revision mismatch");
  for(const artifact of artifacts) assert.equal(observed.artifacts[artifact],expected.artifacts[artifact],artifact+" artifact mismatch");
  return {kind:"lineup-input-observation",schema_version:1,options,revisions:observed.revisions,artifacts:observed.artifacts};
}
function fileDigest(path) {
  assert.ok(fs.statSync(path).isFile(),"expected regular artifact");
  const fd=fs.openSync(path,"r");
  const hash=createHash("sha256"), buffer=Buffer.alloc(1024*1024);
  try {
    let count;
    while ((count=fs.readSync(fd,buffer,0,buffer.length,null))!==0) hash.update(buffer.subarray(0,count));
    return hash.digest("hex");
  } finally {fs.closeSync(fd);}
}
function treeDigest(root) {
  const entries=[];
  function visit(dir) {
    for (const name of fs.readdirSync(dir).sort()) {
      const path=join(dir,name), stat=fs.lstatSync(path);
      if (stat.isDirectory()) visit(path);
      else {
        assert.ok(stat.isFile(),"Python source contains non-regular entry");
        entries.push([relative(root,path).split(require("node:path").sep).join("/"),fileDigest(path)]);
      }
    }
  }
  assert.ok(fs.lstatSync(root).isDirectory(),"expected Python source directory");
  visit(root);
  assert.ok(entries.length,"Python source directory is empty");
  return createHash("sha256").update(JSON.stringify(entries)).digest("hex");
}
function revision(root) {
  const git = (...args) => execFileSync("git",["--no-optional-locks","-c","core.fsmonitor=false","-C",root,...args],{
    encoding:"utf8",stdio:["ignore","pipe","pipe"],timeout:10000
  }).trim();
  assert.equal(fs.realpathSync(git("rev-parse","--show-toplevel")),fs.realpathSync(root),"source checkout root mismatch");
  assert.equal(git("status","--porcelain=v1","--untracked-files=all"),"","source checkout has uncommitted changes");
  return git("rev-parse","--verify","HEAD");
}
function observe({binaries,manager,board,chat,fixture,boardOnly,names,expectedPath,options}) {
  const selected=selectedArtifacts(boardOnly,names);
  assert.ok(expectedPath,"--qualification-manifest=<expected.json> is required");
  const expected=JSON.parse(fs.readFileSync(expectedPath,"utf8"));
  verify(expected,expected,selected,options); // Validate before observing any source or artifacts.
  const paths={
    manager,workboard:board,messaging:chat,"acp-fixture":fixture,
    gateway:join(binaries,repos.gateway,"target/debug/soulsteads-agent-gateway"),
    router:join(binaries,repos.router,"target/debug/soulsteads-router"),
    forge:join(binaries,repos.forge,"target/debug/soulsteads-forge"),
    "skillstore-native":join(binaries,repos.skillstore,"rust/target/debug/skillstore-rust"),
    "skillstore-python-src":join(binaries,repos.skillstore,"src")
  };
  const observed={schema_version:1,revisions:{},artifacts:{}};
  for(const name of Object.keys(selected)) {
    const source=selected[name];
    if(!Object.hasOwn(observed.revisions,source)) observed.revisions[source]=revision(join(binaries,repos[source]));
    observed.artifacts[name]=name==="skillstore-python-src"?treeDigest(paths[name]):fileDigest(paths[name]);
  }
  return verify(expected,observed,selected,options);
}
module.exports={observe,selectedArtifacts,verify};
