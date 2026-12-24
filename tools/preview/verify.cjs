const {firefox,chromium,webkit}=require("playwright-core");
const assert=require("node:assert/strict");
const version=process.argv[2];
assert.match(version,/^[a-f0-9]{8}$/);
const port=process.env.PREVIEW_TEST_PORT || "18741";
assert.match(port,/^[0-9]{1,5}$/);
const origin="http://127.0.0.1:"+port;
(async()=>{
 const all=[];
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
   const sizes=[[390,844],[320,568],[430,932]];
   for(const [width,height] of [...sizes,...sizes.map(([w,h])=>[h,w])]){
    await page.setViewportSize({width,height});
    await page.reload();
    await page.locator("main .answer").first().waitFor();
    await page.evaluate(()=>document.fonts.ready);
    const label=name+"-"+width;
    async function inspect(stage,targets){
     if(process.env.SHOTS) await page.screenshot({path:process.env.SHOTS+"/"+label+"-"+stage+".png"});
     // A visible element can still be cut off by a scrolling ancestor.
     const problems=await page.evaluate(selectors=>{
      const errors=[];
      for(const selector of selectors){
       const el=Array.from(document.querySelectorAll(selector)).at(-1);
       if(!el) throw Error(selector);
       const rect=el.getBoundingClientRect();
       let left=0,top=0,right=innerWidth,bottom=innerHeight;
       for(let p=el.parentElement;p;p=p.parentElement){
        if(getComputedStyle(p).overflow==="visible") continue;
        const box=p.getBoundingClientRect();
        left=Math.max(left,box.left);right=Math.min(right,box.right);
        top=Math.max(top,box.top);bottom=Math.min(bottom,box.bottom);
       }
       if(!rect.width || rect.left<left-1 || rect.top<top-1 || rect.right>right+1 || rect.bottom>bottom+1)
        errors.push(selector+" clipped");
      }
      for(const el of document.querySelectorAll("html,body,#demo,.app,main,.view,.decision,.what,.composer,nav .scroll")){
       if(el.scrollWidth>el.clientWidth+1) errors.push(el.tagName+" sideways scroll");
      }
      const view=document.querySelector("main .view");
      if(view && document.querySelector(".decision") && view.clientHeight<40) errors.push("conversation collapsed");
      return errors;
     },targets);
     for(const issue of problems) failures.push(label+" "+stage+" "+issue);
    }
    if(name==="chrome" && width===390) await page.screenshot({path:"mobile.png"});
    const nav=page.locator("nav");
    if(width<=760) assert(await nav.isHidden());
    if(await nav.isHidden()) await page.locator("#switch").click();
    const row=page.locator("button.thread").filter({hasText:"Granska backupjobbet"}).first();
    await row.waitFor();
    await inspect("list",["nav .thread.strong .title","#demo span","#reset"]);
    await row.click();
    await page.locator("main .ask").waitFor();
    assert.equal(await page.locator(".ask pre").innerText(),"tail -n 20 backup.log");
    // Styr ignores accidental answers for the first 400 ms.
    await page.waitForTimeout(500);
    await inspect("ask",[".ask pre",".ask footer button:first-child",".ask footer button:last-child",".composer"]);
    await page.getByRole("button",{name:/Neka kommandot/}).first().click();
    const reply=page.getByText("Inget kommando kördes.",{exact:false}).first();
    await reply.waitFor();
    await reply.scrollIntoViewIfNeeded();
    await inspect("reply",[".view .answer p",".composer"]);
    console.log(label,failures.filter(x=>x.startsWith(label)));
   }
   for(const selector of ["#demo","#demo button"]){
    const rgb=await page.locator(selector).first().evaluate(el=>getComputedStyle(el).backgroundColor.match(/\d+/g).slice(0,3).map(Number));
    if(Math.max(...rgb)-Math.min(...rgb)>4) failures.push(selector+" tinted");
   }
   await page.reload();
   await page.locator("main .answer").first().waitFor();
   all.push(...failures);
   if(!failures.length) console.log(name,version,"OK");
  } finally {await browser.close()}
 }
 assert.deepEqual(all,[]);
})().catch(e=>{console.error(e.message.slice(0,240));process.exitCode=1});
