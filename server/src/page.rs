//! The server's setup page, at the server's address in a browser on the home network: how it
//! is doing, Pause, pairing a phone, the folders that hold photos, uploads and remote access.

pub const HTML: &str = r##"<!doctype html>
<html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>Develop server</title>
<style>
body{font:15px/1.45 system-ui,-apple-system,Segoe UI,Roboto,sans-serif;margin:0;background:#16181b;color:#e6e6e6}
main{max-width:640px;margin:0 auto;padding:24px 18px 48px}
h1{font-size:22px;margin:0 0 4px}h2{font-size:16px;margin:0 0 10px}
.sub{color:#9aa0a6;margin:0 0 20px}
section{background:#202327;border-radius:10px;padding:16px 18px;margin:0 0 14px}
.row{display:flex;justify-content:space-between;gap:12px;padding:3px 0}.row span:last-child{color:#cfd3d7;text-align:right}
button{font:inherit;background:#2f7d6d;color:#fff;border:0;border-radius:7px;padding:8px 14px;cursor:pointer}
button.quiet{background:#33373c}button.small{padding:2px 8px;font-size:13px}button:disabled{opacity:.5;cursor:default}
.code{font-size:34px;letter-spacing:6px;font-weight:600;margin:6px 0}
.dim{color:#9aa0a6;font-size:13px}.warn{color:#e3b341}
label{display:block;padding:2px 0;cursor:pointer}.fsub{margin-left:22px;columns:2;font-size:14px}.ftop{padding:4px 0}
a{color:#7cc4b3}ul{margin:6px 0 0;padding:0;list-style:none}li{display:flex;justify-content:space-between;align-items:center;padding:4px 0}
</style></head><body><main>
<h1>Develop server</h1><p class="sub" id="version"></p>

<section><h2>Phone copies</h2>
<div class="row"><span>State</span><span id="state">…</span></div>
<div class="row"><span>Made</span><span id="made">…</span></div>
<div class="row"><span>Waiting</span><span id="waiting">…</span></div>
<div class="row"><span>Keep copies</span><span><select id="keep" onchange="post('/admin/keep',this.value)"><option value="recent">Recently used, up to a limit</option><option value="all">All of them</option><option value="none">Only while in use</option></select></span></div>
<div class="row"><span>Copies kept</span><span><span id="cache">…</span> <button class="quiet small" id="space" onclick="setSpace()">Change</button></span></div>
<p class="dim" id="keepnote"></p>
<div id="helpers" class="dim"></div>
<button id="pause" onclick="post(paused?'/admin/resume':'/admin/pause')">Pause</button>
</section>

<section><h2>Phones</h2>
<p class="dim">To connect Develop on your phone, make a code here and type it in the app.</p>
<div id="codebox" hidden><div class="code" id="code"></div><div class="dim" id="codeleft"></div></div>
<button onclick="post('/admin/pair-code')">Make a code</button>
<ul id="phones"></ul>
</section>

<section><h2>Photo folders</h2>
<p class="dim" id="folderhint"></p>
<div id="folders">…</div>
<button class="quiet" id="savefolders" onclick="saveFolders()" hidden>Save</button>
</section>

<section><h2>Uploads</h2>
<p class="dim">Photos sent from your phone or from Develop on a computer go into one folder you choose. It is the only folder the server writes to.</p>
<div id="uploads">…</div>
</section>

<section><h2>Remote access</h2>
<div id="remote">…</div>
</section>

<p class="dim">Develop server makes copies of your raws for Develop on your phone. Computers with Develop that share this library help while their owners are not busy.</p>
</main>
<script>
let paused=false;
async function post(url,body){await fetch(url,{method:'POST',body:body||''});refresh();}
function ago(s){if(s==null)return'never';if(s<90)return'just now';if(s<5400)return Math.round(s/60)+' min ago';if(s<129600)return Math.round(s/3600)+' h ago';return Math.round(s/86400)+' days ago';}
function esc(t){return String(t).replace(/[&<>"']/g,c=>({'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;',"'":'&#39;'}[c]));}
async function refresh(){
 let s;try{s=await (await fetch('/admin/status')).json();}catch(e){document.getElementById('state').textContent='not answering';return;}
 paused=s.paused;
 document.getElementById('version').textContent='Version '+s.version;
 document.getElementById('state').textContent=s.paused?'Paused':(s.working.length?'Making copies':'Ready');
 document.getElementById('made').textContent=s.made+' since the server started';
 document.getElementById('waiting').textContent=s.waiting+(s.waiting_for_phone?' ('+s.waiting_for_phone+' for the phone now)':'');
 limitGb=s.cache_limit/1e9;
 const k=document.getElementById('keep');if(document.activeElement!==k)k.value=s.keep||'recent';
 document.getElementById('space').style.display=(s.keep||'recent')==='recent'?'':'none';
 document.getElementById('keepnote').textContent={recent:'The least recently used copies are removed when the space fills, and made again when a phone asks.',all:'Nothing is removed. A copy takes under 1 MB whatever the camera (they are 2048 pixels long), so 10,000 raws need about 7 GB.',none:'Copies are removed an hour after they were last used. Phones wait a few seconds for a new copy each time a raw is opened again.'}[s.keep||'recent'];
 document.getElementById('cache').textContent=(s.cache_bytes<1e9?Math.round(s.cache_bytes/1e6)+' MB':(s.cache_bytes/1e9).toFixed(1)+' GB')+((s.keep||'recent')==='recent'?' of '+(s.cache_limit/1e9).toFixed(0)+' GB':'');
 document.getElementById('pause').textContent=s.paused?'Resume':'Pause';
 document.getElementById('helpers').innerHTML=s.helpers.length?'Helping: '+s.helpers.map(h=>esc(h.name==='server'?'this server':h.name)+' ('+h.made+', '+ago(h.last_seen_seconds_ago)+')').join(', '):'';
 const cb=document.getElementById('codebox');
 if(s.code){cb.hidden=false;document.getElementById('code').textContent=s.code;document.getElementById('codeleft').textContent='Works once, for '+Math.ceil(s.code_seconds/60)+' more min';}else cb.hidden=true;
 document.getElementById('phones').innerHTML=s.phones.map((p,i)=>'<li><span>'+esc(p.name)+' <span class="dim">· seen '+ago(p.seen_seconds_ago)+'</span></span><button class="quiet" onclick="if(confirm(\'Remove this phone? It will need a new code to connect again.\'))post(\'/admin/phones/remove\',\''+i+'\')">Remove</button></li>').join('');
 if(s.uploads)showUploads(s.uploads);
 const r=s.remote,el=document.getElementById('remote');
 if(!r.available)el.innerHTML='<p class="dim">Remote access needs Tailscale in the server\'s container.</p>'+(r.problem?'<p class="warn">'+esc(r.problem)+'</p>':'');
 else if(r.running)el.innerHTML='<p>Remote access is on'+(r.name?' as <b>'+esc(r.name)+'</b>':'')+'.</p><p class="dim">On your phone, install Tailscale and sign in with the same account. Develop then reaches this server from anywhere.</p><button class="quiet" onclick="if(confirm(\'Turn off remote access?\'))post(\'/admin/remote/off\')">Turn off remote access</button>';
 else if(r.login_url)el.innerHTML='<p>Sign in to finish:</p><p><a href="'+esc(r.login_url)+'" target="_blank" rel="noopener">'+esc(r.login_url)+'</a></p><p class="dim">Choose Google, Microsoft or Apple. Use the same account on your phone\'s Tailscale app.</p>';
 else el.innerHTML='<p class="dim">See your photos on your phone away from home. You sign in with Google, Microsoft or Apple; no new password.</p><button onclick="post(\'/admin/remote/connect\')">Connect for remote access</button>'+(r.problem?'<p class="warn">'+esc(r.problem)+'</p>':'');
}
let tree=[],sameOf={};
function showUploads(u){
 const el=document.getElementById('uploads'),all=tree.flatMap(t=>[t.path,...t.folders]).filter(p=>!sameOf[p]).concat(Object.values(sameOf));
 const label=p=>{const inner=Object.keys(sameOf).find(k=>sameOf[k]===p);return inner?inner:p;};
 const pick='<select id="upfolder"><option value="">Choose a folder…</option>'+all.map(p=>'<option value="'+esc(p)+'"'+(p===u.folder||label(p)===u.folder?' selected':'')+'>'+esc(label(p))+'</option>').join('')+'</select> <button class="quiet small" onclick="setUploadFolder()">Save</button>';
 let h='<div class="row"><span>Folder</span><span>'+(u.folder?esc(label(u.folder)):'not chosen')+'</span></div>';
 if(u.folder&&!u.writable)h+='<p class="warn">The server can\'t write to this folder: it was given to the server read-only. See "Uploads" in the setup notes to give the server one folder it may write to.</p>';
 h+='<div class="row"><span>Filed by</span><span>'+(u.pattern?esc(label(u.folder)+'/'+u.pattern):'straight into the folder')+'</span></div>';
 h+='<div class="row"><span>Photos with no date</span><span>'+(u.no_date.action==='folder'?'into '+esc(u.no_date.folder||'the folder'):'not uploaded')+'</span></div>';
 h+='<p class="dim">You set the filing in Develop on your phone or computer.</p>'+pick;
 if(document.activeElement&&document.activeElement.id==='upfolder')return;
 el.innerHTML=h;
}
async function setUploadFolder(){
 const f=document.getElementById('upfolder').value;
 const r=await fetch('/admin/uploads/folder',{method:'POST',body:JSON.stringify({folder:f||null})});
 if(!r.ok)alert((await r.json()).error);refresh();
}
let limitGb=0;
async function setSpace(){
 const g=prompt('Space on the file server for phone copies, in GB. The oldest copies are removed when it fills.',Math.round(limitGb));
 if(g!==null&&g.trim())post('/admin/cache-limit',g.trim());
}
async function loadFolders(){
 const f=await (await fetch('/admin/folders')).json();
 tree=f.tree;sameOf=f.same||{};
 const under=(p,x)=>p===x||p.startsWith(x+'/');
 const on=p=>f.photo_folders.some(x=>under(p,x))&&!(f.hidden_folders||[]).some(x=>under(p,x));
 const same=f.same||{};
 document.getElementById('folderhint').textContent=f.photo_folders.length
  ?'Your phone shows these folders. Develop on your computers adds its library folders here by itself; you can also tick folders yourself.'
  :'Your phone shows everything the server was given. When Develop on a computer at home finds the server, its library folders are ticked here by themselves. No computer? Tick the folders that hold photos.';
 const box=(p,label,cls)=>'<label class="'+cls+'"><input type="checkbox" data-p="'+esc(p)+'"'+(on(p)?' checked':'')+'> '+esc(label)+(same[p]?' <span class="dim">(also given as '+esc(same[p])+')</span>':'')+'</label>';
 document.getElementById('folders').innerHTML=f.tree.length?f.tree.map(t=>'<div class="ftop">'+box(t.path,t.path,'')+(t.folders.length?'<div class="fsub">'+t.folders.map(p=>box(p,p.slice(t.path.length+1),'')).join('')+'</div>':'')+'</div>').join(''):'<p class="warn">The server was given no folders. See the setup notes.</p>';
 document.getElementById('savefolders').hidden=!f.tree.length;
}
async function saveFolders(){
 // A ticked folder shows everything in it, except the folders unticked inside it.
 const all=[...document.querySelectorAll('#folders input')].map(i=>({p:i.dataset.p,on:i.checked}));
 const show=all.filter(x=>x.on).map(x=>x.p);
 const hide=all.filter(x=>!x.on&&show.some(t=>x.p.startsWith(t+'/'))).map(x=>x.p);
 await fetch('/admin/folders',{method:'POST',body:JSON.stringify({show,hide})});loadFolders();
}
refresh();setInterval(refresh,3000);loadFolders();
</script></body></html>"##;
