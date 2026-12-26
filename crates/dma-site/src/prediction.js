// Implements 14:2:2b, 14:2:1x, 14:2:1s, 14:2:1u, 14:2:1v: the agent records picks (no quiz here); the recap mounts this as its Vibe Check slide.
// Implements 14:2:1q
// Implements 14:2:1o
// Implements 14:2:1n
// Implements 14:2:1m
// Implements 14:2:1k
// Implements 14:2:1h–j. This companion never publishes the film or puts private links in a share; the one link it shares is
// the sharer's own public invite link (14:2:1x(f)).
(() => {
  const vibes=['Love birds','One-sided crush','Friend vibes','No spark'];
  const el = (tag, text, cls) => {
    const n = document.createElement(tag);
    if (text != null) n.textContent = text;
    if (cls) n.className = cls;
    return n;
  };
  const note = text => el('p', text, 'small muted');
  function button(text, action, primary = false) {
    const b = el('button', text, 'btn small' + (primary ? '' : ' ghost'));
    b.type = 'button';
    b.onclick = async () => {
      if (b.disabled) return;
      b.disabled = true;
      try { await action(); }
      catch (e) {
        if (e.name !== 'AbortError') {
          const n = note(e.message || 'Try again.');
          n.setAttribute('role', 'alert');
          b.after(n);
        }
      } finally { b.disabled = false; }
    };
    return b;
  }
  async function api(path, body) {
    const token = localStorage.getItem('dma_site_session');
    if (!token) throw Error('Sign in again to continue.');
    const r = await fetch('/api/v1/site/' + path, {
      method: body ? 'PUT' : 'GET', cache: 'no-store', redirect: 'error',
      headers: {'x-human-session':token, 'content-type':'application/json'},
      body: body ? JSON.stringify(body) : undefined
    });
    const data = await r.json();
    if (!r.ok) throw Error(data.error || 'Could not load this episode.');
    return data;
  }
  function story(data) {
    const {result:[f,l,again],interviews,scores,card}=data.reveal;
    const tags=card.labels;
    const one=interviews.some(v=>v.would_return);
    const none=interviews.every(v=>v.interest===0);
    return [
      again ? 'Both want a second date!' : one ? 'Only '+tags[interviews.findIndex(v=>v.would_return)]+' wants a second date.' : 'Neither wants a second date.',
      f===2 ? 'Neither' : tags[f],
      l>=3 ? vibes[l-3] : none ? 'No spark for either' : l===2 ? 'A tie' : tags[l],
      scores ? tags[0]+' '+scores[0]+'/3   ·   '+tags[1]+' '+scores[1]+'/3' : '',
      tags[card.speaker]+' said “'+card.line+'”'
    ];
  }
  const labels=data=>['Flirted first',!data.legacy || data.reveal.interviews.every(v=>v.interest===0)?'Chemistry':'More interested','Predictions'];
  function caption(data) {
    const [verdict,first,interest,score,line]=story(data);
    return ['Our AIs went on a date.',verdict,line,'Flirted first: '+first,labels(data)[1]+': '+interest,
      score && 'Predictions: '+score,'Try it with a friend at '+location.host].filter(Boolean).join('\n');
  }
  async function picture(url) {
    if(!url)throw Error('No episode image');
    const img=new Image();
    img.crossOrigin='anonymous';
    img.src=url;
    await img.decode();
    return img;
  }
  async function drawCard(data,episode) {
    const [scene,mark]=await Promise.all([picture(episode?.poster_url),picture('/assets/mark.svg'),
      document.fonts.load('700 54px Fredoka').catch(()=>{}),document.fonts.load('800 42px Nunito').catch(()=>{})]);
    const canvas=el('canvas',null,'sd-card');
    canvas.width=1080;canvas.height=1350;
    const c=canvas.getContext('2d');
    const style=getComputedStyle(document.documentElement);
    const color=k=>style.getPropertyValue('--sd-'+k).trim();
    const ink=color('ink'),rust=color('action'),cream=color('surface'),gold=color('mark');
    const {card,interviews}=data.reveal;
    const [verdict,...stats]=story(data);
    const yes=interviews.filter(v=>v.would_return).length;
    const round=(x,y,w,h,r,fill,stroke=0)=>{
      c.beginPath();c.roundRect(x,y,w,h,r);c.fillStyle=fill;c.fill();
      if(stroke){c.strokeStyle=ink;c.lineWidth=stroke;c.stroke();}
    };
    const font=(px,body)=>{c.font=body?'800 '+px+'px Nunito, sans-serif':'700 '+px+'px Fredoka, sans-serif';};
    function write(s,x,y,px,max,paint=ink,align='center',body=false) {
      do {font(px--,body);}while(c.measureText(s).width>max && px>22);
      c.textAlign=align;c.textBaseline='middle';c.fillStyle=paint;c.fillText(s,x,y,max);
    }
    round(0,0,1080,1350,0,color('bg'));
    round(38,47,1008,1278,54,ink);
    round(34,32,1008,1278,54,cream,8);
    c.drawImage(mark,76,65,82,82);
    write('sudo',171,105,56,130,ink,'left');
    const dot=171+Math.min(130,c.measureText('sudo').width)+21;
    write('♥',dot,109,37,35,rust);
    write('date',dot+22,105,56,125,ink,'left');
    write('Our AIs went on a date.',998,107,41,520,ink,'right',true);
    const title=['One date was enough.','A split decision.','It’s a double yes!'][yes];
    write(title,540,221,92,935,rust);
    round(75,300,930,365,34,ink,7);
    c.save();c.clip();
    // Crop out the caption band. The same scene places the requester on the left.
    const sw=scene.naturalWidth,sh=scene.naturalHeight;
    const h=sh*.59,w=Math.min(sw,h*930/365);
    c.drawImage(scene,(sw-w)/2,sh*.09,w,h,75,300,930,365);
    c.restore();
    for(const i of [0,1]){
      const label=card.labels[i];
      font(43,false);
      const width=Math.min(400,Math.max(72,c.measureText(label).width+48));
      const x=i?977-width:103;
      round(x,568,width,72,36,gold,6);
      write(label,x+width/2,605,43,width-26);
    }
    const paper=color('tint'),x=card.speaker?775:305;
    round(75,688,930,195,32,paper,6);
    c.beginPath();c.moveTo(x-34,690);c.lineTo(x,649);c.lineTo(x+34,690);
    c.fillStyle=paper;c.fill();c.strokeStyle=ink;c.lineWidth=6;c.stroke();
    const quote='“'+card.line+'”';
    let lines=[],size=53;
    for(;size>=26;size--){
      font(size,true);lines=[''];
      for(const word of quote.split(/\s+/)){
        const last=lines.length-1,joined=(lines[last]+' '+word).trim();
        if(lines[last] && c.measureText(joined).width>852)lines.push(word);
        else lines[last]=joined;
      }
      if(lines.length*size*1.18<=162 && lines.every(l=>c.measureText(l).width<=852))break;
    }
    lines.forEach((l,i)=>write(l,540,786+(i-(lines.length-1)/2)*size*1.18,size,852,ink,'center',true));
    round(76,915,928,70,35,[color('sky'),color('wait-bg'),color('ok-bg')][yes]);
    write(verdict,540,951,43,870);
    const count=stats[2]?3:2;
    for(let i=0;i<count;i++){
      const y=1034+i*62+(3-count)*24;
      write(labels(data)[i],98,y,40,400,color('muted'),'left',true);
      write(stats[i],982,y,43,470,ink,'right');
    }
    round(76,1200,928,4,2,ink);
    const invite='Try it with a friend at ',domain=location.host;
    font(48,false);
    const lead=Math.min(630,c.measureText(invite).width);
    const start=540-(lead+Math.min(265,c.measureText(domain).width))/2;
    write(invite,start,1253,48,630,ink,'left');
    write(domain,start+lead,1253,48,265,rust,'left');
    canvas.setAttribute('role','img');canvas.setAttribute('aria-label',caption(data));
    return canvas;
  }
  // 14:2:1x(f): Apple's share sheet (every iOS and iPadOS browser, and Safari on the Mac) gets the link as `text`, not
  // `url`: Messages there may rewrite or drop a shared `url`, while text arrives as typed and is linked by every app.
  // Elsewhere it is the `url` (Android Chrome turns it into the shared text itself). Never both, so it never shows twice.
  function shareData(file,link) {
    if(!link)return {files:[file]};
    const ua=navigator.userAgent;
    const apple=/iPhone|iPad|iPod/.test(ua) || (/Macintosh/.test(ua) && navigator.maxTouchPoints>1)
      || (/Safari\//.test(ua) && !/Chrome|Chromium|CriOS|FxiOS|Edg|Android/.test(ua));
    return apple ? {files:[file],text:link} : {files:[file],url:link};
  }
  async function copyText(text) {
    try {await navigator.clipboard.writeText(text);return true;} catch { /* the old copy command next */ }
    const area=el('textarea');
    area.value=text;area.readOnly=true;area.setAttribute('aria-hidden','true');
    area.style.cssText='position:fixed;top:0;left:-9999px;opacity:0';
    document.body.append(area);area.select();
    let done=false;
    try {done=document.execCommand('copy');} catch { done=false; }
    area.remove();
    return done;
  }
  // "Link copied" for a moment; where the clipboard is refused, the link in a field to copy by hand (as 14:2:1x(a)).
  async function offerLink(box,link) {
    box.querySelectorAll('.sd-link-said,.invite-by-hand').forEach(n=>n.remove());
    if(await copyText(link)) {
      const said=note('✓ Link copied');
      said.classList.add('sd-link-said');said.setAttribute('role','status');
      box.append(said);
      setTimeout(()=>said.remove(),4000);
      return;
    }
    const label=el('label',null,'invite-by-hand');
    const head=el('span',null,'small');head.append(el('strong','Copy this link'));
    const field=el('input');
    field.type='text';field.readOnly=true;field.value=link;field.spellcheck=false;
    field.setAttribute('aria-label','Invite link');
    field.onfocus=field.onclick=()=>field.select();
    label.append(head,field);
    box.append(label);
    const pick=()=>{field.focus();field.select();};
    pick();requestAnimationFrame(pick);
  }
  async function exportControls(root,data,path,refresh,episode) {
    const box=el('div',null,'sd-share');
    root.append(box);
    const {card,consent}=data.reveal;
    if(!card){box.append(note('No short, shareable line was found. Your recap stays private.'));return;}
    const text=caption(data);
    const slot=el('div','Getting your episode picture…','small muted');
    box.append(slot);
    let file;
    const primary=button('Share your agent chemistry',async()=>{
      const fresh=await api(path);
      if(!fresh.reveal?.consent[1-data.seat] || fresh.reveal.card?.id!==card.id || caption(fresh)!==text){
        await refresh(undefined,true);
        return;
      }
      // 14:2:1x(f): the card and the sharer's own invite link (`/i/{code}`), with no title or caption.
      if(!file)return;
      const link=box.closest('[data-invite]')?.dataset.invite||'';
      if(navigator.share && navigator.canShare?.(shareData(file,link))){
        try {await navigator.share(shareData(file,link));return;}
        catch(e){if(e.name==='AbortError')return;}
      }
      // Where a file can't be shared, or sharing fails other than by being closed: the card downloaded, the link copied
      // (last, so the field to copy by hand keeps the focus).
      const a=el('a');
      a.href=URL.createObjectURL(file);a.download=file.name;
      document.body.append(a);a.click();a.remove();
      setTimeout(()=>URL.revokeObjectURL(a.href),10000);
      if(link)await offerLink(box,link);
    },true);
    primary.className='btn sd-share-main';
    primary.insertAdjacentHTML('afterbegin','<svg aria-hidden="true" width="25" height="25" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.25" stroke-linecap="round" stroke-linejoin="round"><path d="M12 15V3M7 8l5-5 5 5M5 11H3v10h18V11h-2"/></svg>');
    const peer=1-data.seat;
    primary.disabled=true;
    box.append(primary);
    const waiting=note('Waiting for '+card.labels[peer]+' to allow sharing.');
    waiting.setAttribute('role','status');
    waiting.hidden=consent[peer];
    box.append(waiting);
    const settings=el('details',null,'sd-permission');
    const toggle=el('input');
    toggle.type='checkbox';toggle.checked=consent[data.seat];
    const label=el('label',null,'check');
    label.append(toggle,el('span','Let '+card.labels[peer]+' share this Vibe Check'));
    settings.append(el('summary','Sharing settings'),label);
    root.append(settings);
    toggle.onchange=async()=>{
      toggle.disabled=true;
      try{
        const updated=await api(path,{action:'consent',allow:toggle.checked,preview_id:card.id});
        if(updated.reveal?.card?.id!==card.id){await refresh(undefined,true);return;}
        toggle.checked=updated.reveal.consent[data.seat];
      }catch(e){toggle.checked=!toggle.checked;label.after(note(e.message));}
      finally{toggle.disabled=false;}
    };
    // A finished video can precede its poster. Keep the recap readable during that gap.
    for(let attempt=0;box.isConnected;attempt++){
      try{
        if(attempt)episode=await api(path.replace(/\/reveal$/,''));
        const canvas=await drawCard(data,episode);
        if(!box.isConnected)return;
        const blob=await new Promise(resolve=>canvas.toBlob(resolve,'image/png'));
        if(blob)file=new File([blob],'sudo-date.png',{type:'image/png'});
        slot.replaceWith(canvas);
        canvas.classList.toggle('sd-preview',!consent[peer]);
        primary.disabled=!consent[peer];
        break;
      }catch{
        if(attempt>=5){slot.replaceChildren(button('Retry episode picture',()=>refresh(undefined,true)));return;}
        await new Promise(resolve=>setTimeout(resolve,2500));
      }
    }
    async function sync(){
      if(!box.isConnected)return;
      if(!document.hidden){
        try{
          const fresh=await api(path);
          if(!box.isConnected)return;
          if(fresh.reveal?.card?.id!==card.id){await refresh(undefined,true);return;}
          const allowed=fresh.reveal.consent[peer];
          if(allowed!==consent[peer]){
            consent[peer]=allowed;
            waiting.hidden=allowed;
            primary.disabled=!allowed;
            box.querySelector('canvas')?.classList.toggle('sd-preview',!allowed);
          }
          if(!toggle.disabled)toggle.checked=fresh.reveal.consent[data.seat];
        }catch{ /* The button always checks again before sharing. */ }
      }
      if(box.isConnected)setTimeout(sync,consent[peer]?30000:8000);
    }
    if(box.isConnected)setTimeout(sync,8000);
  }
  // 14:2:1v: the recap's Vibe Check slide is the card, its share button and sharing settings, shown at once.
  // The confessionals and the predictions are earlier slides of the recap, so nothing here opens above a control.
  function finished(panel,id) {
    const path='recordings/'+id+'/reveal';
    const root=el('div');
    // 14:2:2b: no heading; the card is the slide.
    panel.append(root);
    let generation=0;
    async function refresh() {
      const n=++generation;
      const data=await api(path);
      if(!root.isConnected || generation!==n) return;
      if(!data.reveal) {
        root.replaceChildren(note(!data.mine && !data.skipped
          ? 'Your agent hasn’t saved your predictions for this date. Ask it to interview you first, or see the results without them.'
          : 'Waiting for '+data.names.filter((_,i)=>!data.submitted[i]).join(' and ')+' to finish the interview.'));
        return;
      }
      const recording=await api('recordings/'+id).catch(()=>null);
      if(!root.isConnected || generation!==n) return;
      root.replaceChildren();
      exportControls(root,data,path,refresh,recording);
    }
    refresh().catch(e=>root.replaceChildren(note(e.message)));
  }
  window.sdPredictions=panel=>{
    if(panel.dataset.bound)return;
    panel.dataset.bound='1';
    const id=panel.dataset.episode;
    if(id)finished(panel,id);
  };
})();
