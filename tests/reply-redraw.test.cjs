// A whole-item update must redraw the reply it is about and leave the other replies alone.
// Counts HTML parses, not time, so the result does not depend on how fast the computer is.
const {chromium, firefox, webkit} = require("playwright-core");
const assert = require("node:assert/strict");
const path = require("node:path");
const REPLIES = 140;
(async()=>{
for (const [name, engine] of Object.entries({firefox,chrome:chromium,webkit})) {
 const browser = await engine.launch(name==="chrome" ? {channel:"chrome"} : {});
 try {
 const page = await browser.newPage();
 page.setDefaultTimeout(4500);
 const errors = [];
 page.on("pageerror", e=>errors.push(e.name));
 let socket;
 await page.routeWebSocket("**/ws", ws=>{ socket=ws; ws.onMessage(()=>ws.send(JSON.stringify({t:"hello"}))); });
 const now = Date.now();
 const thread = {id:"long",title:"Long thread",cwd:"/tmp/project",state:"working",activity:{phase:"writing",since:now},created:now,updated:now};
 const text = (id, said, done=true) => ({id,ts:now,kind:"text",text:said,done});
 const items = Array.from({length:REPLIES}, (_, i)=>text(i+1,`Reply **${i+1}**\n\n- one\n- two`));
 await page.route("**/*", route=>{
   const url = new URL(route.request().url());
   if (url.pathname==="/api/search") return route.fulfill({json:{long:"Corrected reply"}});
   if (url.pathname==="/api/state") return route.fulfill({json:{folders:[],threads:[thread],decision_ids:1,claude:true,limit:null}});
   if (url.pathname==="/api/threads/long") return route.fulfill({json:{rev:0,items}});
   if (url.pathname.startsWith("/api/")) return route.fulfill({json:{}});
   if (url.origin!=="http://127.0.0.1:1430") return route.abort();
   return route.fulfill({path:path.join("app/dist",url.pathname==="/"?"index.html":url.pathname)});
 });
 await page.addInitScript(()=>{
   window.parses = 0;
   // Count the transcript's blank-text checks on completed replies from the original history.
   window.historyChecks = 0;
   const trim = String.prototype.trim;
   String.prototype.trim = function() {
     if (this.startsWith("Reply **")) window.historyChecks++;
     return trim.call(this);
   };
   const parse = DOMParser.prototype.parseFromString;
   DOMParser.prototype.parseFromString = function(...a) { window.parses++; return parse.apply(this,a); };
 });
 await page.goto("http://127.0.0.1:1430/#port=1430&token=fixture");
 await page.locator("button.thread").filter({hasText:"Long thread"}).click();
 const row = id => page.locator(`main .view [data-key="${id}"] .reply`);
 await row(REPLIES).waitFor();
 const view = page.locator("main .view");
 const earlier = view.getByRole("button", {name:"Show earlier messages"});
 await earlier.focus();
 await page.keyboard.press("Control+Home");
 const position = () => row(21).evaluate(el=>el.getBoundingClientRect().top);
 const before = await position();
 const button = await earlier.boundingBox();
 assert(Math.abs(before-button.y-button.height-36)<2, "the older button and first reply keep both margins");
 await earlier.press("Enter");
 await row(1).waitFor();
 assert.equal(await view.locator(".row.answer").count(), REPLIES);
 assert(Math.abs(await position()-before)<2, "loading older replies keeps the reading position");
 // A growing reply must not send all siblings through flex sizing on every update.
 assert.equal(await view.locator(".inner").evaluate(el=>getComputedStyle(el).display), "block");
 const reading = await position();
 assert(await page.evaluate(()=>window.parses)>=REPLIES, "the counter sees replies being drawn");
 assert(await page.evaluate(()=>window.historyChecks)>=REPLIES, "the counter sees the original history");
 await page.evaluate(()=>{ window.historyChecks = 0; });
 let rev = 0;
 /** Sends one message and says how much HTML was parsed until the page showed it. */
 const parsed = async (news, shown) => {
   await page.evaluate(()=>{ window.parses = 0; });
   socket.send(JSON.stringify({thread:"long",rev:++rev,...news}));
   await shown();
   await page.evaluate(()=>new Promise(r=>requestAnimationFrame(()=>requestAnimationFrame(r))));
   return page.evaluate(()=>window.parses);
 };
 const last = REPLIES+1;
 const count = {
   added: await parsed({t:"item",item:text(last,"Run\n\n```ts\nconst a = 1;\n```",false)}, ()=>row(last).locator("pre").waitFor()),
   // The same words, now finished: only then is the code coloured.
   finished: await parsed({t:"item",item:text(last,"Run\n\n```ts\nconst a = 1;\n```")}, ()=>row(last).locator(".hljs-keyword").waitFor()),
   turn: await parsed({t:"item",item:{id:last+2,ts:now,kind:"turn",result:"done",ms:500}}, ()=>page.locator(".turn").waitFor()),
   changed: await parsed({t:"item",item:text(33,"Corrected **reply**")}, ()=>row(33).filter({hasText:"Corrected reply"}).waitFor()),
   note: await parsed({t:"item",item:{id:last+1,ts:now,kind:"note",text:"A note"}}, ()=>page.locator(".note").waitFor()),
 };
 console.log(name, "HTML parses", JSON.stringify(count));
 assert.equal(await page.locator(".reply.writing").count(), 0);
 assert.equal(await row(5).locator("strong").innerText(), "5");
 for (const [what, n] of Object.entries(count)) assert(n < 10, `${what}: ${n} parses, so unchanged replies were drawn again`);
 assert.equal(count.note, 0);
 assert(Math.abs(await position()-reading)<2, "changes below the reader leave the text in place");
 assert.equal(await page.evaluate(()=>window.historyChecks), 0, "a turn must not recheck unchanged replies");
 const search = page.getByLabel("Search threads");
 await search.fill("Corrected");
 await page.locator("nav button.thread").filter({hasText:"Corrected reply"}).waitFor();
 await search.press("Enter");
 await page.waitForFunction(()=>!CSS.highlights || CSS.highlights.get("hit")?.size);
 const hit = await row(33).boundingBox(), area = await view.boundingBox();
 assert(hit.y>=area.y && hit.y<area.y+area.height, "the matching reply is in view");
 assert.deepEqual(errors, []);
 } finally { await browser.close(); }
 require("./probe-result.cjs")("reply-redraw", name);
}
})().catch(e=>{ console.error(e); process.exitCode=1; });
