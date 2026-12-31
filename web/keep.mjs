// Files of the game that the browser keeps from one build to the next. Every build has a folder
// of its own, so after an update the browser's own cache knows none of its addresses. This store
// knows the files by their contents. One store belongs to the folder that holds the builds.
const prefix='game files ',month=30*24*3600*1000
const local=host=>/^(.*\.)?localhost$|^127\.|^\[::1\]$/.test(host)

// `wanted` is what the page around the game asks for. Without a word from it, a game on this
// computer keeps nothing: it loads as fast without, and each change in an editor is a new build.
export async function openKept(wanted,base,store=globalThis.caches,storage=globalThis.navigator?.storage){
  const folder=new URL('../',base)
  if(wanted===false||wanted!==true&&local(folder.hostname)||!store||!storage?.estimate)return null
  const name=prefix+folder.pathname
  let late
  try{
    // A browser with a broken profile may never answer.
    const known=await Promise.race([store.has(name),new Promise((_,no)=>{late=setTimeout(no,1000)})])
    return new Kept(store,storage,name,known?await store.open(name):null)
  }catch{return null}
  finally{clearTimeout(late)}
}
export class Kept{
  constructor(store,storage,name,cache){
    this.store=store;this.storage=storage;this.name=name;this.cache=cache
    this.old=cache // Null in a first visit, so that nothing is asked for in vain.
    this.fresh=new Map();this.writing=null;this.closed=false;this.sizes=null;this.misses=0;this.room=0;this.copied=0;this.last=0
  }
  // The stored answer of the host, or undefined.
  async read(sum){
    try{return await this.old?.match('/'+sum,{ignoreVary:true})}catch{}
  }
  drop(sum){this.old?.delete('/'+sum).catch(()=>{})}
  // The game loaded and checked this file. It is copied later.
  add(sum,url){if(!this.closed)this.fresh.set(sum,url)}
  // Called once a frame. A copy takes about 0.7 ms of this thread, so there is one every 8 ms.
  // `manifest` says which files are still of use.
  write(manifest){
    if(this.closed||this.writing||this.sizes&&!this.fresh.size)return
    this.writing=this.copy(manifest).catch(()=>{this.closed=true;this.fresh.clear()}).finally(()=>{this.writing=null})
  }
  async copy(manifest){
    this.cache??=await this.store.open(this.name)
    if(!this.sizes){this.sizes=sizes(manifest.files);await this.clear(manifest.build)}
    const now=performance.now(),most=Math.min(16,Math.max(1,(now-this.last)/8))
    this.last=now
    for(let i=0;i<most&&this.fresh.size;i++){
      if(this.copied++%64===0){
        const {usage,quota}=await this.storage.estimate()
        // The rest is for saves, and for whatever else the site keeps.
        this.room=quota/4-usage
      }
      const [[sum,url]]=this.fresh
      this.fresh.delete(sum)
      // The browser has it from the start. Nothing is sent again, and a host that
      // forbids to store its files is obeyed.
      const answer=await fetch(url,{cache:'only-if-cached',mode:'same-origin'}).catch(()=>null)
      if(!answer?.ok){
        if(++this.misses===3)throw Error('The browser does not cache this game')
        continue
      }
      this.misses=0
      this.room-=this.sizes.get(sum)??0
      if(this.room<0)throw Error('No room')
      await this.cache.put('/'+sum,answer)
    }
  }
  async clear(build){
    const last=await this.cache.match('/last').then(answer=>answer?.json()).catch(()=>null)
    if(last?.build!==build)for(const {url} of await this.cache.keys())
      if(!this.sizes.has(new URL(url).pathname.slice(1)))await this.cache.delete(url)
    await this.cache.put('/last',new Response(JSON.stringify({build,at:Date.now()})))
    // Some hosts give every upload another folder. Its store would stay for good.
    for(const name of await this.store.keys()){
      if(!name.startsWith(prefix)||name===this.name)continue
      const {at=0}=await this.store.open(name).then(cache=>cache.match('/last')).then(answer=>answer?.json()).catch(()=>null)??{}
      if(Date.now()-at>month)await this.store.delete(name)
    }
  }
}
// Contents and size of every file of a build, packed ones too. One that lies on its host
// in pieces is kept in the same pieces.
export function sizes(files){
  const all=new Map()
  for(const file of Object.values(files))for(const pin of [file,file.brotli])if(pin){
    if(!pin.piece)all.set(pin.sha256,pin.bytes)
    else endings(pin).forEach((part,i)=>all.set(pin.sha256+part,Math.min(pin.piece,pin.bytes-i*pin.piece)))
  }
  return all
}
// What the names of the files end in that hold one stream, see the loader in runtime.mjs.
export const endings=pin=>pin.piece?Array.from({length:Math.ceil(pin.bytes/pin.piece)},(_,i)=>'.'+i):['']

// Files that the first picture needs, on their way before the game can ask for them. An export made with
// `readAhead` names them in its manifest, see export_opening.blood.
export class ReadAhead{
  constructor(lanes,read=(href,how)=>fetch(href,how)){
    this.lanes=lanes;this.read=read;this.waits=new Map();this.reads=new Map();this.running=0
  }
  // Pairs of a name and an address, in the order in which they are read.
  add(list){
    for(const [name,href] of list)this.waits.set(name,href)
    clearTimeout(this.end)
    // What nobody asked for by then makes room again. The browser's own cache still has it.
    this.end=setTimeout(()=>{this.waits.clear();this.reads.clear()},180000)
    this.end.unref?.()
    this.next()
  }
  next(){
    for(const [name,href] of this.waits){
      if(this.running>=this.lanes)return
      this.waits.delete(name)
      this.running++
      const read=this.read(href,{priority:'low'})
        .then(async answer=>answer.ok?new Response(await answer.arrayBuffer(),{headers:answer.headers}):null)
        .catch(()=>null)
      this.reads.set(href,read)
      read.then(()=>{this.running--;this.next()})
    }
  }
  // The whole answer, handed out once. One that has not set out yet goes the usual way.
  take(name,href){
    this.waits.delete(name)
    const read=this.reads.get(href)
    this.reads.delete(href)
    return read
  }
}
// The files of one part of `manifest.opening` as pairs for `add`. What an earlier visit left in the store is
// not sent again, and one that lies on its host in pieces goes the usual way.
export async function openingFiles(manifest,part,base,kept){
  const have=new Set((await kept?.old?.keys().catch(()=>[])??[]).map(({url})=>new URL(url).pathname.slice(1)))
  const list=[]
  for(const name of manifest.opening?.[part]??[]){
    const file=manifest.files[name],packed=file?.brotli?.only===1,pin=packed?file.brotli:file
    if(pin&&!pin.piece&&!have.has(pin.sha256))list.push([name,new URL(name,base).href+(packed?'.br':'')])
  }
  return list
}
