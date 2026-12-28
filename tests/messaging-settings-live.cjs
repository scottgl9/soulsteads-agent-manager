"use strict";
// Invoked by messaging-settings-live.py against disposable loopback services.
const assert = require('node:assert/strict');
const { chromium } = require('playwright');
const [origin] = process.argv.slice(2);
const key = require('node:fs').readFileSync(0,'utf8').trim();
let stage = 'browser startup';
(async () => {
  const browser = await chromium.launch({executablePath:process.env.CHROMIUM, chromiumSandbox:process.env.CHROMIUM_NO_SANDBOX !== '1'});
  try {
    const page = await browser.newPage({viewport:{width:390,height:820}}); page.setDefaultTimeout(20000);
    await page.route('**/*', route => new URL(route.request().url()).origin === origin ? route.continue() : route.abort());
    const errors=[]; page.on('pageerror', error=>errors.push(error.message));
    const button = name => page.getByRole('button',{name,exact:true});
    stage = 'owner setup and sign-in';
    await page.goto(origin);
    await page.getByLabel('Private setup key').fill(key);
    await page.getByLabel('Username',{exact:true}).fill('fixture-owner');
    await page.getByLabel('Password',{exact:true}).fill('disposable messaging settings password');
    await button('Create account').click(); await page.getByRole('heading',{name:'Sign in',exact:true}).waitFor();
    await page.waitForTimeout(600);
    await page.getByLabel('Username',{exact:true}).fill('fixture-owner');
    await page.getByLabel('Password',{exact:true}).fill('disposable messaging settings password');
    await button('Sign in').click(); await page.locator('#shell').waitFor({state:'visible'});
    await button('Menu').click(); await button('Product settings').click();
    stage = 'empty Gateway inspection';
    await page.getByLabel('Settings machine',{exact:true}).selectOption('remote');
    await page.getByLabel('Settings product',{exact:true}).selectOption('gateway');
    await button('Inspect').click();
    await page.getByText('This product has no managed fields. Use its native setup for other settings.',{exact:true}).waitFor();
    assert.equal(await page.locator('.ss-storage').count(),0);
    stage = 'Messaging storage recovery';
    await page.getByLabel('Settings product',{exact:true}).selectOption('messaging');
    await button('Inspect').click();
    await page.getByText('The available settings have changed',{exact:true}).waitFor();
    assert.equal((await page.locator('body').innerText()).includes('synthetic-private-token'),false);
    assert.equal((await page.locator('body').innerText()).includes('VERY_PRIVATE_REFERENCE'),false);
    stage = 'target-bound storage review';
    const reviewResponse = page.waitForResponse(r => r.url().endsWith('/storage/preview'));
    await button('Review new local copy').click();
    await page.getByRole('heading',{name:'Replace the local settings copy',exact:true}).waitFor();
    const review = await (await reviewResponse).json();
    assert.deepEqual(Object.keys(review).sort(),['plan','ticket']);
    assert.equal(Object.hasOwn(review.plan,'confirmation'),false);
    const attempt = async (product,operation) => page.evaluate(async ({ticket,product,operation}) => {
      const headers = {'Authorization':'Bearer '+sessionStorage.getItem('manager-session'),'Content-Type':'application/json'};
      const response = await fetch('/api/product-config/remote/'+product+'/storage/'+operation,
        {method:'POST',headers,body:JSON.stringify({ticket})});
      return response.status;
    }, {ticket:review.ticket,product,operation});
    for (const action of ['apply','cancel']) assert.equal(await attempt('gateway',action),409);
    await button('Confirm changes').click();
    await page.getByText(/Settings saved.*using SQLite/).waitFor();
    assert.equal(await attempt('messaging','apply'),409);
    assert.equal(await attempt('messaging','cancel'),409);
    const input=page.getByLabel('dev · Message cooldown (seconds) (restart required)',{exact:true});
    await input.fill('17'); await button('Review changes').click();
    await page.getByText(/dev · Message cooldown \(seconds\): 9 → 17/).waitFor();
    await button('Confirm and apply').click(); await page.getByText(/Applied. Restart/).waitFor();
    assert.deepEqual(errors,[]);
    console.log('Mobile browser: empty Gateway, changed-field recovery and private Messaging edit passed.');
  } finally { await browser.close(); }
})().catch(error=>{console.error(`Messaging browser failed during ${stage} (${error.name || 'Error'}).`);process.exit(1)});
