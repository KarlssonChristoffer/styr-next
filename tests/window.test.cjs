const {chromium, firefox, webkit} = require("playwright-core");
const assert = require("node:assert/strict");
const path = require("node:path");
(async()=>{
for (const [name, engine] of Object.entries({firefox,chrome:chromium,webkit})) {
 let browser;
 try {
 browser = await engine.launch(name==="chrome" ? {channel:"chrome"} : {});
 const page=await browser.newPage();
 page.setDefaultTimeout(4500);
 const errors=[];
 page.on("pageerror", e=>errors.push(e.name));
 await page.routeWebSocket("**/ws", ws=>ws.onMessage(()=>ws.send(JSON.stringify({t:"hello"}))));
 let release;
 const delay=new Promise(r=>release=r);
 await page.route("**/*",async route=>{
 const url=new URL(route.request().url());
 if (url.pathname==="/api/trust") return route.fulfill({json:{trusted:false,git:false}});
 if (url.pathname==="/api/state") return route.fulfill({json:{folders:[],threads:[],claude:true,limit:null}});
 if (url.pathname==="/api/threads") {await delay;return route.fulfill({status:503,json:{error:"Provfel"}})}
 if(url.pathname.startsWith("/api/")) return route.fulfill({json:{}});
 if(url.origin!=="http://127.0.0.1:1430")return route.abort();
 return route.fulfill({path:path.join("app/dist",url.pathname==="/"?"index.html":url.pathname)});
 });
 await page.addInitScript(() => {
   if (!sessionStorage.probed) {
     localStorage.setItem("creating", "Avbrutet");
     sessionStorage.probed = "yes";
   }
 });
 await page.goto("http://127.0.0.1:1430/#port=1430&token=fixture");
 await page.getByText("välj mapp",{exact:true}).first().click();
 await page.getByText("Mapp via SSH",{exact:true}).first().click();
 const input=page.locator("#remote-folder");
 await input.fill("ssh://-v/path");
 const ok=page.getByRole("button",{name:"Välj",exact:true});
 assert(await ok.isDisabled());
 await input.fill("ssh://example.invalid/tmp/test");
 await ok.click();
 const box=page.locator("textarea").first();
 assert.equal(await box.inputValue(), "Avbrutet");
 await page.getByText("Litar du på example.invalid · test?",{exact:true}).waitFor();
 await page.getByRole("button",{name:"Ja, jag litar på den"}).click();
 await box.fill("Första");
 const sent=page.waitForRequest("**/api/threads");
 await box.press("Enter");
 await sent;
 await box.fill("Andra");
 release();
 await page.getByText("Provfel",{exact:true}).first().waitFor();
 const text=await box.inputValue();
 console.log(name,"SSH and failed send",text.includes("Första"),text.includes("Andra"),"errors",errors.length);
 assert(text.includes("Första") && text.includes("Andra"));
 await page.reload();
 await box.waitFor();
 assert.equal(await box.inputValue(), text);
 assert.equal(errors.length,0);
 } catch(e){console.log(name,e.name,String(e.message).split("\n")[0].slice(0,125)); process.exitCode=1}
 finally {await browser?.close()}
}
})();
