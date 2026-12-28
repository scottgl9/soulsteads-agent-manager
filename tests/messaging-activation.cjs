"use strict";
// The Python fixture supplies a loopback host and a fixture-only service shim.
const assert = require('node:assert/strict');
const {chromium} = require('playwright');
const [origin, setup, widthText, target, mode] = process.argv.slice(2);
let stage = 'browser startup';
(async () => {
  const browser=await chromium.launch({executablePath:process.env.CHROMIUM,chromiumSandbox:process.env.CHROMIUM_NO_SANDBOX !== '1'});
  try {
    stage='browser context';
    const page=await browser.newPage({viewport:{width:Number(widthText),height:820}});
    page.setDefaultTimeout(45000);
    await page.route('**/*',route=>new URL(route.request().url()).origin===origin ? route.continue() : route.abort());
    const errors=[]; page.on('pageerror', e=>errors.push(e.message));
    const button=(name,scope=page)=>scope.getByRole('button',{name,exact:true});
    const commands=require('node:readline').createInterface({input:process.stdin})[Symbol.asyncIterator]();
    stage='fixture key';
    const key=(await commands.next()).value;
    assert(/^[0-9a-f]{64}$/.test(key||''));
    stage='unauthorized preview refusal';
    assert.equal((await page.request.post(origin+'/api/messaging-activation/remote/preview',{headers:{Origin:origin},data:{target}})).status(),401);
    stage='owner setup';
    await page.goto(origin);
    if (setup==='yes') {
      await page.getByLabel('Private setup key').fill(key);
      await page.getByLabel('Username',{exact:true}).fill('activation-owner');
      await page.getByLabel('Password',{exact:true}).fill('disposable activation password 12345');
      await button('Create account').click();
      await page.getByRole('heading',{name:'Sign in',exact:true}).waitFor();
      await page.waitForTimeout(600);
    }
    await page.getByLabel('Username',{exact:true}).fill('activation-owner');
    await page.getByLabel('Password',{exact:true}).fill('disposable activation password 12345');
    await button('Sign in').click();
    await page.locator('#shell').waitFor({state:'visible'});
    stage='wrong confirmation binding';
    const refusals=await page.evaluate(async (target)=>{
      const headers={'Authorization':'Bearer '+sessionStorage.getItem('manager-session'),'Content-Type':'application/json'};
      const preview=await (await fetch('/api/messaging-activation/remote/preview',{method:'POST',headers,body:JSON.stringify({target})})).json();
      const other=target==='v0.6.0'?'v0.7.0':'v0.6.0';
      return Promise.all([
        fetch('/api/messaging-activation/remote/confirm',{method:'POST',headers,body:JSON.stringify({ticket:preview.ticket,target:other})}).then(r=>r.status),
        fetch('/api/messaging-activation/other/confirm',{method:'POST',headers,body:JSON.stringify({ticket:preview.ticket,target})}).then(r=>r.status),
      ]);
    },target);
    assert.deepEqual(refusals,[409,404]);
    stage='review in Software';
    const toggle=button('Menu'); if(await toggle.isVisible() && await toggle.getAttribute('aria-expanded')==='false') await toggle.click();
    await button('Software').click();
    const filters=page.getByRole('button',{name:/^Filters/});
    if(await filters.isVisible() && await filters.getAttribute('aria-expanded')==='false') await filters.click();
    await page.locator('#machine option[value="remote"]').waitFor({state:'attached'});
    await page.getByLabel('Machine',{exact:true}).selectOption('remote');
    const card=page.locator('.software-card').filter({has:page.getByRole('heading',{name:'Messaging',exact:true})});
    await card.getByText('Activate or return to a Messaging version',{exact:true}).click();
    await button('Check Messaging activation',card).click();
    await button('Review switch to '+target,card).click();
    await card.getByText(new RegExp('change Messaging from .* to '+target.replaceAll('.','\\.')+'.*fixture-messaging\\.service')).waitFor();
    await card.getByText(/Application data is not restored/).waitFor();
    assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth <= window.innerWidth),true);
    stage='confirm and audit';
    await card.getByRole('button',{name:new RegExp('^Confirm '+target.replaceAll('.','\\.')+' on ')}).click();
    if (mode === 'fail') {
      await card.getByText(/Activation is unconfirmed/).waitFor();
    } else {
      await card.getByText(new RegExp('Messaging '+target.replaceAll('.','\\.')+' is selected.*started')).waitFor();
    }
    assert.equal(await button('Check Messaging activation',card).isDisabled(),false);
    if (mode === 'fail') {
      await button('Check Messaging activation',card).click();
      await card.getByText(/selected Messaging v0\.6\.0.*inactive/).waitFor();
      await button('Review switch to v0.7.0',card).waitFor();
    }
    await page.reload(); await page.locator('#shell').waitFor({state:'visible'});
    const menu=button('Menu'); if(await menu.isVisible() && await menu.getAttribute('aria-expanded')==='false') await menu.click();
    await button('Software').click();
    await page.getByText('Messaging activation audit',{exact:true}).click();
    const audit=page.getByText('Messaging activation audit',{exact:true}).locator('..');
    await audit.getByText(mode === 'fail' ? /unconfirmed · browser/ : /activated · browser/).first().waitFor();
    assert.deepEqual(errors,[]);
    console.log(`Browser ${widthText}px: wrong confirmation refused; ${mode === 'fail' ? 'unconfirmed recovery check' : 'review and activation'} and durable audit passed.`);
  } finally { await browser.close(); }
})().catch(error=>{console.error(`Activation browser failed during ${stage} (${error.name||'Error'}).`);process.exit(1)});
