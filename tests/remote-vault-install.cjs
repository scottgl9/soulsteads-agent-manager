// Invoked only by remote-install.py against its disposable loopback OpenSSH peer.
const assert = require('node:assert/strict');
const {readFileSync} = require('node:fs');
const {chromium} = require('playwright');
const [origin, keyFile] = process.argv.slice(2);
(async () => {
  const browser = await chromium.launch({executablePath:process.env.CHROMIUM, chromiumSandbox:process.env.CHROMIUM_NO_SANDBOX !== '1'});
  try {
    const page = await browser.newPage({viewport:{width:390,height:820}});
    page.setDefaultTimeout(30000);
    await page.route('**/*', route => new URL(route.request().url()).origin === origin ? route.continue() : route.abort());
    const errors=[]; page.on('pageerror', e=>errors.push(e.message));
    const button=(name, scope=page)=>scope.getByRole('button',{name,exact:true});
    const vault=page.locator('#view-vault');
    const dialog=page.getByRole('dialog');
    const go=async name => {
      const menu=button('Menu');
      if (await menu.isVisible() && await menu.getAttribute('aria-expanded') === 'false') await menu.click();
      await button(name).click();
      await page.getByRole('heading',{name,exact:true}).first().waitFor();
    };
    await page.goto(origin);
    await page.getByLabel('Username',{exact:true}).fill('fixture-owner');
    await page.getByLabel('Password',{exact:true}).fill('disposable remote password 12345');
    await button('Sign in').click();
    await page.locator('#shell').waitFor({state:'visible'});
    await go('Vault');
    await vault.getByLabel('Vault passphrase').fill('disposable vault passphrase 12345');
    await button('Create vault',vault).click();
    await page.getByText('Vault created and unlocked.',{exact:true}).waitFor();
    await button('Add credential',vault).click();
    await dialog.getByLabel('Credential name').fill('Disposable SSH key');
    await dialog.getByLabel('Credential type').selectOption('ssh_private_key');
    await dialog.getByLabel('SSH private key',{exact:true}).evaluate((node,key) => {
      const data=new DataTransfer(); data.setData('text/plain',key);
      const event=new Event('paste',{bubbles:true,cancelable:true});
      Object.defineProperty(event,'clipboardData',{value:data}); node.dispatchEvent(event);
    },readFileSync(keyFile,'utf8'));
    await button('Save credential',dialog).click();
    await page.getByText('Credential added.',{exact:true}).waitFor();
    await button('Review binding',vault).click();
    await dialog.getByLabel('SSH credential').selectOption({index:1});
    await dialog.getByLabel('I reviewed this machine and its SSH identity.').check();
    await button('Approve SSH binding',dialog).click();
    await page.getByText('SSH binding approved.',{exact:true}).waitFor();
    await go('Software');
    const filters=page.getByRole('button',{name:/^Filters/});
    if (await filters.getAttribute('aria-expanded') === 'false') await filters.click();
    await page.locator('#machine option[value="remote"]').waitFor({state:'attached'});
    await page.getByLabel('Machine',{exact:true}).selectOption('remote');
    await button('Refresh').click();
    await button('Check SSH Messaging install').waitFor({state:'visible'});
    await page.waitForFunction(() => !document.querySelector('#refresh').disabled);
    assert.equal(await button('Check SSH Messaging install').isEnabled(),true);
    await button('Check SSH Messaging install').click();
    await button('Review Messaging installation').click();
    await button('Confirm Messaging installation').click();
    await page.getByText(/Messaging binary and receipt verified/).waitFor();
    await go('Vault');
    await button('Lock vault',vault).click();
    await button('Lock vault',dialog).click();
    await go('Software');
    await page.getByText(/Unlock Vault/).first().waitFor();
    assert.equal((await page.locator('body').innerText()).includes('BEGIN OPENSSH PRIVATE KEY'),false);
    assert.deepEqual(errors,[]);
    console.log('Vault-backed SSH approval, reviewed installation and lock passed.');
  } finally { await browser.close(); }
})().catch(error=>{console.error(error);process.exitCode=1});
