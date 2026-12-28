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
  for (const size of ['24','48']) {
   await page.getByRole('button',{name:'Inspect',exact:true}).click();
   const field=page.getByLabel('Inventory items per page',{exact:true});await field.waitFor();
   await field.fill(size);await page.getByRole('button',{name:'Review changes',exact:true}).click();
   await page.getByRole('heading',{name:'Review settings'}).waitFor();
   await page.getByRole('button',{name:'Confirm and apply',exact:true}).click();
   await page.getByText(/Applied\. Manager preferences take effect now/).waitFor();
  }
  await page.getByRole('button',{name:'Inspect',exact:true}).click();
  if (await page.getByLabel('Inventory items per page',{exact:true}).inputValue() !== '48') throw Error('second preference did not persist');
  const checkbox=page.getByLabel('Compact inventory rows',{exact:true});
  const geometry=await checkbox.evaluate(input=>{const a=input.getBoundingClientRect(), b=input.parentElement.getBoundingClientRect();return {top:a.top,bottom:a.bottom,labelTop:b.top,labelBottom:b.bottom};});
  if (geometry.top < geometry.labelTop || geometry.bottom > geometry.labelBottom) throw Error('checkbox is not aligned with its label');
  if (await page.evaluate(()=>document.documentElement.scrollWidth > innerWidth)) throw Error('mobile layout overflows');
  if (process.env.FIRST_USE_SCREENSHOTS) await page.screenshot({path:path.join(process.env.FIRST_USE_SCREENSHOTS,'mobile-settings.png'),fullPage:true});
  await page.setViewportSize({width:1280,height:800});
  if (await page.evaluate(()=>document.documentElement.scrollWidth > innerWidth)) throw Error('desktop layout overflows');
  if (process.env.FIRST_USE_SCREENSHOTS) await page.screenshot({path:path.join(process.env.FIRST_USE_SCREENSHOTS,'desktop-settings.png'),fullPage:true});
  console.log('PASS mobile first-owner setup, sign-in, discoverable settings and repeated verified changes; desktop layout');
 } finally {await browser.close()}
})().catch(e=>{console.error(e);process.exit(1)});
