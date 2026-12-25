// Local platform adapter. A slot has two journal generations scoped to the
// simulation, so a patched game cannot silently consume a different replay.
// `openable` offers one of another version for a try, and `others` names them all.
// This checksum catches storage damage. The Rust recorder independently
// validates version, input integrity and replayed state before committing.
const validSlot=name=>typeof name==='string'&&/^[a-z0-9][a-z0-9._-]{0,95}$/i.test(name)
const limit=128*1024*1024
function checksum(text){
   let h=2166136261
   for(let i=0;i<text.length;i++)h=Math.imul(h^text.charCodeAt(i),16777619)
   return (h>>>0).toString(16).padStart(8,'0')
}
function parse(raw){
   try{return typeof raw==='string'&&raw.length<limit?JSON.parse(raw):null}catch{return null}
}
// The states that saves of this version open from without a replay. They are binary and lie in
// IndexedDB, so they never take room from the recordings. Without it, or without room in it,
// a save opens by replay. `Run::open` finds out by itself if a state does not belong.
const largest=64*1024*1024
export class States {
  constructor(saves,factory=()=>globalThis.indexedDB){this.saves=saves;this.factory=factory}
  open(){
    return this.database??=new Promise(resolve=>{
      try{
        const request=this.factory().open('game.states',1)
        request.onupgradeneeded=()=>request.result.createObjectStore('slots')
        request.onsuccess=()=>resolve(request.result)
        request.onerror=request.onblocked=()=>resolve(null)
      }catch{resolve(null)}
    })
  }
  async ask(mode,work){
    const db=await this.open()
    if(!db)return null
    return new Promise(resolve=>{
      try{
        const change=db.transaction('slots',mode),request=work(change.objectStore('slots'))
        change.oncomplete=()=>resolve(request.result)
        change.onabort=change.onerror=()=>resolve(null)
      }catch{resolve(null)}
    })
  }
  key(name,item){return [0,1].includes(item?.index)&&!item.from?this.saves.prefix+item.index+'.'+name:null}
  // `item` is what `saves.commit` returned.
  async keep(name,item,state){
    const key=this.key(name,item)
    if(!key)return false
    if(state?.length<largest&&await this.ask('readwrite',slots=>slots.put(state,key))!==null)return true
    await this.ask('readwrite',slots=>slots.delete(key))
    return false
  }
  async read(name,item){
    const key=this.key(name,item)
    // A database that never answers must not keep a save from opening.
    const late=new Promise(resolve=>setTimeout(resolve,1000))
    const state=key&&await Promise.race([this.ask('readonly',slots=>slots.get(key)),late])
    return state instanceof Uint8Array?state:null
  }
}
// What the game reads in `u.game.persistence` after a save. Without room the store holds a save
// in memory, and that must not look as if it had been written, whatever its slot.
export function told(persistence,slot,status){
  const error=status.mode==='persistent'?{}:{error:status.reason}
  if(slot==='local')return {...status,...error}
  const {error:earlier,...rest}=persistence
  return {...rest,...error}
}
// The save that is opening. The game that is there stands still meanwhile, and only the
// finished run replaces it.
export class Loading {
  constructor(){this.now=null;this.count=0}
  // Null for a second press of the same one. Another save takes its place.
  begin(mode,slot,item,external=false){
    const one=this.now
    if(one&&!external&&!one.external&&one.mode===mode&&one.slot===slot)return null
    return this.now={request:++this.count,mode,slot,item,external,after:[]}
  }
  // A save or a seek asked for after a load is meant for the run that it brings. Without that
  // run it would write another one over the save, so it goes with it.
  hold(...message){return !!this.now?.after.push(message)}
  told({request,tick,ticks}){if(this.now?.request===request)Object.assign(this.now,{tick,ticks,shown:true})}
  // The answer to `request` is here. Null if nobody waits for that one any more.
  end(request){return this.now?.request===request?this.leave():null}
  leave(){const one=this.now;this.now=null;return one}
  // `u.game.opening`. A save with a state is open before there is anything to tell.
  model(){
    const one=this.now
    return one?.shown?{kind:one.mode,slot:one.slot,tick:one.tick,ticks:one.ticks}:null
  }
}
// One written generation of a slot.
const mark=(simulation,slot,item)=>simulation+'.'+item.generation+'.'+slot
export class Saves {
  constructor(game,build,simulation,disk=()=>globalThis.localStorage){
    this.game=game;this.build=build;this.simulation=simulation
    this.prefix='game.'+game+'.save-v1.'+simulation+'.'
    this.disk=disk;this.memory=new Map();this.marked=[]
  }
  usable(item){
    if(!item||item.schema!==1||item.game!==this.game||typeof item.record!=='string')return false
    const r=parse(item.record)
    return !!r&&r.simulation===this.simulation&&Number.isInteger(r.ticks)&&r.ticks>=0&&r.ticks===item.tick&&
       Array.isArray(r.inputs)&&typeof r.integrity==='string'&&(!item.interface||typeof item.interface==='string')
  }
  read(index,name){
    if(![0,1].includes(index))return null
    const packet=parse(this.disk().getItem(this.prefix+index+'.'+name))
    if(!packet||packet.index!==index||!Number.isSafeInteger(packet.generation))return null
    const {hash,...item}=packet
    if(checksum(JSON.stringify(item))!==hash||!this.usable(item))return null
    return packet
  }
  open(name){
    if(!validSlot(name))return null
    if(this.memory.has(name))return this.memory.get(name)
    try{
      const head=parse(this.disk().getItem(this.prefix+'head.'+name))
      if(head&&[0,1].includes(head.index)){
        const current=this.read(head.index,name)
        if(current&&current.hash===head.hash&&current.generation===head.generation)return current
        const prior=this.read(1-head.index,name)
        if(prior&&prior.generation<head.generation)return {...prior,recovered:true}
      }
      const legacy=parse(this.disk().getItem('game.'+this.game+'.'+name))
      if(legacy){
         const migrated={...legacy,schema:1,game:this.game,tick:parse(legacy.record)?.ticks}
         if(this.usable(migrated))return {...migrated,legacy:true}
      }
    }catch{}
    return null
  }
  commit(name,data){
    if(!validSlot(name))throw Error('Invalid save slot name')
    const previous=this.open(name)
    const {tick,record,camera,nextId,interface:ui}=data
    const item={schema:1,game:this.game,build:this.build,tick,record,camera,nextId,interface:ui}
    if(!this.usable(item))throw Error('This recording does not match the game')
    let generation=0,index
    try{
      const storage=this.disk(),pointer=this.prefix+'head.'+name
      const head=parse(storage.getItem(pointer))
      const active=previous?.recovered?previous.index:head?.index
      index=active===0?1:0
      generation=Math.max(previous?.generation||0,Number.isSafeInteger(head?.generation)?head.generation:0)+1
      const slot=this.prefix+index+'.'+name
      const body={...item,index,generation}
      const hash=checksum(JSON.stringify(body))
      const text=JSON.stringify({...body,hash})
      if(text.length>=limit)throw Error('Maximum save size exceeded')
      storage.setItem(slot,text)
      const stored=this.read(index,name)
      if(stored?.hash!==hash||stored.generation!==generation)throw Error('Incomplete save')
      storage.setItem(pointer,JSON.stringify({index,generation,hash}))
      this.memory.delete(name)
      return {mode:'persistent',slot:name,tick,generation,index}
    }catch{
      // Keep the last committed disk generation readable after a quota
      // failure or interruption, with the new value available in this tab.
      this.memory.set(name,item)
      return {mode:'memory',slot:name,tick,reason:'Save available in this tab only'}
    }
  }
  // The identity and the slot of every save of this game, of whatever version.
  written(){
    const family='game.'+this.game+'.save-v1.',found=[]
    try{
      const disk=this.disk()
      for(let i=0;i<disk.length;i++){
        const key=disk.key(i)
        const parts=key?.startsWith(family)&&/^([^.]+)\.head\.(.+)$/.exec(key.slice(family.length))
        if(parts&&validSlot(parts[2]))found.push({simulation:parts[1],slot:parts[2]})
      }
    }catch{}
    return found
  }
  writer(simulation){return new Saves(this.game,this.build,simulation,this.disk)}
  // What `load` tries for a slot: the save of this version, or else the longest one that
  // another version wrote there. `from` names the identity that wrote it. Only a replay
  // shows whether it fits. One that did not is left out from then on.
  openable(name){
    const own=this.open(name)
    if(own&&!this.refused(this.simulation,name,own))return own
    return this.written().filter(s=>s.slot===name&&s.simulation!==this.simulation)
      .map(s=>({...this.writer(s.simulation).open(name),from:s.simulation}))
      .filter(item=>item.record&&!this.refused(item.from,name,item))
      .sort((a,b)=>b.tick-a.tick||(a.from<b.from?1:-1))[0]??null
  }
  // Remember that this build can't go on from a save, so it is not offered again.
  refuse(name,item){
    this.marked=[...new Set([...this.marks(),mark(item.from??this.simulation,name,item)])].slice(-64)
    try{this.disk().setItem('game.'+this.game+'.save-refused-v1',JSON.stringify({build:this.build,saves:this.marked}))}catch{}
  }
  refused(simulation,name,item){return this.marks().includes(mark(simulation,name,item))}
  // Another build may have another engine, so what it refused counts for nothing here.
  marks(){
    try{
      const kept=parse(this.disk().getItem('game.'+this.game+'.save-refused-v1'))
      if(kept?.build===this.build&&Array.isArray(kept.saves))return kept.saves
    }catch{}
    return this.marked
  }
  // Saves of this game that `open` does not give: 'version' if another version of the game
  // wrote them, 'damaged' if neither generation can be read. `refused` says that this build
  // tried one and it did not fit. They stay where they are, so the version that wrote one
  // still opens it.
  others(){
    const found=[]
    for(const {simulation,slot} of this.written()){
      const item=this.writer(simulation).open(slot)
      if(!item){found.push({slot,reason:'damaged'});continue}
      const refused=this.refused(simulation,slot,item)
      if(refused||simulation!==this.simulation)found.push({slot,reason:'version',tick:item.tick,build:item.build,refused})
    }
    const order=v=>v.slot+' '+v.build
    return found.sort((a,b)=>(b.tick??-1)-(a.tick??-1)||(order(a)<order(b)?-1:1)).slice(0,32)
  }
  recording(name){
    const item=this.open(name)
    if(!item)throw Error('No recording in this slot')
    return item.record
  }
  importRecording(text){
    const r=parse(text)
    const item={schema:1,game:this.game,tick:r?.ticks,record:text}
    if(!this.usable(item))throw Error('Choose a compatible recording from this game.')
    // A shared recording contains only deterministic inputs. UI state,
    // display settings, camera and local storage never cross this boundary.
    return item
  }
}
