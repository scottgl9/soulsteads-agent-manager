// Only run by remote-install.py against its disposable loopback SSH fixture.
const assert = require('node:assert/strict');
const { chromium } = require('playwright');
const [origin, key, destination] = process.argv.slice(2);
(async () => {
  const browser = await chromium.launch({executablePath:process.env.CHROMIUM, chromiumSandbox:process.env.CHROMIUM_NO_SANDBOX !== '1'});
  try {
    const page = await browser.newPage({viewport:{width:390,height:820}});
    page.setDefaultTimeout(12000);
    await page.route('**/*', route => new URL(route.request().url()).origin === origin ? route.continue() : route.abort());
    const errors=[]; page.on('pageerror', e=>errors.push(e.message));
    assert.equal((await page.request.get(origin + '/api/remote-install-audit')).status(), 401);
    await page.goto(origin);
    await page.getByLabel('Private setup key').fill(key);
    await page.getByLabel('Username',{exact:true}).fill('fixture-owner');
    await page.getByLabel('Password',{exact:true}).fill('disposable remote password 12345');
    await page.getByRole('button',{name:'Create account',exact:true}).click();
    await page.getByRole('heading',{name:'Sign in',exact:true}).waitFor();
    await page.waitForTimeout(600);
    await page.getByLabel('Username',{exact:true}).fill('fixture-owner');
    await page.getByLabel('Password',{exact:true}).fill('disposable remote password 12345');
    await page.getByRole('button',{name:'Sign in',exact:true}).click();
    await page.locator('#shell').waitFor({state:'visible'});
    await page.getByRole('button',{name:'Menu',exact:true}).click();
    await page.getByRole('button',{name:'Software',exact:true}).click();
    const filters=page.getByRole('button',{name:/^Filters/});
    if (await filters.getAttribute('aria-expanded') === 'false') await filters.click();
    await page.locator('#machine option[value="remote"]').waitFor({state:'attached'});
    await page.getByLabel('Machine',{exact:true}).selectOption('remote');
    await page.getByRole('button',{name:'Check SSH Messaging install',exact:true}).click();
    await page.getByRole('button',{name:'Review Messaging installation',exact:true}).click();
    await page.getByText(destination,{exact:true}).waitFor();
    await page.getByRole('button',{name:'Confirm Messaging installation',exact:true}).click();
    await page.getByText(/Messaging binary and receipt verified/).waitFor();
    await page.getByText('Remote installation audit', {exact:true}).click();
    await page.getByText(/installed · browser/).waitFor();
    assert.deepEqual(errors,[]);
    console.log('Remote Messaging browser review and confirmation passed.');
  } finally { await browser.close(); }
})().catch(error => { console.error(error); process.exitCode=1; });
