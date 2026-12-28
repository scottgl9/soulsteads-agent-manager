const { chromium } = require('playwright');
(async () => {
 const browser = await chromium.launch({headless:true, executablePath:process.env.CHROMIUM,args:['--no-sandbox']});
 try {
  const page=await browser.newPage();
  await page.goto('file://' + process.argv[2] + '/open-setup.html');
  await page.getByRole('heading',{name:'Create your account'}).waitFor({timeout:10000});
  await page.getByLabel('Username').fill('localowner');
  await page.getByLabel('Password',{exact:true}).fill('a long private password');
  await page.getByRole('button',{name:'Create account'}).click();
  await page.getByRole('heading',{name:'Account created'}).waitFor({timeout:15000});
  await page.getByRole('link',{name:'Sign in'}).click();
  await page.getByLabel('Username').fill('localowner');
  await page.getByLabel('Password',{exact:true}).fill('a long private password');
  await page.getByRole('button',{name:'Sign in',exact:true}).click();
  await page.getByRole('button',{name:'Sign out'}).waitFor({timeout:15000});
  console.log('PASS actual browser file launcher, account creation, and sign-in');
 } finally {await browser.close()}
})().catch(e=>{console.error(e);process.exit(1)});
