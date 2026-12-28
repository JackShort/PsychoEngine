// Browser IO for the player's save and progress journals. File selection,
// transaction ordering and recovery belong to the compiled player.
import {playerBindings} from './input.mjs'

export class JournalDisk {
  constructor(factory){this.factory=factory}
  read(key){try{return this.factory().getItem(key)??undefined}catch{return undefined}}
  write(key,text){try{this.factory().setItem(key,text);return true}catch{return false}}
  list(prefix){
    const names=[]
    try{
      const disk=this.factory()
      for(let i=0;i<disk.length;i++){
        const key=disk.key(i)
        if(key?.startsWith(prefix))names.push(key)
      }
    }catch{}
    return JSON.stringify(names)
  }
}
// The states that saves of this version open from without a replay. They are binary and lie in
// IndexedDB, so they never take room from the recordings. Without it, or without room in it,
// a save opens by replay. `Run::open` finds out by itself if a state does not belong.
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
  key(name,item){return this.saves.book.state_key(name,item?.index??-1,!!item?.from)??null}
  // `item` is what `saves.commit` returned.
  async keep(name,item,state){
    const key=this.key(name,item)
    if(!key)return false
    if(this.saves.book.keep_state(state?.length??-1)&&await this.ask('readwrite',slots=>slots.put(state,key))!==null)return true
    await this.ask('readwrite',slots=>slots.delete(key))
    return false
  }
  async read(name,item){
    const key=this.key(name,item)
    // A database that never answers must not keep a save from opening.
    const late=new Promise(resolve=>setTimeout(resolve,this.saves.book.timeout_ms()))
    const state=key&&await Promise.race([this.ask('readonly',slots=>slots.get(key)),late])
    return state instanceof Uint8Array?state:null
  }
}
export function told(previous,slot,status){
  return JSON.parse(playerBindings().pe_save_status(JSON.stringify(previous),slot,JSON.stringify(status)))
}

// Keep opaque worker messages and the requested item on the page. The player
// decides when a request is current, replaced or ready for display.
export class Loading {
  constructor(){this.now=null}
  begin(mode,slot,item,external=false){
    this.book??=new (playerBindings().OpeningBook)()
    const request=this.book.begin(mode,slot,external)
    if(!request)return null
    return this.now={request,mode,slot,item,external,after:[]}
  }
  hold(...message){return !!this.now?.after.push(message)}
  told({request,tick,ticks}){
    if(this.book?.told(request,tick,ticks))Object.assign(this.now,{tick,ticks,shown:true})
  }
  end(request){
    if(!this.book?.end(request))return null
    const one=this.now;this.now=null;return one
  }
  leave(){return this.end(this.now?.request??0)}
  model(){return this.now?JSON.parse(this.book.model()):null}
}

export class Saves {
  constructor(game,build,simulation,disk=()=>globalThis.localStorage){
    this.game=game;this.build=build;this.simulation=simulation;this.disk=disk
    this.book=new (playerBindings().SaveBook)(game,build,simulation,new JournalDisk(disk))
    this.prefix=this.book.prefix()
  }
  open(slot){return JSON.parse(this.book.open(slot))}
  openable(slot){return JSON.parse(this.book.openable(slot))}
  commit(slot,{tick,record,camera,nextId,interface:ui}){
    // Binary snapshots have their own IndexedDB path. Never marshal them as JSON.
    return JSON.parse(this.book.commit(slot,JSON.stringify({tick,record,camera,nextId,interface:ui})))
  }
  refuse(slot,{from,generation}){this.book.refuse(slot,JSON.stringify({from,generation}))}
  others(){return JSON.parse(this.book.others())}
  recording(slot){return this.book.recording(slot)}
  importRecording(text){return JSON.parse(this.book.import_recording(text))}
}
