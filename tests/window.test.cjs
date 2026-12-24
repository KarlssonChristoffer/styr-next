const {chromium, firefox, webkit} = require("playwright-core");
const assert = require("node:assert/strict");
const path = require("node:path");
// Refusing must send one denial and never an approval. The "Deny" button leaves typed words in the box;
// the send button is what delivers them as the reason.
async function denials(page) {
 const box = page.locator("main textarea");
 const reason = "Läs bara, ändra ingenting.";
 const sent = [];
 const record = r => { if (new URL(r.url()).pathname.endsWith("/answer")) sent.push([r.method(), new URL(r.url()).pathname, r.postDataJSON()]); };
 page.on("request", record);
 for (const [button, body, left] of [
   [/^Deny command/, {request:"test",choice:"deny"}, reason],
   ["Send", {request:"test",choice:"deny",message:reason}, ""],
 ]) {
   await page.reload();
   await page.locator("nav button.thread").filter({hasText:"Review backup job"}).click();
   await page.locator("main .ask").waitFor();
   // The permission card ignores accidental input for its first 400 ms.
   await page.waitForTimeout(450);
   await box.fill(reason);
   sent.length = 0;
   const answered = page.waitForResponse("**/answer");
   await page.getByRole("button",{name:button}).click();
   await answered;
   // Give a second, unwanted answer time to show up.
   await page.waitForTimeout(300);
   assert.deepEqual(sent, [["POST","/api/threads/review/v1/answer",body]]);
   assert.equal(await box.inputValue(), left);
 }
 page.off("request", record);
}
(async()=>{
for (const [name, engine] of Object.entries({firefox,chrome:chromium,webkit})) {
 let browser;
 try {
 browser = await engine.launch(name==="chrome" ? {channel:"chrome"} : {});
 const page=await browser.newPage();
 page.setDefaultTimeout(4500);
 const errors=[];
 let answers = 0;
 page.on("request", r => { if (new URL(r.url()).pathname.endsWith("/answer")) answers++; });
 page.on("pageerror", e=>errors.push(e.name));
 await page.routeWebSocket("**/ws", ws=>ws.onMessage(()=>ws.send(JSON.stringify({t:"hello"}))));
 let release;
 const delay=new Promise(r=>release=r);
 let acceptWithdrawal;
 const withdrawal=new Promise(r=>acceptWithdrawal=r);
 const thread={id:"trial",title:"Provtråd",cwd:"/tmp/project",state:"working",created:1,updated:1};
 const now = Date.now();
 const active = {state:"working",created:now,updated:now,activity:{phase:"thinking",since:now}};
 const review = {...active,id:"review",title:"Review backup job",cwd:"ssh://studio/projects/drift",state:"needs_you",
   activity:null,wants:{what:"permission",tool:"Bash",text:"tail -n 20 backup.log"},updated:now-70000};
 const chat = {...active,id:"chat",title:"Återställ utkast vid trådbyte",cwd:"/tmp/styr-next",branch:"morning",
   state:"idle",activity:null,updated:now-90000,pr:{url:"https://example.org/pull/2",number:2,isDraft:true,state:"OPEN",checks:"passed"}};
 const threads = [review,{...active,id:"rules",title:"Kontrollera namngivning",cwd:"ssh://studio/projects/verktyg"},
   {...thread,...active},chat,{...chat,id:"done",archived:true,title:"Äldre tråd"}];
 const messages = [
   {kind:"user",uuid:"a",status:"read",images:[],text:"Vad händer om jag tar tillbaka ett meddelande och byter tråd innan servern svarar?"},
   {kind:"text",done:true,text:"Jag följer meddelandet från chatten till det sparade utkastet och provar med ett fördröjt svar."},
   {kind:"tool",tool_id:"read",name:"Read",input:{file_path:"drafts.ts"},status:"ok",images:[],output:""},
   {kind:"text",done:true,text:"Jag hittade ett fel. När du bytte tråd försvann den gamla skrivrutan innan servern hann svara. Då kunde meddelandet gå förlorat.\n\n**Nu hamnar meddelandet i rätt tråd.** Om det redan finns ett utkast läggs den återtagna texten ovanför det du har skrivit. Bilder följer också med.\n\nJag provade samma fördröjning i Firefox, Chrome och WebKit. Alla tre behöll både texten och bilden."},
   {kind:"turn",result:"done",ms:33000}
 ].map((m,i)=>({...m,id:i+1,ts:chat.updated}));
 const item={kind:"user",uuid:"test",id:1,ts:1,images:[],text:"Återtaget",status:"queued"};
 await page.route("**/*",async route=>{
 const url=new URL(route.request().url());
 if (url.pathname==="/api/threads/rules") return route.fulfill({json:{rev:1,items:[
   messages[0],{...messages[1],text:"Ett längre svar.\n\n".repeat(80)+ "## Verifierat\n\n| Kontroll | Resultat |\n| --- | --- |\n| \u0060npm test\u0060 | Godkänt |\n\nSista raden"}
 ]}});
 if (url.pathname==="/api/threads/chat") return route.fulfill({json:{rev:1,items:messages}});
 if (url.pathname==="/api/threads/review") return route.fulfill({json:{rev:1,items:[
   {...messages[0],text:"Kontrollera nattens säkerhetskopia utan att ändra några filer."},
   {...messages[1],text:"Jag vill läsa rapporten från nattens körning. Kommandot visar de senaste 20 raderna."},
   {kind:"ask",id:3,ts:now,what:"permission",tool:"Bash",request:"test",rules:[],status:"open",input:{command:"tail -n 20 backup.log"}}
 ]}});
 if (url.pathname==="/api/trust") return route.fulfill({json:{trusted:false,git:false}});
 if (url.pathname==="/api/state") return route.fulfill({json:{folders:[],threads,decision_ids:1,claude:true,limit:null}});
 if (url.pathname==="/api/threads/trial") return route.fulfill({json:{rev:1,items:[item]}});
 if (url.pathname==="/api/threads/trial/withdraw" && route.request().method()==="GET") return route.fulfill({json:{withdrawn:false}});
 if (url.pathname==="/api/threads/trial/withdraw") { await withdrawal; return route.fulfill({json:{}}); }
 if (url.pathname==="/api/threads") {await delay;return route.fulfill({status:503,json:{error:"Provfel"}})}
 if(url.pathname.startsWith("/api/")) return route.fulfill({json:{}});
 if(url.origin!=="http://127.0.0.1:1430")return route.abort();
 return route.fulfill({path:path.join("app/dist",url.pathname==="/"?"index.html":url.pathname)});
 });
 const scope = require("node:crypto").createHash("sha256").update("fixture").digest("hex");
 await page.addInitScript(scope => {
   if (!sessionStorage.probed) {
     localStorage.setItem("thread-draft:"+scope+":new", JSON.stringify({text:"",images:[],pending:[],creating:{text:"Avbrutet",images:[]}}));
     sessionStorage.probed = "yes";
   }
 },scope);
 await page.goto("http://127.0.0.1:1430/#port=1430&token=fixture");
 await page.getByText("choose folder",{exact:true}).first().click();
 await page.getByText("SSH folder",{exact:true}).first().click();
 const input=page.locator("#remote-folder");
 await input.fill("ssh://-v/path");
 const ok=page.getByRole("button",{name:"Choose",exact:true});
 assert(await ok.isDisabled());
 await input.fill("ssh://example.invalid/tmp/test");
 await ok.click();
 const box=page.locator("textarea").first();
 assert.equal(await box.inputValue(), "Avbrutet");
 await page.getByText("Do you trust example.invalid · test?",{exact:true}).waitFor();
 assert.equal(await page.getByText("ssh://example.invalid/tmp/test",{exact:true}).count(),1);
 await page.getByRole("button",{name:"Choose another folder"}).click();
 await page.getByRole("listbox").waitFor();
 await page.keyboard.press("Escape");
 await page.getByRole("button",{name:"Yes, trust this folder"}).click();
 await box.fill("Första");
 const sent=page.waitForRequest("**/api/threads");
 await page.locator("button.send:enabled").first().waitFor();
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
 const openThread = page.locator("button.thread").filter({hasText:"Provtråd"});
 await openThread.click();
 await box.fill("Utkast");
 const withdrawing = page.waitForRequest("**/withdraw");
 await page.getByRole("button",{name:"Take back",exact:true}).click();
 await withdrawing;
 await page.locator("button.new").click();
 await page.locator("div.new").waitFor();
 acceptWithdrawal();
 await openThread.click();
 await page.waitForFunction(()=>document.querySelector("main .composer textarea")?.value==="Återtaget\nUtkast",null,{timeout:2500});
 assert.equal(await box.inputValue(),"Återtaget\nUtkast");
 console.log(name,"withdrawal after switching threads passed");
 await page.setViewportSize({width:1360,height:850});
 const capture = async view => {
   await page.evaluate(()=>document.fonts.ready);
   if (name==="chrome" && process.env.SHOTS) await page.screenshot({path:process.env.SHOTS+"-"+view+".png",animations:"disabled"});
 };
 await page.getByText(chat.title,{exact:true}).click();
 await page.getByText("Nu hamnar meddelandet i rätt tråd.").waitFor();
 await capture("chat");
 const sendY = (await page.locator("button.send").boundingBox()).y;
 const start = await page.locator("main .mine").first().boundingBox();
 await page.keyboard.press("Control+j");
 await page.locator("main .ask").waitFor();
 await capture("ask");
 const firstLine = await page.locator("main .row.mine").boundingBox();
 assert(Math.abs(start.y-firstLine.y)<24,"Same starting point in idle and waiting threads");
 assert.equal((await page.locator("button.send").boundingBox()).y,sendY,"Stable send position across threads");
 const explanation = await page.locator("main .answer").last().boundingBox();
 const decision = await page.locator("main .ask").boundingBox();
 assert(decision.y - explanation.y - explanation.height < 100,"Keep the explanation by the decision");
 assert((await page.locator("main .ask").innerText()).includes("studio · drift"),"Project at decision");
 assert(start.y < 200,"Short conversation starts near the thread header");
 assert.equal(await page.locator("nav [aria-current=true] .project").innerText(),"studio · drift");
 await page.setViewportSize({width:760,height:480});
 const clip = await page.locator("main .view").boundingBox();
 const prompt = await page.locator("main .row.mine").boundingBox();
 assert(prompt.y >= clip.y,"Keep the short instruction visible above the permission");
 assert(await page.getByRole("button",{name:/Allow once/}).isVisible());
 for (const selector of ["main .ask","main textarea","button.send","main .stop"]) {
   const rect = await page.locator(selector).boundingBox();
   assert(rect.y >= 0 && rect.y + rect.height <= 480 && rect.x + rect.width <= 760,selector);
 }
 await box.fill("Skriv ett annat förslag.\n".repeat(12));
 const bottom = await page.locator("button.send").boundingBox();
 assert(bottom.y + bottom.height <= 480,"Long instructions keep send on screen");
 await box.fill("");
 await page.keyboard.press("Control+k");
 // The permission card ignores accidental input for its first 400 ms.
 await page.waitForTimeout(450);
 await page.keyboard.press("ArrowDown");
 await page.keyboard.press("Enter");
 await page.keyboard.type("drift");
 assert.equal(answers,0,"Search must not answer the permission request");
 assert.equal(await page.locator(".ask .marked").count(),0,"Search must not select a permission");
 assert.equal(await page.locator("nav .thread").count(),1);
 await page.keyboard.press("Escape");
 assert.equal(await page.locator("nav .thread").count(),4);
 await box.focus();
 const answered = page.waitForRequest("**/answer");
 await page.keyboard.press("ArrowDown");
 await page.keyboard.press("Enter");
 assert.equal((await answered).postDataJSON().choice, "allow");
 assert.equal(answers, 1);
 console.log(name,"conversation, next question, small window, search and intentional approval passed");
 await page.getByText(thread.title,{exact:true}).click();
 await page.getByRole("button",{name:"Model",exact:true}).click();
 const menu = await page.getByRole("listbox").boundingBox();
 assert(menu.x + menu.width <= 760,"Model menu fits the compact window");
 await page.keyboard.press("Escape");
 await page.getByRole("button",{name:"Agent permissions"}).click();
 const modes = await page.getByRole("listbox").boundingBox();
 assert(modes.y >= 0,"Permission menu stays on screen");
 await page.keyboard.press("Escape");
 await page.getByText("Kontrollera namngivning",{exact:true}).click();
 const view = page.locator("main .view");
 await page.getByText("Sista raden",{exact:true}).waitFor();
 await page.waitForFunction(()=>document.querySelector("main .view").scrollTop > 0);
 const table = await view.locator("table").boundingBox();
 const cell = await view.locator("th").last().boundingBox();
 assert(Math.abs(table.x + table.width - cell.x - cell.width) < 2,"Table rows span the reading column");
 assert(await view.evaluate(el=>el.scrollHeight-el.scrollTop-el.clientHeight < 2));
 await page.keyboard.press("Control+Home");
 assert.equal(await view.evaluate(el=>el.scrollTop),0);
 await page.keyboard.press("Control+End");
 assert(await view.evaluate(el=>el.scrollTop > 0));
 await denials(page);
 console.log(name,"denial by button and with a reason passed");
 assert.equal(errors.length,0);
 require("./probe-result.cjs")("window", name);
 } catch(e){console.log(name,e.name,String(e.message).split("\n")[0].slice(0,125)); process.exitCode=1}
 finally {await browser?.close()}
}
})();
