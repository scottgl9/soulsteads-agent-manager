"use strict";
// The Python fixture owns both policies, the real Workspace and loopback SSH host.
const assert = require('node:assert/strict');
const {chromium} = require('playwright');
const [origin, setup, width] = process.argv.slice(2);
let stage = 'browser startup';
(async () => {
  const browser=await chromium.launch({executablePath:process.env.CHROMIUM,chromiumSandbox:process.env.CHROMIUM_NO_SANDBOX !== '1'});
  try {
    const page=await browser.newPage({viewport:{width:Number(width),height:820}});page.setDefaultTimeout(30000);
    await page.route('**/*',route=>new URL(route.request().url()).origin===origin?route.continue():route.abort());
    const errors=[];page.on('pageerror',error=>errors.push(error.message));
    const button=name=>page.getByRole('button',{name,exact:true});
    const commands=require('node:readline').createInterface({input:process.stdin})[Symbol.asyncIterator]();
    const key=(await commands.next()).value;assert(/^[0-9a-f]{64}$/.test(key||''));
    stage='owner setup';await page.goto(origin);
    if(setup==='yes') {
      await page.getByLabel('Private setup key').fill(key);
      await page.getByLabel('Username',{exact:true}).fill('fixture-owner');
      await page.getByLabel('Password',{exact:true}).fill('disposable onboarding password 12345');
      await button('Create account').click();await page.getByRole('heading',{name:'Sign in',exact:true}).waitFor();await page.waitForTimeout(600);
    }
    await page.getByLabel('Username',{exact:true}).fill('fixture-owner');
    await page.getByLabel('Password',{exact:true}).fill('disposable onboarding password 12345');
    await button('Sign in').click();await page.locator('#shell').waitFor({state:'visible'});
    const menu=button('Menu');if(await menu.isVisible() && await menu.getAttribute('aria-expanded')==='false')await menu.click();
    await button('Product settings').click();
    await page.getByLabel('Settings machine',{exact:true}).selectOption('local');
    await page.getByLabel('Settings product',{exact:true}).selectOption('messaging');
    stage='missing grant guidance';
    for(const machine of ['local','remote']) {
      await page.getByLabel('Settings machine',{exact:true}).selectOption(machine);
      const observed=page.waitForResponse(r=>r.url().endsWith(`/api/product-config/${machine}/messaging`) && r.request().method()==='GET');
      await button('Inspect').click();
      assert.equal((await observed).ok(),false);
      await page.getByText(/Settings are unavailable/).waitFor();
      await page.getByText(/preview and confirm a narrow Messaging settings grant/).waitFor();
      await page.getByRole('link',{name:'Prepare a Messaging settings grant on the owning host'}).waitFor();
      assert.equal((await page.locator('body').innerText()).includes('DO_NOT_SHOW_PRIVATE'),false);
      assert.equal((await page.locator('body').innerText()).includes('Workspace "quoted"'),false);
    }
    assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth <= window.innerWidth),true);
    console.log('MISSING');assert.equal((await commands.next()).value,'ready');
    stage='read-only recovery';
    for(const machine of ['local','remote']) {
      await page.getByLabel('Settings machine',{exact:true}).selectOption(machine);
      const observed=page.waitForResponse(r=>r.url().endsWith(`/api/product-config/${machine}/messaging`) && r.request().method()==='GET');
      await button('Inspect').click();
      assert.equal((await observed).ok(),true);
      await page.getByText('Current host settings loaded.',{exact:true}).waitFor();
      await page.getByText('This host grant permits inspection only.',{exact:true}).waitFor();
      assert.equal(await page.getByLabel('local · Message cooldown (seconds) (restart required)').isDisabled(),true);
    }
    assert.deepEqual(errors,[]);console.log('RECOVERED');
  } finally {await browser.close();}
})().catch(error=>{console.error(`Messaging grant browser failed during ${stage} (${error.name||'Error'}).`);process.exit(1)});
