const {firefox,chromium,webkit}=require("playwright-core");
const assert=require("node:assert/strict");
const version=process.argv[2];
assert.match(version,/^[a-f0-9]{8}$/);
const origin="http://127.0.0.1:18741";
(async()=>{
 for(const [name,engine] of Object.entries({chrome:chromium,firefox,webkit})){
  const browser=await engine.launch(name==="chrome"?{channel:"chrome"}:{});
  try {
   const page=await browser.newPage({viewport:{width:1366,height:820}});
   page.setDefaultTimeout(4000);
   const failures=[];
   page.on("pageerror",e=>failures.push(e.name));
   page.on("request",r=>{if(!r.url().startsWith(origin+"/")||r.method()!=="GET"||r.url().includes("/api/")) failures.push("request")});
   page.on("response",r=>{if(!r.ok()) failures.push("HTTP "+r.status())});
   page.on("requestfailed",()=>failures.push("asset failed"));
   page.on("websocket",()=>failures.push("socket"));
   const response=await page.goto(origin);
   assert(response.headers()["content-security-policy"].includes("connect-src 'none'"));
   assert.equal(await page.locator("#demo span").textContent(),"Exempeldata · "+version);
   await page.getByText("Exempeldata",{exact:false}).first().waitFor();
   await page.locator("main .answer").first().waitFor();
   await page.evaluate(()=>document.fonts.ready);
   if(name==="chrome") await page.screenshot({path:"desktop.png"});
   await page.setViewportSize({width:390,height:844});
   assert(await page.locator("nav").isHidden());
   if(name==="chrome") await page.screenshot({path:"mobile.png"});
   await page.locator("#switch").click();
   await page.locator("button.thread").filter({hasText:"Granska backupjobbet"}).first().click();
   await page.locator("main .ask").waitFor();
   // Styr ignores accidental answers for the first 400 ms.
   await page.waitForTimeout(500);
   await page.getByRole("button",{name:/Neka kommandot/}).first().click();
   await page.getByText("Inget kommando kördes.",{exact:false}).first().waitFor();
   await page.reload();
   await page.locator("main .answer").first().waitFor();
   assert.deepEqual(failures,[]);
   console.log(name,version,"OK");
  } finally {await browser.close()}
 }
})().catch(e=>{console.error(e.message.slice(0,240));process.exitCode=1});
