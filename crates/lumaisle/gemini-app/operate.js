// Serialized by chrome.scripting.executeScript. Keep the operation self-contained.
async function operate(job) {
  const editorSelector = 'rich-textarea [contenteditable=true], .ql-editor[contenteditable=true], [role=textbox][contenteditable=true], .ProseMirror[contenteditable=true], textarea[aria-label*="Gemini"], [contenteditable=true][aria-label*="Gemini"]';
  const accountSelector = '[aria-label*="Google Account" i], [aria-label*="Google 账号"], [aria-label*="Google 帐号"], [aria-label*="Google 帳戶"], [aria-label*="Google 帳號"], a[href^="https://accounts.google.com/SignOutOptions"]';
  const sendSelector = 'button.send-button, button[data-test-id="send-button"], button[aria-label="Send message"], button[aria-label="Send"], button[aria-label="发送消息"], button[aria-label="发送"], button[aria-label="傳送訊息"], button[mattooltip="Send message"]';
  const stopSelector = 'button[aria-label^="Stop resp"], button[aria-label="Stop"], button[aria-label*="停止响应"], button[aria-label*="停止回覆"], button[aria-label*="停止生成"], button[mattooltip="Stop responding"]';
  const imageSelector = 'generated-image img, single-image img, img[data-test-id="generated-image"], img[alt*="AI generated" i], [aria-label*="AI generated" i] img, img[aria-label*="AI generated" i], img[alt*="AI 生成"], [aria-label*="AI 生成"] img';
  const moreSelector = 'button[aria-label="More options" i], button[aria-label="更多选项"], button[aria-label="更多選項"], button[aria-label="更多操作"]';
  const placeholder = '[contenteditable=false].placeholder, [aria-hidden=true].placeholder';
  const downloadSelector = 'download-generated-image-button button, [data-test-id="download-generated-image-button"] button, button[data-test-id="download-generated-image-button"], button[aria-label*="Download full" i], button[aria-label*="下载全尺寸"], button[aria-label*="下载完整尺寸"], button[aria-label*="下载原图"], button[aria-label*="下載完整尺寸"]';
  const busySelector = '[aria-busy=true], mat-progress-spinner, [role=progressbar]';
  const limit = /image generation limit|reached your (?:usage )?limit|limit reached|too many requests|达到.{0,12}(?:用量|上限)|已用完.{0,10}额度|已達.{0,12}上限/i;
  const normalized = text => text.replace(/[\s\u200b\ufeff]+/g, '');
  const all = (root, selector) => [...root.querySelectorAll(selector)];
  const visible = node => node.getClientRects().length > 0 && getComputedStyle(node).visibility === 'visible' &&
    !node.closest('[aria-hidden=true], [inert]');
  const shown = (root, selector) => all(root, selector).filter(visible);
  const enabled = node => node && !node.disabled && node.getAttribute('aria-disabled') !== 'true';
  const fail = code => { throw new Error(code); };
  let stage = '', reported = 0, sent = false, thread = '';
  const startPath = location.pathname.replace(/\/$/, '');
  const recover = job.resume!=null;
  const names=['01-image.png','02-mask.png','03-reference.png'];
  const roles=['photo','mask','reference'];
  const reference=job.refKind!=null;
  if (!Array.isArray(job.images) || (reference && !['outfit','background'].includes(job.refKind)) ||
      ((recover || job.check) && job.images.length)) return {ok:false,error:'attachment'};
  if (recover) {
    if (job.check || job.images?.length!==0 || !/^[a-f0-9]{12,64}$/i.test(job.resume) ||
        !/^\/(?:u\/0\/)?app\/[a-f0-9]{12,64}$/i.test(startPath) || !startPath.endsWith('/'+job.resume)) {
      return {ok:false,error:'navigation'};
    }
    sent=true;
    thread=startPath;
  }

  function guard() {
    if (location.origin !== 'https://gemini.google.com' || self !== top) fail('navigation');
    const path = location.pathname.replace(/\/$/, '');
    if (!recover && !/^\/(?:u\/0\/)?app$/.test(startPath)) fail('occupied');
    if (thread && path !== thread) fail('navigation');
    if (path !== startPath) {
      if (!sent || !path.startsWith(startPath + '/') || !/^[\w-]+$/.test(path.slice(startPath.length + 1))) fail('navigation');
      thread = path;
    }
    if (shown(document, '[role=dialog], [aria-modal=true], dialog[open]').length) fail('dialog');
    if (shown(document, 'a[href*="accounts.google.com/ServiceLogin"], a[aria-label="Sign in"], a[aria-label="登录"], a[aria-label="登入"]').length) fail('login');
    if (!sent && document.querySelector('user-query, model-response')) fail('occupied');
  }

  // A new stage and each heartbeat require explicit approval from the owner.
  // The final stage arms the download listener exactly once, before the click.
  async function report(next) {
    guard();
    let ok;
    try {
      const conversation=sent ? /^\/(?:u\/0\/)?app\/([a-f0-9]{12,64})\/?$/i.exec(location.pathname)?.[1] : undefined;
      ok = await chrome.runtime.sendMessage({kind:'luma-stage', stage:next, conversation});
    } catch { fail('cancelled'); }
    if (ok !== true) fail('cancelled');
    stage = next;
    reported = Date.now();
    guard();
  }

  async function until(seconds, code, test) {
    const end = Date.now() + seconds * 1000;
    do {
      guard();
      if (Date.now() - reported >= 2500) await report(stage);
      const value = test();
      if (value) return value;
      await new Promise(resolve => setTimeout(resolve, 250));
    } while (Date.now() < end);
    fail(code);
  }

  function editor() {
    const nodes = shown(document, editorSelector).filter(n => !n.matches('.ql-clipboard,[disabled],[readonly]') &&
      n.getBoundingClientRect().width >= 60 && n.getBoundingClientRect().height >= 8);
    const prompt = nodes.filter(n => /(?:prompt.*Gemini|Ask Gemini|询问 Gemini|向 Gemini|輸入提示)/i.test(n.getAttribute('aria-label')||''));
    if (prompt.length===1) return prompt[0];
    const rich = nodes.filter(n => n.matches('.ql-editor, .ProseMirror') && n.closest('rich-textarea, input-area-v2, input-area, chat-input'));
    if (rich.length===1) return rich[0];
    if (nodes.length > 1) fail('controls');
    return nodes[0];
  }

  function draft(node) {
    if (!node) return '';
    if (node instanceof HTMLTextAreaElement) return normalized(node.value);
    // A non-editable placeholder may be a child of the rich text editor.
    const clone=node.cloneNode(true);
    clone.querySelectorAll(placeholder+', .ProseMirror-trailingBreak').forEach(n=>n.remove());
    return normalized(clone.textContent);
  }

  function previews(count) {
    const boxes = shown(document, 'uploader-file-preview, uploader-image-preview, .file-preview, [data-test-id="file-preview"]');
    const items = boxes.filter(box => !boxes.some(other => other !== box && other.contains(box)));
    const images = items.length ? items.map(box => box.matches('img') ? box : box.querySelector('img')) :
      shown(document, 'img.file-preview-image, img.gem-attachment-style-img, img[alt="attachment"], img[data-test-id="image-preview"], uploader img[src^="blob:"]');
    if (images.length > count) fail(count ? 'attachment' : 'occupied');
    // Gemini sometimes labels the preview with a generic description. If it
    // exposes one of our filenames, reject any missing/reordered slot.
    if (reference && images.some((img,i) => names.includes(img?.alt) && img.alt!==names[i])) fail('attachment');
    return images.length === count && images.every(img => img && img.complete && img.naturalWidth > 0) &&
      !items.some(box => shown(box, busySelector).length);
  }

  function emptyEditor(count) {
    if (!shown(document, accountSelector).length) fail('login');
    const node = editor();
    if (!node) fail('controls');
    if (draft(node)) fail('occupied');
    if (!previews(count)) fail('attachment');
    return node;
  }

  function sendButton() {
    const buttons = shown(document, sendSelector);
    if (buttons.length > 1) fail('controls');
    if (enabled(buttons[0]) && !shown(document, stopSelector).length) return buttons[0];
  }

  function checkSubmission() {
    guard();
    if (!shown(document, accountSelector).length) fail('login');
    if (draft(editor()) !== normalized(job.prompt)) fail('draft');
    if (!previews(job.images.length)) fail('attachment');
    const button = sendButton();
    if (!button) fail('controls');
    return button;
  }

  function output() {
    const queries = all(document, 'user-query');
    const replies = all(document, 'model-response');
    if (queries.length > 1 || replies.length > 1) fail('ambiguous');
    const warnings = shown(document, '[role=alert], [role=status], mat-snack-bar-container, model-response');
    if (warnings.some(node => limit.test(node.innerText)) ||
        (!queries.length && limit.test(document.querySelector('main')?.innerText || ''))) fail('limit');
    if (!queries.length || !replies.length) return;
    const query = queries[0], reply = replies[0];
    const text = normalized((query.querySelector('.query-text') || query).textContent);
    if (!text) return;
    if (!text.includes(normalized(job.prompt))) fail('ambiguous');
    if (query.closest('.conversation-container') !== reply.closest('.conversation-container') ||
        !(query.compareDocumentPosition(reply) & Node.DOCUMENT_POSITION_FOLLOWING)) fail('ambiguous');
    let images = shown(reply, imageSelector);
    if(!images.length) images=shown(reply,'img').filter(n=>n.naturalWidth>=256 && n.naturalHeight>=256 &&
      n.closest('button, [role=button], generated-image, single-image'));
    if (images.length > 1) fail('ambiguous');
    if (shown(document, stopSelector).length || shown(reply, '[aria-busy=true]').length) return;
    // Gemini can finish the text footer while the actual image is still
    // being rendered. Only the image and the outer deadline end this wait.
    const image = images[0];
    if (!image?.complete || image.naturalWidth < 64 || image.naturalHeight < 64) return;
    return {query, reply, image, src:image.currentSrc || image.src};
  }

  function hover(node) {
    node.scrollIntoView({block:'center'});
    for (const type of ['mouseover','mouseenter','mousemove']) {
      node.dispatchEvent(new MouseEvent(type, {view:window, bubbles:type !== 'mouseenter'}));
    }
  }

  async function submit() {
    await until(60, 'editor_timeout', () => shown(document, accountSelector).length && editor());
    emptyEditor(0);
    if (job.check === true) return {ok:true};
    if (typeof job.prompt !== 'string' || !normalized(job.prompt) || job.prompt.length > 32768) fail('draft');
    if (reference ? job.images.length!==3 : ![1,2].includes(job.images.length)) fail('attachment');
    const files = job.images.map((data,i) => {
      if (typeof data !== 'string' || !data.startsWith('iVBORw0KGgo') || data.length > 22369624) fail('attachment');
      let bytes;
      try {
        bytes=Uint8Array.fromBase64 ? Uint8Array.fromBase64(data) : Uint8Array.from(atob(data),c=>c.charCodeAt(0));
      } catch { fail('attachment'); }
      if(bytes.length<33 || bytes.length>16*1024*1024) fail('attachment');
      const header=new DataView(bytes.buffer,bytes.byteOffset,bytes.byteLength);
      const width=header.getUint32(16), height=header.getUint32(20);
      if(header.getUint32(12)!==0x49484452 || !width || !height ||
         Math.max(width,height)>(i===2 ? 1536:2048)) fail('attachment');
      return new File([bytes],names[i],{type:'image/png'});
    });
    // A malformed or missing reference must stop the entire task before any
    // photo is handed to the website. Its aspect ratio is independent.
    if (reference) {
      let size;
      for(const [i,file] of files.entries()){
        let bmp;
        try {bmp=await createImageBitmap(file);} catch {fail('attachment');}
        const dims=[bmp.width,bmp.height];
        bmp.close();
        if(i===0)size=dims;
        if(i===1 && (dims[0]!==size[0] || dims[1]!==size[1]))fail('attachment');
      }
    }
    for (const [i,file] of files.entries()) {
      await report(roles[i]);
      const node = emptyEditor(i);
      const transfer = new DataTransfer();
      transfer.items.add(file);
      node.focus();
      guard();
      node.dispatchEvent(new ClipboardEvent('paste', {
        clipboardData:transfer, bubbles:true, cancelable:true, composed:true
      }));
      await until(40, 'attachment', () => previews(i + 1) && editor());
    }

    // Uploading can replace the composer. Only edit the newly verified blank field.
    const node = emptyEditor(files.length);
    node.focus();
    guard();
    if (draft(node)) fail('occupied');
    node.querySelectorAll(placeholder).forEach(n=>n.remove());
    if (!document.execCommand('insertText', false, job.prompt) && !draft(node)) {
      if (node instanceof HTMLTextAreaElement) node.value=job.prompt;
      else node.innerText = job.prompt;
      node.dispatchEvent(new InputEvent('input', {bubbles:true, inputType:'insertText', data:job.prompt}));
    }
    await until(40, 'controls', () => previews(files.length) && sendButton());
    checkSubmission();
    await report('sending');
    const button = checkSubmission();
    sent = true;
    button.click();
  }

  try {
    await report('ready');
    if (recover) {
      if(typeof job.prompt!=='string' || !normalized(job.prompt))fail('draft');
      // Compact layouts hide the profile button. A saved, matching conversation
      // has a query and response, and recovery never touches the composer.
      await until(50,'loading',()=>document.querySelector('user-query') && document.querySelector('model-response'));
    } else {
      await submit();
      if(job.check===true)return {ok:true};
    }
    await report('waiting');

    let previous, stableSince;
    const same = (a,b) => a && b && a.query === b.query && a.reply === b.reply &&
      a.image === b.image && a.src === b.src;
    const result = await until(360, 'no_image', () => {
      const current = output();
      if (!same(current, previous)) {
        previous = current;
        stableSince = Date.now();
        return;
      }
      return Date.now() - stableSince >= 1200 && current;
    });
    hover(result.image);
    const downloadButton = () => {
      if (!same(output(), result)) fail('ambiguous');
      const buttons = shown(result.reply, downloadSelector);
      if (buttons.length > 1) fail('ambiguous');
      if (enabled(buttons[0])) return buttons[0];
    };
    const getControl = () => {
      const direct=downloadButton();
      if(direct) return {direct};
      let root=result.image.parentElement;
      while(root && result.reply.contains(root)) {
        const more=shown(root,moreSelector);
        if(more.length>1)fail('ambiguous');
        if(enabled(more[0]))return {more:more[0]};
        root=root.parentElement;
      }
    };
    const control=await until(15,'download',getControl);
    let download=control.direct;
    const menuButtons=()=>shown(document,'[role=menuitem], [role=menu] button, button.mat-mdc-menu-item')
      .filter(n=>/^(download(?: full size(?: image)?)?|下载(?:原图|图片)?|下載(?:原圖|圖片)?)$/i.test(
        (n.getAttribute('aria-label')||n.querySelector('.mat-mdc-menu-item-text')?.innerText||n.innerText).trim()));
    if(!download){
      if (menuButtons().length)fail('ambiguous');
      control.more.click();
      download=await until(7,'download',()=>{
        const options=menuButtons();
        if(options.length>1)fail('ambiguous');
        return enabled(options[0]) && options[0];
      });
    }
    if(control.direct) {
      hover(download);
    } else {
      await new Promise(resolve=>setTimeout(resolve,450));
      if(menuButtons().length!==1 || !download.isConnected)fail('download');
      download.focus({preventScroll:true});
    }
    await report('download');
    if (!same(output(),result) || !download.isConnected || !enabled(download))fail('download');
    if (control.direct ? downloadButton()!==download : menuButtons()[0]!==download) fail('download');
    download.click();
    return {ok:true};
  } catch (error) {
    const codes = ['login','loading','editor_timeout','attachment','occupied','dialog','draft','no_image','limit',
      'ambiguous','download','cancelled','controls','navigation'];
    const code=codes.includes(error?.message) ? error.message : 'controls';
    // Counts only, never include account labels, the draft, prompts or paths.
    const counts=[accountSelector,editorSelector,'[contenteditable=true]','textarea',
      'uploader-file-preview','img.gem-attachment-style-img',sendSelector,'user-query',
      'model-response',imageSelector,downloadSelector].map(s=>shown(document,s).length);
    return {ok:false,error:code,counts};
  }
}
