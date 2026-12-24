// Standalone example transport. No Styr service or real credentials.
const previewToken="demo";
sessionStorage.server = JSON.stringify({port: 0, token: previewToken});
localStorage.open = "chat";
const now = Date.now();
const threads = [
  {id:"review", title:"Review backup job", state:"needs_you", wants:{what:"permission",tool:"Bash",text:"tail -n 20 backup.log"}},
  {id:"work", title:"Test restart on Windows", state:"working", activity:{phase:"thinking",since:now}},
  {id:"chat", title:"Drafts by thread", state:"idle"},
  {id:"history", title:"Long conversations", state:"idle"}
].map((t,i)=>({...t, cwd:"/demo/styr-next", created:now-600000, updated:now-i*90000}));
const question=text=>({kind:"user",uuid:"sample",status:"read",images:[],text});
const reply=text=>({kind:"text",done:true,text});
const turn={kind:"turn",result:"done",ms:14000};
const talks={
 chat:[question("What happens if I switch threads while typing?"),
   reply("I’ll switch between two threads and reopen the window."),
   {kind:"tool",tool_id:"read",name:"Read",input:{file_path:"drafts.ts"},status:"ok",images:[],output:""},
   reply("**Each thread keeps its own draft.** When you return, your text is still in the message box.\n\nTry it here. Type a few words, open another thread and switch back."),turn],
 work:[question("Check that this thread survives a restart."),reply("I’ll compare the messages before and after the restart.")],
 review:[question("Check last night’s backup."),reply("I’d like to read the last 20 lines of the report."),
   {kind:"ask",what:"permission",tool:"Bash",request:crypto.randomUUID(),rules:[],status:"open",input:{command:"tail -n 20 backup.log"}}],
 history:[question("How do long threads affect loading time?"),reply("In the test, the response was 16 MB for 10,000 entries and 81 MB for 50,000.\n\nLoading entries in batches would reduce the initial response size."),turn]
};
const revisions=new Map();
for(const [id,items] of Object.entries(talks)){
 revisions.set(id,1);
 items.forEach((item,i)=>items[i]={...item,id:i+1,ts:now-400000+i*2000});
}
let socket;
window.WebSocket=class {
 constructor(){socket=this;queueMicrotask(()=>this.onopen())}
 send(){this.emit({t:"hello"});setInterval(()=>this.emit({t:"beat"}),20000)}
 emit(event){this.onmessage({data:JSON.stringify(event)})}
};
function update(thread,event){
 const rev=revisions.get(thread)+1;
 revisions.set(thread,rev);
 socket.emit({thread,rev,...event});
}
function append(id,item){
 const row={...item,id:talks[id].length+1,ts:Date.now()};
 talks[id].push(row);
 update(id,{t:"item",item:row});
}
window.fetch=async (url,options={})=>{
 const path=new URL(url).pathname;
 if(path==="/api/state")return Response.json({folders:[],threads,claude:true,limit:null,decision_ids:1});
 const [,id,action]=path.match(/^\/api\/threads\/(\w+)(?:\/(send|answer|v1\/answer))?$/)||[];
 const thread=threads.find(t=>t.id===id);
 if(thread && !action && options.method==="GET")return Response.json({items:talks[id],rev:revisions.get(id)});
 if(thread && options.method==="POST"){
  const body=JSON.parse(options.body);
  // Both preview clients send the question ID, including on the older route.
  if((action==="v1/answer" || action==="answer") && thread.state==="needs_you"){
   const item=talks[id].at(-1);
   if(item.kind!=="ask" || item.status!=="open" || body.request!==item.request){
    return Response.json({error:"This question is no longer open."},{status:409});
   }
   if(body.choice!=="allow" && body.choice!=="deny"){
    return Response.json({error:"Choose Allow once or Deny command."},{status:400});
   }
   item.status=body.choice==="deny"?"denied":"allowed";
   update(id,{t:"item",item});
   thread.state="idle";delete thread.wants;
   update(id,{t:"thread",data:thread});
   append(id,reply("Decision saved in this preview. No command ran."));
   append(id,turn);
   return Response.json({});
  }
  if(action==="send" && !body.images?.length){
   append(id,{...question(body.text),uuid:body.uuid});
   append(id,reply("This is a sample reply. No agent received your message."));
   append(id,turn);
   return Response.json({});
  }
 }
 return Response.json({error:"This action is only available in the desktop app."},{status:403});
};
// The floating button is a sibling of the scrolling conversation.
document.addEventListener("DOMContentLoaded",()=>{
 document.querySelector("#app").addEventListener("wheel",e=>{
  const button=e.target.closest(".to-end");
  if(!button || e.ctrlKey || e.metaKey || e.shiftKey || !e.deltaY || !e.cancelable) return;
  const view=button.closest(".talk").querySelector(".view");
  const unit=e.deltaMode===WheelEvent.DOM_DELTA_PAGE ? view.clientHeight :
   e.deltaMode===WheelEvent.DOM_DELTA_LINE ? parseFloat(getComputedStyle(view).lineHeight) : 1;
  const before=view.scrollTop;
  view.scrollTop+=e.deltaY*unit;
  if(view.scrollTop!==before) e.preventDefault();
 },{passive:false});
});
const toggle=document.querySelector("#switch");
function showList(open){
 document.body.classList.toggle("show-list",open);
 toggle.textContent=open?"Chat":"Threads";
}
toggle.onclick=()=>showList(!document.body.classList.contains("show-list"));
document.addEventListener("click",e=>{if(e.target.closest("nav button.thread,nav button.new"))showList(false)},true);
document.querySelector("#reset").onclick=async ()=>{
 // Match the preview's draft and outbox scope without touching other servers or unowned records.
 const digest=await crypto.subtle.digest("SHA-256",new TextEncoder().encode(previewToken));
 const scope=Array.from(new Uint8Array(digest),b=>b.toString(16).padStart(2,"0")).join("");
 const draftPrefix="thread-draft:"+scope+":";
 // Remove recovery markers before navigation snapshots the current history entry.
 const state={...history.state};
 let changed=false;
 for(const field of ["styrImages","styrCleared"]){
  const marks={...state[field]};
  const owned=Object.keys(marks).filter(key=>key.startsWith(draftPrefix));
  if(!owned.length) continue;
  for(const key of owned) delete marks[key];
  if(Object.keys(marks).length) state[field]=marks;
  else delete state[field];
  changed=true;
 }
 if(changed) history.replaceState(state,"");
 // Register after the window's pagehide checkpoint so even a blocked first write is discarded.
 window.addEventListener("pagehide",()=>{
  for(const storage of [localStorage,sessionStorage]){
   for(const key of Object.keys(storage)){
    // A duplicate that has not loaded yet may still need a pinned picture.
    if(key.startsWith(draftPrefix+"picture-pin:")) continue;
    if(key.startsWith(draftPrefix) || key.startsWith("server-outgoing:"+scope+":")){
     storage.removeItem(key);
    }
   }
  }
 },{once:true});
 location.reload();
};
