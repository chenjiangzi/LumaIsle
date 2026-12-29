'use strict';
importScripts('pair.js','operate.js');

let active;
const sleep=ms=>new Promise(r=>setTimeout(r,ms));
const app='https://gemini.google.com/app';
const onGemini=url=>/^https:\/\/gemini\.google\.com\/(?:u\/0\/)?app(?:\/[\w-]+)?\/?(?:[?#].*)?$/.test(url||'');
const error=code=>Object.assign(new Error(code),{code});
async function post(run,route,data={}) {
  const r=await fetch(run.origin+'/lumaisle/'+route,{
    method:'POST',redirect:'error',cache:'no-store',credentials:'omit',
    signal:AbortSignal.timeout(10000),
    headers:{authorization:'Bearer '+run.id,'Content-Type':'application/json'},
    body:JSON.stringify(data)
  });
  if (!r.ok) throw error('cancelled');
  return r;
}

// Only a paired local instance may initiate a job. The extension never
// discloses the installation identifier to a page or to an unpaired server.
chrome.runtime.onMessageExternal.addListener((msg,sender,respond)=>{
  if(!sender.tab || sender.frameId!==0 || !/^http:\/\/127\.0\.0\.1:\d+\/lumaisle-gemini(?:#[0-9a-f]{48})?$/.test(sender.url) ||
      !/^[0-9a-f]{48}$/.test(msg?.job)) return;
  if(active){respond('busy');return;}
  const run={origin:new URL(sender.url).origin,id:msg.job,tab:sender.tab.id};
  active=run;
  start(run,respond).finally(()=>{if(active===run)active=null;});
  return true;
});

async function start(run,respond) {
  let paired=false;
  try {
    const claim=await (await post(run,'claim')).json();
    if (claim.pair!==LUMA_INSTALL) {respond('unpaired');return;}
    paired=true;
    respond('ready');
    const task=await (await post(run,'task')).json();
    const recover=task.resume!=null;
    const reference=task.refKind!=null;
    if(typeof task.check!=='boolean' || !Array.isArray(task.images) ||
       (recover && (task.check || !/^[0-9a-f]{12,64}$/i.test(task.resume))) ||
       (reference && !['outfit','background'].includes(task.refKind))) throw error('invalid');
    if(task.check || recover) {
      if(task.images.length!==0) throw error('invalid');
    } else if(reference ? task.images.length!==3 : ![1,2].includes(task.images.length)) {
      throw error('attachment');
    }
    run.check=task.check;
    run.recover=recover;
    run.reference=reference;
    await chrome.tabs.update(run.tab,{url:recover ? app+'/'+task.resume : app});
    let ready=false;
    for(let i=0;i<180;i++) {
      const tab=await chrome.tabs.get(run.tab);
      if(onGemini(tab.url) && tab.status==='complete' && !tab.pendingUrl){ready=true;break;}
      if(i%8===0)await post(run,'stage',{stage:'opening'});
      await sleep(500);
    }
    if(!ready) throw error('loading');
    const inject=()=>chrome.scripting.executeScript({
      target:{tabId:run.tab},world:'ISOLATED',func:operate,args:[task]
    });
    let [frame]=await inject();
    if(!frame?.result && !run.document && (recover || task.check)){
      const tab=await chrome.tabs.get(run.tab);
      if(!onGemini(tab.url) || tab.pendingUrl)throw error('navigation');
      await sleep(1000);
      [frame]=await inject();
    }
    if(!frame?.result?.ok){
      run.counts=frame?.result?.counts;
      throw error(frame?.result?.error||'controls');
    }
    if(task.check){await post(run,'checked');return;}
    if(!run.armed)throw error('download');
    for(let i=0;i<180;i++) {
      if(i%6===0){
        const current=await chrome.tabs.get(run.tab);
        if(!onGemini(current.url) || current.pendingUrl ||
           (run.conversation && !new URL(current.url).pathname.replace(/\/$/,'').endsWith('/'+run.conversation)))throw error('navigation');
        await post(run,'stage',{stage:'download',match:run.match});
      }
      if(run.ambiguous)throw error('ambiguous');
      if(run.downloadId!==undefined) {
        const [item]=await chrome.downloads.search({id:run.downloadId});
        if(!item || item.state==='interrupted')throw error('download');
        if(item.state==='complete') {
          if(!item.filename.replaceAll('\\','/').endsWith('/'+run.name))throw error('name');
          await post(run,'result',{file:item.filename});
          return;
        }
      }
      await sleep(500);
    }
    throw error('download');
  } catch(e) {
    if(!paired){try{respond('failed');}catch{} return;}
    const code=/^[a-z_]{1,32}$/.test(e?.code)?e.code:'navigation';
    await post(run,'error',{code,counts:run.counts}).catch(()=>{});
  }
}

chrome.runtime.onMessage.addListener((msg,sender,respond)=>{
  const run=active;
  if(!run || sender.tab?.id!==run.tab || sender.frameId!==0 || !onGemini(sender.url) ||
     msg?.kind!=='luma-stage' || !['ready','photo','mask','reference','sending','waiting','download'].includes(msg.stage))return;
  if (((run.check || run.recover) && ['photo','mask','reference','sending'].includes(msg.stage)) ||
      (msg.stage==='reference' && !run.reference)) {respond(false);return;}
  if (run.document && sender.documentId!==run.document){respond(false);return;}
  run.document=sender.documentId;
  // Chrome's sender.url can be the document's initial /app URL after the SPA
  // creates a conversation via history.replaceState. The isolated script also
  // sends the current validated suffix. Reject conflicting non-empty ids.
  const docId=/^\/(?:u\/0\/)?app\/([a-f0-9]{12,64})\/?$/i.exec(new URL(sender.url).pathname)?.[1];
  const pageId=typeof msg.conversation==='string' && /^[a-f0-9]{12,64}$/i.test(msg.conversation) ? msg.conversation : undefined;
  if(docId && pageId && docId!==pageId){respond(false);return;}
  const conversation=pageId || docId;
  if(run.conversation && run.conversation!==conversation){respond(false);return;}
  if(conversation)run.conversation=conversation;
  post(run,'stage',{stage:msg.stage,conversation}).then(()=>{
    if(msg.stage==='download' && !run.check && !run.armed) run.armed=Date.now();
    respond(run===active);
  }).catch(()=>respond(false));
  return true;
});

// Chrome supplies the actual download id. Never scan the Downloads directory,
// read other tabs, fetch a model-supplied URL, or pick the most recent file.
chrome.downloads.onDeterminingFilename.addListener((item,suggest)=>{
  const run=active;
  if(!run?.armed || Date.now()-run.armed>60000 || item.byExtensionId ||
     !Number.isFinite(Date.parse(item.startTime)) || Date.parse(item.startTime)<run.armed-1000) {
    suggest();return;
  }
  const source = item.referrer || '';
  const refId = /^https:\/\/gemini\.google\.com\/(?:u\/0\/)?app\/([\w-]+)(?:\/|[?#]|$)/i.exec(source)?.[1];
  const geminiRef = onGemini(source) || source==='https://gemini.google.com/';
  const file = item.filename.split(/[\\/]/).pop();
  const generated = /^Gemini_Generated_Image_[a-z0-9_-]{6,}(?: \(\d+\))?\.(?:png|jpe?g|webp)$/i.test(file);
  const blob = /^blob:https:\/\/gemini\.google\.com\//.test(item.url);
  const google = /^https:\/\/(?:(?:[\w-]+\.)*googleusercontent\.com|gemini\.google\.com)\//.test(item.url);
  const inline = /^data:image\/(?:png|jpeg|webp);base64,/i.test(item.url);
  const localBlob = /^(?:blob:null\/|blob:https:\/\/(?:[\w-]+\.)*(?:googleusercontent\.com|google\.com)\/)/i.test(item.url);
  const binaryData = /^data:(?:application\/octet-stream|image\/(?:png|jpeg|webp))[^,]{0,100};base64,/i.test(item.url);
  const unnamed = !item.url || item.url==='about:blank';
  const canonical = /^Gemini_Generated_Image_[a-z0-9]{16}(?: \(\d+\))?\.png$/i.test(file);
  if(generated || blob)run.match=[generated,blob,google,inline,geminiRef,!!source,!!refId,
    localBlob,binaryData,unnamed,canonical,/^data:/.test(item.url),/^blob:/.test(item.url),/^https:/.test(item.url)].map(Number);
  // SPA referrers may be /app or omitted. A different conversation must
  // never be accepted. For CDN downloads require Google's generated filename.
  if ((refId && run.conversation && refId!==run.conversation) || (source && !geminiRef) ||
      (item.mime && !/^(?:image\/(?:png|jpeg|webp)|application\/octet-stream)$/i.test(item.mime))) {
    suggest();return;
  }
  const ext=({'image/png':'png','image/jpeg':'jpg','image/webp':'webp'})[item.mime] ||
    /\.(png|jpe?g|webp)$/i.exec(item.filename)?.[1].toLowerCase();
  if(!ext){suggest();return;}
  function accept(){
    if(run!==active || run.downloadId!==undefined){run.ambiguous=true;suggest();return;}
    run.downloadId=item.id;
    run.name='LumaIsle/'+run.id+'.'+ext;
    suggest({filename:run.name,conflictAction:'uniquify'});
  }
  if(blob || (generated && (google || (geminiRef && inline)))){accept();return;}
  // Some Chrome builds supply an opaque local object for a download made
  // by the image menu. Only allow that specific export in our live document.
  if(!(canonical && run.document && run.conversation && !source &&
       (localBlob || binaryData || unnamed) && Date.now()-run.armed<60000)){
    suggest();return;
  }
  chrome.tabs.get(run.tab).then(tab=>{
    if(tab.pendingUrl || !onGemini(tab.url) ||
       !new URL(tab.url).pathname.endsWith('/'+run.conversation)){suggest();return;}
    accept();
  },()=>suggest());
  return true;
});
