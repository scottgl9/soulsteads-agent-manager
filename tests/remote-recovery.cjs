"use strict";
// Invoked by remote-recovery.py against its isolated forced-command SSH host.
const assert = require('node:assert/strict');
const { chromium } = require('playwright');
const [origin, setup, widthText, mode] = process.argv.slice(2);
let stage = 'browser startup';
(async () => {
  const width = Number(widthText);
  const browser = await chromium.launch({executablePath:process.env.CHROMIUM, chromiumSandbox:process.env.CHROMIUM_NO_SANDBOX !== '1'});
  try {
    const page = await browser.newPage({viewport:{width,height:820}});
    page.setDefaultTimeout(20000);
    await page.route('**/*', route => new URL(route.request().url()).origin === origin ? route.continue() : route.abort());
    const errors=[]; page.on('pageerror', e=>errors.push(e.message));
    const button = (name, scope=page) => scope.getByRole('button',{name,exact:true});
    const menu = async name => {
      const toggle = button('Menu');
      if (await toggle.isVisible() && await toggle.getAttribute('aria-expanded') === 'false') await toggle.click();
      await button(name).click();
    };
    const commands = require('node:readline').createInterface({input:process.stdin})[Symbol.asyncIterator]();
    const key = (await commands.next()).value;
    assert(/^[0-9a-f]{64}$/.test(key || ''), 'fixture key missing');
    assert.equal((await page.request.post(origin + '/api/messaging-install/remote/reconcile', {headers:{Origin:origin},data:{ticket:'00000000-0000-0000-0000-000000000000'}})).status(), 401);
    stage = 'owner setup and sign-in';
    await page.goto(origin);
    if (setup === 'yes') {
      await page.getByLabel('Private setup key').fill(key);
      await page.getByLabel('Username',{exact:true}).fill('fixture-owner');
      await page.getByLabel('Password',{exact:true}).fill('disposable recovery password 12345');
      await button('Create account').click();
      await page.getByRole('heading',{name:'Sign in',exact:true}).waitFor();
      await page.waitForTimeout(600);
    }
    await page.getByLabel('Username',{exact:true}).fill('fixture-owner');
    await page.getByLabel('Password',{exact:true}).fill('disposable recovery password 12345');
    await button('Sign in').click();
    await page.locator('#shell').waitFor({state:'visible'});
    stage = 'offline host guidance';
    await menu('Software');
    const filters=page.getByRole('button',{name:/^Filters/});
    if (await filters.isVisible() && await filters.getAttribute('aria-expanded') === 'false') await filters.click();
    await page.locator('#machine option[value="remote"]').waitFor({state:'attached'});
    await page.getByLabel('Machine',{exact:true}).selectOption('remote');
    const card=page.locator('.software-card').filter({has:page.getByRole('heading',{name:'Messaging',exact:true})});
    await card.getByText(/unavailable.*pinned SSH host key.*restricted helper/i).waitFor();
    assert.equal(await button('Check SSH Messaging install',card).isDisabled(),true);
    console.log('OFFLINE');
    assert.equal((await commands.next()).value,'online');
    stage = 'reconnected host review';
    await button('Refresh').click();
    await page.waitForFunction(() => !document.querySelector('#refresh').disabled);
    await button('Check SSH Messaging install',card).waitFor();
    await page.waitForFunction(() => [...document.querySelectorAll('button')].some(b => b.textContent === 'Check SSH Messaging install' && !b.disabled));
    const harness = page.locator('.software-card').filter({has:page.getByRole('heading',{name:'Agent Harness',exact:true})});
    await harness.getByText(/Inspect .* for its owner's staged Harness install/).waitFor();
    await button('Check SSH Messaging install',card).click();
    await button('Review Messaging installation',card).click();
    await button('Confirm Messaging installation',card).waitFor();
    const skip = await page.evaluate(() => ({bottom:document.querySelector('#skip').getBoundingClientRect().bottom, focused:document.activeElement.id === 'skip'}));
    assert(skip.bottom <= 0 || skip.focused, 'skip link must not cover content unless focused');
    if (process.env.SCREENSHOT_DIR) await page.screenshot({path:require('node:path').join(process.env.SCREENSHOT_DIR,`remote-review-${width}.png`),fullPage:true});
    console.log('REVIEWED');
    assert.equal((await commands.next()).value,'interrupt');
    stage = 'interrupted confirmation';
    await button('Confirm Messaging installation',card).click();
    const result=page.locator('#workboard-ssh-installs');
    await result.getByText(/Installation outcome unknown/).waitFor();
    console.log('UNCERTAIN');
    assert.equal((await commands.next()).value,'reconnect');
    stage = 'receipt recheck';
    const badBinding = await page.evaluate(async () => {
      const headers = {'Authorization':'Bearer ' + sessionStorage.getItem('manager-session'), 'Content-Type':'application/json'};
      const entries = await (await fetch('/api/remote-install-audit',{headers})).json();
      const attempt = entries.filter(e => e.product === 'messaging' && e.outcome === 'unconfirmed').at(-1).attempt;
      const body = JSON.stringify({ticket:attempt});
      return Promise.all([
        fetch('/api/native-install/remote/workboard/reconcile',{method:'POST',headers,body}).then(r=>r.status),
        fetch('/api/messaging-install/other/reconcile',{method:'POST',headers,body}).then(r=>r.status)
      ]);
    });
    assert.deepEqual(badBinding,[409,409]);
    await button('Check reviewed receipt',result).click();
    if (mode === 'lost-reply') {
      await result.getByText(/matching binary and receipt/i).waitFor();
    } else {
      await result.getByText(/Receipt not verified.*reviewed destination/i).waitFor();
    }
    // A reload retains the private audit, including a recheck action for an uncertain attempt.
    stage = 'audit after reload';
    await page.reload();
    await page.locator('#shell').waitFor({state:'visible'});
    await menu('Software');
    await page.getByText('Remote installation audit',{exact:true}).click();
    const audit=page.getByText('Remote installation audit',{exact:true}).locator('..');
    await button('Refresh audit',audit).click();
    if (mode !== 'lost-reply') {
      await button('Check reviewed receipt',audit).first().click();
      await audit.getByText(/Receipt not verified.*reviewed destination/i).first().waitFor();
    } else {
      await audit.getByText(/receipt_matches.*browser/i).first().waitFor();
    }
    stage = 'explicit recovery';
    const filter2=page.getByRole('button',{name:/^Filters/});
    if (await filter2.isVisible() && await filter2.getAttribute('aria-expanded') === 'false') await filter2.click();
    await page.locator('#machine option[value="remote"]').waitFor({state:'attached'});
    await page.getByLabel('Machine',{exact:true}).selectOption('remote');
    await button('Refresh').click();
    await page.waitForFunction(() => !document.querySelector('#refresh').disabled);
    const current=page.locator('.software-card').filter({has:page.getByRole('heading',{name:'Messaging',exact:true})});
    await button('Check SSH Messaging install',current).click();
    if (mode !== 'lost-reply') {
      await button('Review Messaging installation',current).click();
      await button('Confirm Messaging installation',current).click();
      await page.getByText(/Messaging binary and receipt verified/).waitFor();
      await button('Check SSH Messaging install',current).click();
    }
    await current.getByText(/Installed binary matches its recorded receipt/).waitFor();
    assert.equal(await button('Review Messaging installation',current).count(),0);
    assert.deepEqual(errors,[]);
    console.log('RECOVERED');
  } finally { await browser.close(); }
})().catch(error=>{console.error(`Recovery browser failed during ${stage} (${error.name || 'Error'}).`);process.exit(1)});
