const { chromium } = require('playwright');
const fs = require('node:fs');
const path = require('node:path');
(async () => {
 const browser = await chromium.launch({
   headless: true,
   executablePath: process.env.CHROMIUM,
   chromiumSandbox: process.env.CHROMIUM_NO_SANDBOX !== '1',
 });
 try {
  const page=await browser.newPage({viewport:{width:390,height:844}});
  await page.goto('file://' + process.argv[2] + '/open-setup.html');
  await page.getByRole('heading',{name:'Create your account'}).waitFor({timeout:10000});
  if (process.env.FIRST_USE_SCREENSHOTS) { fs.mkdirSync(process.env.FIRST_USE_SCREENSHOTS, {recursive:true}); await page.screenshot({path:path.join(process.env.FIRST_USE_SCREENSHOTS,'mobile-registration.png')}); }
  await page.getByText('Use at least 15 characters and at most 512 UTF-8 bytes.').waitFor();
  await page.getByLabel('Username').fill('localowner');
  await page.getByLabel('Password',{exact:true}).fill('🌱'.repeat(8));
  await page.getByRole('button',{name:'Create account'}).click();
  await page.getByRole('status').filter({hasText:'Use at least 15 characters'}).waitFor();
  await page.getByLabel('Password',{exact:true}).fill('a long private password');
  await page.route('**/api/owner/setup', route => route.fulfill({status:401}));
  await page.getByRole('button',{name:'Create account'}).click();
  await page.getByText(/This setup session has expired/).waitFor();
  await page.getByRole('link',{name:'Return to Manager'}).waitFor();
  await page.unroute('**/api/owner/setup');
  await page.getByLabel('Password',{exact:true}).fill('a long private password');
  await page.getByRole('button',{name:'Create account'}).click();
  await page.getByRole('heading',{name:'Account created'}).waitFor({timeout:15000});
  await page.getByRole('link',{name:'Sign in'}).click();
  await page.getByLabel('Username').fill('localowner');
  await page.getByLabel('Password',{exact:true}).fill('a long private password');
  await page.getByRole('button',{name:'Sign in',exact:true}).click();
  await page.locator('#shell').waitFor({state:'visible',timeout:15000});
  async function openSettings() {
   const menu=page.getByRole('button',{name:'Menu',exact:true});
   if (await menu.isVisible() && await menu.getAttribute('aria-expanded')==='false') await menu.click();
   await page.getByRole('button',{name:'Settings',exact:true}).click();
   await page.getByRole('button',{name:'Open product settings',exact:true}).click();
   await page.getByLabel('Settings machine').locator('option[value="@manager"]').waitFor({state:'attached'});
   await page.getByLabel('Settings machine').selectOption('@manager');
  }
  await openSettings();
  await page.getByRole('button',{name:'Inspect',exact:true}).click();
  const amount=page.getByLabel('Inventory items per page',{exact:true});
  await amount.waitFor();
  const original=await amount.inputValue();
  const icon=await page.locator('#navigation nav button').filter({hasText:'Product settings'}).locator('svg path').getAttribute('d');
  if (!icon || icon === 'undefined') throw Error('product settings icon is missing');
  for (const width of [390,1280]) {
   await page.setViewportSize({width,height:844});
   await page.getByText('Whole number from 12 to 96.',{exact:true}).waitFor();
   await amount.fill('11');
   await page.getByRole('button',{name:'Review changes',exact:true}).click();
   await page.getByText('Enter a whole number from 12 to 96.',{exact:true}).waitFor();
   if (await amount.getAttribute('aria-invalid') !== 'true' || !await amount.evaluate(el=>document.activeElement===el)) throw Error('invalid setting did not receive focus');
   if (!(await amount.getAttribute('aria-describedby')).startsWith('product-setting-error-')) throw Error('validation is not associated with the field');
   if (await page.getByText('Whole number from 12 to 96.',{exact:true}).isVisible()) throw Error('range hint duplicates the visible error');
   if (process.env.FIRST_USE_SCREENSHOTS) await page.screenshot({path:path.join(process.env.FIRST_USE_SCREENSHOTS,`settings-error-${width}.png`),fullPage:true});
   await amount.fill('24');
   if (await amount.getAttribute('aria-invalid') !== null) throw Error('corrected field stayed invalid');
   await page.getByText('Whole number from 12 to 96.',{exact:true}).waitFor();
   if (!(await amount.getAttribute('aria-describedby')).startsWith('product-setting-hint-')) throw Error('range hint was not restored');
   await page.getByText('Current host settings loaded.',{exact:true}).waitFor();
   await page.getByRole('button',{name:'Review changes',exact:true}).click();
   await page.getByRole('heading',{name:'Review settings'}).waitFor();
   const reviewVisible=await page.locator('.product-settings-review').evaluate(el=>[el.querySelector('h3'),el.querySelector('p'),...el.querySelectorAll('button')].every(item=>{const r=item.getBoundingClientRect();return r.top>=0&&r.bottom<=innerHeight;}));
   if (!reviewVisible) throw Error('review changes and choices are outside the viewport');
   if (process.env.FIRST_USE_SCREENSHOTS) { await page.screenshot({path:path.join(process.env.FIRST_USE_SCREENSHOTS,`settings-review-visible-${width}.png`)}); await page.evaluate(()=>window.scrollTo(0,0)); await page.screenshot({path:path.join(process.env.FIRST_USE_SCREENSHOTS,`settings-review-${width}.png`),fullPage:true}); }
   await page.getByRole('button',{name:'Cancel',exact:true}).click();
   if (!await page.getByRole('button',{name:'Review changes',exact:true}).evaluate(el=>document.activeElement===el)) throw Error('cancel did not restore focus');
   if (await amount.inputValue() !== '24') throw Error('cancel discarded the draft');
   await amount.fill(original);
  }
  const reviewButton=page.getByRole('button',{name:'Review changes',exact:true});
  const confirmButton=page.getByRole('button',{name:'Confirm and apply',exact:true});
  const settingsStatus=page.locator('.product-settings-selectors + [role="status"]');
  for (const width of [390,1280]) {
   await page.setViewportSize({width,height:844});
   await amount.fill('30'); await reviewButton.focus(); await reviewButton.press('Enter'); await confirmButton.waitFor();
   let release, routeStarted;
   const hold=new Promise(resolve=>{release=resolve;});
   const started=new Promise(resolve=>{routeStarted=resolve;});
   await page.route('**/api/product-config/*/manager/cancel',async route=>{
    const response=await route.fetch(); routeStarted(response.status()); await hold;
    if (width === 390) await route.fulfill({response}); else await route.fulfill({status:503});
   },{times:1});
   try {
    await page.getByRole('button',{name:'Cancel',exact:true}).press('Enter');
    if (await started !== 200) throw Error('host did not cancel the first review');
    await amount.fill('31'); await reviewButton.press('Enter'); await confirmButton.waitFor();
    const replied=page.waitForResponse(response=>new URL(response.url()).pathname.endsWith('/manager/cancel'));
    release(); await replied;
    await page.waitForTimeout(100);
    if (await settingsStatus.textContent() !== 'Review the proposed values before confirming. The review expires in five minutes.') throw Error('an older cancel overwrote the active review status');
    await page.getByRole('button',{name:'Cancel',exact:true}).press('Enter');
    await page.getByText('Review canceled.',{exact:true}).waitFor();
    await amount.fill(original);
   } finally { release(); }
  }
  await page.setViewportSize({width:390,height:844});
  for (const [size,width] of [['24',390],['48',1280]]) {
   await page.setViewportSize({width,height:844});
   await page.getByRole('button',{name:'Inspect',exact:true}).click();
   const field=page.getByLabel('Inventory items per page',{exact:true});await field.waitFor();
   await field.fill(size);await page.getByRole('button',{name:'Review changes',exact:true}).click();
   await page.getByRole('heading',{name:'Review settings'}).waitFor();
   await confirmButton.focus(); await confirmButton.press('Enter');
   await page.getByText(/Applied\. Manager preferences take effect now/).waitFor();
   if (!await settingsStatus.evaluate(el=>document.activeElement===el)) throw Error('keyboard apply did not focus the result');
  }
  await page.setViewportSize({width:390,height:844});
  await page.getByRole('button',{name:'Inspect',exact:true}).click();
  await page.getByLabel('Inventory items per page',{exact:true}).fill('49');
  await reviewButton.press('Enter'); await confirmButton.waitFor();
  await page.route('**/api/product-config/*/manager/apply',route=>route.fulfill({status:503}),{times:1});
  await confirmButton.focus(); await confirmButton.press('Enter');
  await page.getByText('Outcome unconfirmed. Inspect the host state before trying again.',{exact:true}).waitFor();
  if (!await settingsStatus.evaluate(el=>document.activeElement===el)) throw Error('unconfirmed keyboard apply did not focus the result');
  await page.getByRole('button',{name:'Inspect',exact:true}).click();
  if (await page.getByLabel('Inventory items per page',{exact:true}).inputValue() !== '48') throw Error('second preference did not persist');
  const checkbox=page.getByLabel('Compact inventory rows',{exact:true});
  const geometry=await checkbox.evaluate(input=>{const a=input.getBoundingClientRect(), b=input.parentElement.getBoundingClientRect();return {top:a.top,bottom:a.bottom,labelTop:b.top,labelBottom:b.bottom};});
  if (geometry.top < geometry.labelTop || geometry.bottom > geometry.labelBottom) throw Error('checkbox is not aligned with its label');
  if (await page.evaluate(()=>document.documentElement.scrollWidth > innerWidth)) throw Error('mobile layout overflows');
  const spacing=await page.evaluate(()=>document.querySelector('.product-settings-storage').getBoundingClientRect().top - document.querySelector('.product-settings-form').getBoundingClientRect().bottom);
  if (spacing < 16) throw Error('settings storage is not separated from the editor');
  if (process.env.FIRST_USE_SCREENSHOTS) await page.screenshot({path:path.join(process.env.FIRST_USE_SCREENSHOTS,'mobile-settings.png'),fullPage:true});
  await page.setViewportSize({width:1280,height:800});
  const nav=page.locator('#navigation nav');
  const active=nav.getByRole('button',{name:'Product settings',exact:true});
  const other=nav.getByRole('button',{name:'Agents',exact:true});
  await other.hover();
  if (await active.getAttribute('aria-current') !== 'page' || await other.getAttribute('aria-current') === 'page') throw Error('wrong active navigation item');
  if (await active.evaluate(el=>getComputedStyle(el).backgroundColor) === await other.evaluate(el=>getComputedStyle(el).backgroundColor)) throw Error('hover and selected navigation look identical');
  if (await page.evaluate(()=>document.documentElement.scrollWidth > innerWidth)) throw Error('desktop layout overflows');
  if (process.env.FIRST_USE_SCREENSHOTS) await page.screenshot({path:path.join(process.env.FIRST_USE_SCREENSHOTS,'desktop-settings.png'),fullPage:true});
  console.log('PASS mobile first-owner setup, sign-in, discoverable settings and repeated verified changes; desktop layout');
 } finally {await browser.close()}
})().catch(e=>{console.error(e);process.exit(1)});
