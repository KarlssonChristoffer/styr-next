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
   const page=await browser.newPage({locale:"sv-SE",viewport:{width:1366,height:820}});
   page.setDefaultTimeout(4000);
   const failures=[];
   page.on("pageerror",e=>failures.push(e.name));
   page.on("request",r=>{if(!r.url().startsWith(origin+"/")||r.method()!=="GET"||r.url().includes("/api/")) failures.push("request")});
   page.on("response",r=>{if(!r.ok()) failures.push("HTTP "+r.status())});
   page.on("requestfailed",()=>failures.push("asset failed"));
   page.on("websocket",()=>failures.push("socket"));
   const response=await page.goto(origin);
   assert.equal(await page.locator("html").getAttribute("lang"),"en");
   assert.equal(await page.evaluate(()=>navigator.language),"sv-SE");
   assert(response.headers()["content-security-policy"].includes("connect-src 'none'"));
   assert.equal(await page.locator("#demo span").textContent(),"Sample data · "+version);
   await page.getByText("Sample data",{exact:false}).first().waitFor();
   await page.locator("main .answer").first().waitFor();
   await page.evaluate(()=>document.fonts.ready);
   assert.equal(await page.getByRole("textbox",{name:"Message",exact:true}).count(),1);
   assert.equal(await page.getByRole("button",{name:"Attach image"}).count(),1);
   assert.equal(await page.locator("#reset").innerText(),"Reset");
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
     // IntersectionObserver includes clipping by scrolling ancestors.
     for(const target of targets){
      const locator=typeof target==="string"?page.locator(target):target;
      const visible=await locator.evaluate(el=>new Promise(resolve=>{
       const observer=new IntersectionObserver(([entry])=>{
        observer.disconnect();
        resolve(entry.intersectionRatio>=0.99 && el.scrollWidth<=el.clientWidth+1);
       });
       observer.observe(el);
      }));
      if(!visible) failures.push(label+" "+stage+" "+locator+" clipped");
     }
     const problems=await page.evaluate(()=>{
      const errors=[];
      for(const el of document.querySelectorAll("html,body,#demo,.app,main,.view,.decision,.what,.composer,nav .scroll")){
       if(el.scrollWidth>el.clientWidth+1) errors.push(el.tagName+" sideways scroll");
      }
      const view=document.querySelector("main .view");
      if(view && document.querySelector(".decision") && view.clientHeight<40) errors.push("conversation collapsed");
      return errors;
     });
     for(const issue of problems) failures.push(label+" "+stage+" "+issue);
    }
    if(name==="chrome" && width===390) await page.screenshot({path:"mobile.png"});
    if(width<=430){
     const choices=page.locator(".composer .trigger");
     assert.equal(await choices.count(),2);
     for(const trigger of await choices.all()){
      assert(await trigger.evaluate(el=>[...el.querySelectorAll("span")].every(s=>s.scrollWidth<=s.clientWidth+1)),"Read the default choice");
      await trigger.click();
      const menu=page.locator(".composer .menu");
      await menu.waitFor();
      await page.keyboard.press("ArrowDown");
      const bounds=await menu.boundingBox();
      assert.equal(await page.evaluate(()=>window.scrollX),0,"Opening a menu must not pan the page");
      assert(bounds.x>=7 && bounds.x+bounds.width<=width-7,"Keep both menu edges inside the screen");
      await page.keyboard.press("Escape");
      await menu.waitFor({state:"hidden"});
      assert(await trigger.evaluate(el=>el===document.activeElement),"Return keyboard focus to the choice");
     }
    }
    const nav=page.locator("nav");
    if(width<=760) assert(await nav.isHidden());
    if(await nav.isHidden()) await page.locator("#switch").click();
    const row=page.locator("button.thread").filter({hasText:"Review backup job"}).first();
    await row.waitFor();
    await inspect("list",[row.locator(".title"),"#demo span","#reset"]);
    await row.click();
    await page.locator("main .ask").waitFor();
    assert.equal(await page.locator(".ask pre").innerText(),"tail -n 20 backup.log");
    const input=page.locator(".composer textarea");
    assert(await input.evaluate(el=>{
     const ctx=document.createElement("canvas").getContext("2d");
     ctx.font=getComputedStyle(el).font;
     return ctx.measureText(el.placeholder).width<=el.clientWidth;
    }),label+" read the whole alternative to approval");
    // Styr ignores accidental answers for the first 400 ms.
    await page.waitForTimeout(500);
    await inspect("ask",[".view .answer .author",".view .answer p",".ask pre",".ask footer button:first-child",".ask footer button:last-child",".composer"]);
    await page.getByRole("button",{name:/Deny command/}).first().click();
    const reply=page.getByText("No command ran.",{exact:false}).first();
    await reply.waitFor();
    await inspect("reply",[reply,".composer"]);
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
