// Standalone example transport. No Styr service or real credentials.
sessionStorage.server = JSON.stringify({port: 0, token: "demo"});
localStorage.open = "chat";
const now = Date.now();
const threads = [
  {id:"review", title:"Granska backupjobbet", state:"needs_you", wants:{what:"permission",tool:"Bash",text:"tail -n 20 backup.log"}},
  {id:"work", title:"Prova omstart på Windows", state:"working", activity:{phase:"thinking",since:now}},
  {id:"chat", title:"Behåll utkast vid trådbyte", state:"idle"},
  {id:"history", title:"Långa konversationer", state:"idle"}
].map((t,i)=>({...t, cwd:"/demo/styr-next", created:now-600000, updated:now-i*90000}));
const question=text=>({kind:"user",uuid:"sample",status:"read",images:[],text});
const reply=text=>({kind:"text",done:true,text});
const turn={kind:"turn",result:"done",ms:14000};
const talks={
 chat:[question("Vad händer om jag byter tråd medan jag skriver?"),
   reply("Jag provar att växla mellan två trådar och sedan öppna fönstret igen."),
   {kind:"tool",tool_id:"read",name:"Read",input:{file_path:"drafts.ts"},status:"ok",images:[],output:""},
   reply("**Utkastet följer med tråden.** När du kommer tillbaka ligger texten kvar i skrivrutan.\n\nProva själv genom att skriva några ord här, öppna en annan tråd och växla tillbaka."),turn],
 work:[question("Kontrollera att tråden finns kvar efter en omstart."),reply("Jag jämför meddelandena före och efter omstarten.")],
 review:[question("Kontrollera nattens säkerhetskopia."),reply("Jag vill läsa de sista 20 raderna i rapporten."),
   {kind:"ask",what:"permission",tool:"Bash",request:"demo",rules:[],status:"open",input:{command:"tail -n 20 backup.log"}}],
 history:[question("Hur påverkar långa trådar laddningstiden?"),reply("Vid 10 000 poster var svaret i provet 16 MB. Vid 50 000 var det 81 MB.\n\nAtt läsa en del i taget skulle ge ett mindre första svar."),turn]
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
 if(path==="/api/state")return Response.json({folders:[],threads,claude:true,limit:null});
 const [,id,action]=path.match(/^\/api\/threads\/(\w+)(?:\/(\w+))?$/)||[];
 const thread=threads.find(t=>t.id===id);
 if(thread && !action && options.method==="GET")return Response.json({items:talks[id],rev:revisions.get(id)});
 if(thread && options.method==="POST"){
  const body=JSON.parse(options.body);
  if(action==="answer" && thread.state==="needs_you"){
   const item=talks[id].at(-1);
   item.status=body.choice==="deny"?"denied":"allowed";
   update(id,{t:"item",item});
   thread.state="idle";delete thread.wants;
   update(id,{t:"thread",data:thread});
   append(id,reply("Exempelbeslut sparat i vyn. Inget kommando kördes."));
   append(id,turn);
   return Response.json({});
  }
  if(action==="send" && !body.images?.length){
   append(id,{...question(body.text),uuid:body.uuid});
   append(id,reply("Det här är ett lokalt provsvar. Meddelandet skickades inte till någon agent."));
   append(id,turn);
   return Response.json({});
  }
 }
 return Response.json({error:"Den åtgärden finns bara i skrivbordsappen."},{status:403});
};
const toggle=document.querySelector("#switch");
function showList(open){
 document.body.classList.toggle("show-list",open);
 toggle.textContent=open?"Samtal":"Trådar";
}
toggle.onclick=()=>showList(!document.body.classList.contains("show-list"));
document.addEventListener("click",e=>{if(e.target.closest("nav button.thread,nav button.new"))showList(false)},true);
document.querySelector("#reset").onclick=()=>{
 for(const key of Object.keys(localStorage)) localStorage.removeItem(key);
 location.reload();
};
