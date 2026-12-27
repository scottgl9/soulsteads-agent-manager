// Real Manager and Messaging processes with a disposable Workspace and backend fixture.
const assert = require('node:assert/strict');
const {spawn, execFileSync} = require('node:child_process');
const {once} = require('node:events');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const net = require('node:net');
const {randomBytes} = require('node:crypto');
const {chromium} = require('playwright');
const manager = path.resolve(process.env.MANAGER_BIN || 'target/debug/soulsteads-agent-manager');
const messaging = path.resolve(process.env.MESSAGING_BIN);
const fixtures = path.resolve('../soulsteads-agent-messaging/tests/fixtures');
const root = fs.mkdtempSync(path.join(os.tmpdir(), 'manager-messaging-'));
fs.chmodSync(root, 0o700);
const setup = path.join(root, 'prepared'), home = path.join(root, 'manager'), bin = path.join(root, 'bin');
fs.mkdirSync(home, {mode:0o700}); fs.mkdirSync(bin, {mode:0o700});
fs.copyFileSync(path.join(fixtures, 'workspace-quickstart-codex.py'), path.join(bin, 'codex'));
fs.chmodSync(path.join(bin, 'codex'), 0o700);
const env = {HOME:root, PATH:`${bin}:/usr/bin:/bin`, TMPDIR:root};
const write = (name, text) => fs.writeFileSync(path.join(home, name), text, {mode:0o600});
const pause = ms => new Promise(resolve => setTimeout(resolve, ms));
const children = [];
let browser;
async function freePort() {
  const server = net.createServer().listen(0, '127.0.0.1'); await once(server, 'listening');
  const port = server.address().port; server.close(); await once(server, 'close'); return port;
}
function start(binary, args, cwd) {
  const child = spawn(binary, args, {cwd, env, stdio:['ignore','pipe','pipe']});
  children.push(child); child.stderr.resume(); return child;
}
async function stop(child) {
  if (child.exitCode !== null || child.signalCode !== null) return;
  const done = once(child, 'exit'); child.kill('SIGTERM'); await done;
}
async function main() {
  const port = await freePort(), managerPort = await freePort();
  const workspaceOrigin = `http://127.0.0.1:${port}`, managerOrigin = `http://127.0.0.1:${managerPort}`;
  execFileSync(messaging, ['workspace','setup','--prepare','--directory',setup,'--backend','codex','--port',String(port)], {env, cwd:root, stdio:'pipe'});
  const code = execFileSync('python3', [path.join(fixtures, 'workspace-owner-enrollment-pty.py'), messaging, path.join(setup,'workspace')], {env, encoding:'utf8'}).trim();
  assert.match(code, /^swe_/);
  const messageProcess = start(messaging, ['--serve','--config',path.join(setup,'workspace.json')], setup);
  messageProcess.stdout.resume();
  let ready = false;
  for (let i=0; i<100 && !ready; i++) {
    assert.equal(messageProcess.exitCode, null);
    try { ready = (await fetch(workspaceOrigin + '/login', {redirect:'manual'})).ok; } catch {}
    if (!ready) await pause(80);
  }
  assert(ready);
  const key = randomBytes(32).toString('hex');
  write('key',key); write('owner-setup-required','');
  write('node.toml', `id='local'\n[[resource]]\nid='console'\nkind='manager'\nport=${managerPort}\n`);
  write('fleet.toml', `[[machine]]\nid='local'\nlocal='${home}/node.toml'\n`);
  let managerProcess = start(manager, ['serve',home,'--port',String(managerPort)], home);
  await once(managerProcess.stdout, 'data');
  browser = await chromium.launch({executablePath:process.env.CHROMIUM, chromiumSandbox:process.env.CHROMIUM_NO_SANDBOX !== '1', env});
  const context = await browser.newContext({viewport:{width:411,height:814}});
  await context.route('**/*', route => [managerOrigin, workspaceOrigin].includes(new URL(route.request().url()).origin) ? route.continue() : route.abort());
  const page = await context.newPage(); page.setDefaultTimeout(10000);
  const errors=[]; page.on('pageerror', e=>errors.push(e.message));
  const pass='disposable manager password 12345';
  await page.goto(managerOrigin);
  await page.getByLabel('Private setup key').fill(key);
  await page.getByLabel('Username',{exact:true}).fill('manager-owner');
  await page.getByLabel('Password',{exact:true}).fill(pass);
  await page.getByRole('button',{name:'Create account',exact:true}).click();
  await page.getByRole('heading',{name:'Sign in',exact:true}).waitFor(); await pause(600);
  async function signIn() {
    await page.getByLabel('Username',{exact:true}).fill('manager-owner');
    await page.getByLabel('Password',{exact:true}).fill(pass);
    await page.getByRole('button',{name:'Sign in',exact:true}).click();
    await page.locator('#shell').waitFor({state:'visible'});
  }
  await signIn();
  await page.getByRole('button',{name:'Connect Messaging',exact:true}).click();
  await page.getByLabel('Resource ID',{exact:true}).fill('chat');
  await page.getByLabel('Component type',{exact:true}).selectOption('messaging');
  await page.getByLabel('Local TCP port (optional)',{exact:true}).fill(String(port));
  await page.getByRole('button',{name:'Add local component',exact:true}).click();
  await page.getByText(/Component saved/).waitFor();
  await page.getByLabel('Application machine ID',{exact:true}).fill('local');
  await page.getByLabel('Application resource ID',{exact:true}).fill('chat');
  await page.getByLabel('Application name',{exact:true}).fill('Workspace');
  await page.getByLabel('Application URL',{exact:true}).fill(workspaceOrigin + '/');
  await page.getByRole('button',{name:'Add application',exact:true}).click();
  await page.getByText(/Application saved/).waitFor();
  assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth),true);
  if (process.env.MANAGER_SCREENSHOT) await page.screenshot({path:process.env.MANAGER_SCREENSHOT, fullPage:true});
  await stop(managerProcess);
  managerProcess = start(manager, ['serve',home,'--port',String(managerPort)], home); await once(managerProcess.stdout,'data');
  await page.goto(managerOrigin); await signIn();
  await page.getByRole('button',{name:'Menu',exact:true}).click();
  await page.getByRole('button',{name:'Applications',exact:true}).click();
  const [workspace] = await Promise.all([context.waitForEvent('page'), page.getByRole('link',{name:/Open Workspace/}).click()]);
  workspace.setDefaultTimeout(10000);
  workspace.on('pageerror', e=>errors.push(e.message));
  await workspace.getByRole('heading',{name:'Create the first owner account',exact:true}).waitFor();
  await workspace.getByLabel('One-time enrollment code',{exact:true}).fill(code);
  await workspace.getByLabel('Username',{exact:true}).fill('workspace-owner');
  await workspace.getByLabel('Password',{exact:true}).fill('disposable workspace password 12345');
  await workspace.getByRole('button',{name:'Create account',exact:true}).click();
  await pause(600);
  await workspace.getByLabel('Username',{exact:true}).fill('workspace-owner');
  await workspace.getByLabel('Password',{exact:true}).fill('disposable workspace password 12345');
  await workspace.getByRole('button',{name:'Sign in',exact:true}).click();
  await workspace.getByRole('button',{name:'Sign out',exact:true}).waitFor();
  assert.equal(await workspace.evaluate(async()=> (await fetch('/api/workspace',{credentials:'same-origin'})).status),200);
  assert.deepEqual(errors, []);
  console.log('Real Manager → Messaging Workspace enrollment and sign-in passed at mobile width.');
}
main().finally(async()=>{
  await browser?.close();
  for (const child of children) await stop(child);
  fs.rmSync(root,{recursive:true,force:true});
}).catch(error=>{console.error(error);process.exitCode=1});
