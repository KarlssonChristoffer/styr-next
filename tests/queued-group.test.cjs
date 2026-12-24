// New agent output moves a waiting message down one place. Crossing a group boundary must not rebuild it:
// that drops keyboard focus from its buttons, the selected text and an expanded message.
// Run with the built window. All requests are intercepted in the test browser.
const {chromium, firefox, webkit} = require("playwright-core");
const assert = require("node:assert/strict");
const path = require("node:path");
const engines = {firefox,chrome:chromium,webkit};
const now = Date.now();
const text = (id, done=true) => ({id,ts:now,kind:"text",text:`Reply ${id}`,done});
const tool = id => ({id,ts:now,kind:"tool",tool_id:`t${id}`,name:"Bash",input:{command:"true"},output:"",status:"ok",ended:now,inside:null,steps:0,images:[]});

async function open(browser, items) {
 const page = await browser.newPage();
 page.setDefaultTimeout(4500);
 let socket;
 const stops = [];
 await page.routeWebSocket("**/ws", ws=>{ socket=ws; ws.onMessage(()=>ws.send(JSON.stringify({t:"hello"}))); });
 const thread = {id:"long",title:"Long thread",cwd:"/tmp/project",state:"working",activity:{phase:"writing",since:now},created:now,updated:now};
 await page.route("**/*", route=>{
   const url = new URL(route.request().url());
   if (url.pathname==="/api/threads/long/stop") stops.push(route.request().postDataJSON());
   if (url.pathname==="/api/state") return route.fulfill({json:{folders:[],threads:[thread],decision_ids:1,claude:true,limit:null}});
   if (url.pathname==="/api/threads/long") return route.fulfill({json:{rev:0,items}});
   if (url.pathname==="/api/threads/long/send") return; // Still on its way.
   if (url.pathname.startsWith("/api/")) return route.fulfill({json:{}});
   if (url.origin!=="http://127.0.0.1:1430") return route.abort();
   return route.fulfill({path:path.join("app/dist",url.pathname==="/"?"index.html":url.pathname)});
 });
 await page.goto("http://127.0.0.1:1430/#port=1430&token=fixture");
 await page.locator("button.thread").filter({hasText:"Long thread"}).click();
 await page.locator("main .view .row").first().waitFor();
 let rev = 0;
 return {page, stops, item: item=>socket.send(JSON.stringify({t:"item",thread:"long",rev:++rev,item}))};
}

(async()=>{
for (const [name, engine] of Object.entries(engines)) {
 const browser = await engine.launch(name==="chrome" ? {channel:"chrome"} : {});
 const failed = [];
 const check = (what, got, want) => { try { assert.deepEqual(got, want); } catch { failed.push(`${what}: ${JSON.stringify(got)}, expected ${JSON.stringify(want)}`); } };
 try {
  // 126 is a control away from the boundary. With 127 and 9983 the waiting message is last in its group.
  for (const before of [126, 127, 9983]) {
   const id = before+1;
   const sent = {id,ts:now,kind:"user",text:"Please wait\n".repeat(30),uuid:"waiting",status:"sending",images:[]};
   const history = Array.from({length:before}, (_, i)=>text(i+1));
   if (before===126) history[before-1] = {...sent,id:before,uuid:"first",text:"First",status:"queued"};
   const {page, item, stops} = await open(browser, [...history,sent]);
   if (before===126) await page.locator(`[data-key="${before}"]`).getByRole("button",{name:"Interrupt and send"}).waitFor();
   const row = page.locator(`main .view [data-key="${id}"]`);
   await row.getByRole("button",{name:"Show all"}).click();
   await row.getByRole("button",{name:"Show less"}).focus();
   await row.evaluate(el=>{ window.old = el; getSelection().selectAllChildren(el.querySelector("p")); });
   const view = page.locator("main .view");
   await view.evaluate(async el=>{
     el.scrollTop = 500;
     await new Promise(done=>requestAnimationFrame(()=>requestAnimationFrame(done)));
   });
   const top = await view.evaluate(el=>el.scrollTop);
   assert.equal(top,500);
   item({...sent,status:"queued"});
   const button = row.getByRole("button",{name:"Interrupt and send"});
   await button.waitFor();
   check(`sending to queued after ${before} rows`, await row.evaluate(el=>({
     focused: el.contains(document.activeElement),
     same: el===window.old,
     selected: getSelection().toString().includes("Please wait"),
     expanded: el.innerText.includes("Show less"),
   })), {focused:true,same:true,selected:true,expanded:true});
   if (before===126) await row.getByText("2 messages queued",{exact:false}).waitFor();
   check("reading position", await view.evaluate(el=>el.scrollTop), top);
   await button.focus();
   await row.evaluate(el=>{ window.old = el; getSelection().selectAllChildren(el.querySelector("p")); });
   item(text(id+1, false));
   await page.locator(`main .view [data-key="${id+1}"]`).waitFor();
   check(`queued after ${before} rows`, {
     focused: await button.evaluate(el=>el===document.activeElement),
     same: await row.evaluate(el=>el===window.old),
     selected: await page.evaluate(()=>getSelection().toString().includes("Please wait")),
     expanded: await row.getByRole("button",{name:"Show less"}).count()===1,
   }, {focused:true,same:true,selected:true,expanded:true});
   // Press on the focused element, without refocusing the replacement.
   const dispatched = page.waitForResponse("**/stop", {timeout:1000}).catch(()=>null);
   await page.keyboard.press("Enter");
   await dispatched;
   check("Enter sends exactly one interrupt with read", stops, [{read:true,decisions:[]}]);
   await page.close();
  }
  // Revealing an earlier answer inserts a row before an already expanded message.
  {
   const ask = {id:100, ts:now, kind:"ask", request:"ask", what:"question", tool_id:null,
     tool:"AskUserQuestion", input:{questions:[{question:"Which?"}]}, rules:[], reason:null, status:"open", answer:null};
   const {page,item} = await open(browser,[...Array.from({length:99},(_,i)=>text(i+1)),ask,
     ...Array.from({length:28},(_,i)=>text(i+101)),
     {id:129,ts:now,kind:"user",text:"Keep open\n".repeat(30),uuid:"later",status:"read",images:[]}]);
   const row = page.locator('main .view [data-key="129"]');
   await row.getByRole("button",{name:"Show all"}).click();
   const old = await row.elementHandle();
   item({...ask,status:"answered",answer:{choice:"answer",message:null,answers:{"Which?":"Blue"}}});
   await page.locator(".view .said").filter({hasText:"Blue"}).waitFor();
   check("late answer keeps the same expanded message",
     [await row.evaluate((current,old)=>current===old,old),await row.getByRole("button",{name:"Show less"}).count()],[true,1]);
   await page.close();
  }
  // The agent can die before it takes the first message of a turn. The message fails under the same ID.
  {
   const sent = {id:2,ts:now,kind:"user",text:"Please wait\n".repeat(30),uuid:"first",status:"sending",images:[]};
   const {page,item} = await open(browser,[text(1),sent]);
   const row = page.locator('main .view [data-key="2"]');
   await row.getByRole("button",{name:"Show all"}).click();
   await row.getByRole("button",{name:"Show less"}).focus();
   await row.evaluate(el=>{ window.old = el; getSelection().selectAllChildren(el.querySelector("p")); });
   item({...sent,status:"failed"});
   item({id:3,ts:now,kind:"turn",result:"failed",ms:0,error:"Agent exited"});
   await page.locator('main .view .turn[data-key="3"]').waitFor();
   await row.getByText("Unread by agent",{exact:true}).waitFor();
   check("sending to failed", await row.evaluate(el=>({
     focused: el.contains(document.activeElement),
     same: el===window.old,
     selected: getSelection().toString().includes("Please wait"),
     expanded: el.innerText.includes("Show less"),
   })), {focused:true,same:true,selected:true,expanded:true});
   await page.close();
  }
  // Opening older history can reveal a failed message earlier in the same range.
  {
   const items = Array.from({length:130},(_,i)=>text(i+1));
   const message = {ts:now,kind:"user",text:"Keep open\n".repeat(30),images:[]};
   items[4] = {...message,id:5,uuid:"failed",status:"failed"};
   items[14] = {...message,id:15,uuid:"later",status:"read"};
   const {page} = await open(browser,items);
   const row = page.locator('main .view [data-key="15"]');
   await row.getByRole("button",{name:"Show all"}).click();
   await page.getByRole("button",{name:"Show earlier messages"}).click();
   await page.locator('main .view [data-key="5"]').waitFor();
   check("older failure keeps later message expanded",await row.getByRole("button",{name:"Show less"}).count(),1);
   await page.close();
  }
  // Steps the agent starts while a message is still being sent stay listed, as they do once it is queued.
  {
   const running = id => ({...tool(id),status:"running",ended:null});
   const {page,item} = await open(browser,[text(1),{id:2,ts:now,kind:"user",text:"Next",uuid:"next",status:"sending",images:[]}]);
   item(running(3));
   item(running(4));
   await page.waitForFunction(()=>document.querySelectorAll("main .view .tools .tool").length===2 ||
     document.querySelector("main .view .tools .sum")!==null);
   check("both steps remain visible", await page.locator("main .view .tools .tool").count(), 2);
   check("running steps folded while a message is being sent", await page.locator("main .view .tools .sum").count(), 0);
   await page.close();
  }
  // A message being sent keeps the spacing after a tool that it has once the server takes it.
  const {page} = await open(browser, [text(1), tool(2)]);
  const box = page.locator("main textarea").first();
  await box.fill("Next");
  await box.press("Enter");
  await page.locator("main .view").getByText("Sending",{exact:true}).waitFor();
  check("space between a tool and a message being sent", await page.locator("main .view .row").evaluateAll(rows=>
    Math.round(rows.at(-1).getBoundingClientRect().top-rows.at(-2).getBoundingClientRect().bottom)), 20);
  assert.equal(failed.length, 0, `${name}\n${failed.join("\n")}`);
 } finally { await browser.close(); }
 require("./probe-result.cjs")("queued-group", name);
}
})().catch(e=>{ console.error(e.message); process.exitCode=1; });
