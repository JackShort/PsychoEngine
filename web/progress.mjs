// What a player keeps from one run of a game to the next: one small document per game,
// whatever version wrote it. The game reads it as `f.progress` and returns what to store.
// `crates/desktop/src/progress.rs` follows the same rules, and `tests/fixtures/progress.json`
// holds both to them.
//
// Two generations and a checksum catch a write that was cut off. The serial rises with each
// write, so a second tab can't write over what the first one stored: it gets the newer
// document instead, and its game joins the two.
export const FORMAT=1
const limit=1024*1024
function checksum(text){
  let h=2166136261
  for(let i=0;i<text.length;i++)h=Math.imul(h^text.charCodeAt(i),16777619)
  return (h>>>0).toString(16).padStart(8,'0')
}
function parse(raw){try{return typeof raw==='string'?JSON.parse(raw):null}catch{return null}}
const plain=v=>!!v&&typeof v==='object'&&!Array.isArray(v)
const serial=v=>Number.isSafeInteger(v?.serial)&&v.serial>0?v.serial:0
export class Progress {
  constructor(game,build,disk=()=>globalThis.localStorage){
    this.game=game;this.build=build;this.disk=disk
    this.prefix='game.'+game+'.progress-v1.'
    this.memory=null
    // The document that this run was given last, and the last one that it wrote itself.
    this.offered=this.own=0
    this.status={mode:'none'}
  }
  get(name){return this.disk().getItem(this.prefix+name)}
  generation(index){
    const packet=parse(this.get(index))
    if(packet?.format!==FORMAT||packet.game!==this.game||packet.index!==index||!serial(packet)||!plain(packet.sections))return null
    const {hash,...item}=packet
    return checksum(JSON.stringify(item))===hash?packet:null
  }
  // `document` is what counts now. `head` is the highest serial that was ever written.
  look(){
    const found={document:this.memory,head:serial(this.memory)}
    let raw
    try{raw=this.get('head')}catch{return found}
    if(raw===null)return found
    const head=parse(raw)
    // A later engine wrote it. Its document stays as it is.
    if(head?.format>FORMAT)return {...found,document:null,blocked:true}
    const index=head?.index===1?1:0
    found.head=Math.max(found.head,serial(head))
    found.index=index
    let document=this.generation(index)
    if(!document||document.serial!==serial(head)||document.hash!==head.hash){
      const rest=[document,this.generation(1-index)].filter(d=>d&&d.serial<=(serial(head)||Infinity))
      document=rest.sort((a,b)=>b.serial-a.serial)[0]??null
      if(document)found.index=document.index
      else found.damaged=true
    }
    found.head=Math.max(found.head,serial(document))
    if(document&&serial(document)>=serial(this.memory))found.document=document
    return found
  }
  // The document for the run that starts now, or null if there is none. `resumed` marks one
  // for a run that knew an older document.
  offer(resumed=false){
    const {document,blocked,damaged}=this.look()
    this.status=document?{mode:document===this.memory?'memory':'persistent',serial:document.serial}:{mode:'none'}
    if(blocked)this.status.reason='newer'
    if(damaged)this.status.reason='damaged'
    if(!document)return null
    this.offered=document.serial
    return {format:FORMAT,serial:document.serial,sections:document.sections,...(resumed&&{resumed:true})}
  }
  // The run that got the last offer has begun. The one before it may have written since then.
  begin(){
    this.own=0
    return serial(this.look().document)>this.offered?this.offer(true):null
  }
  // Store what a run returned: `{read,sections}`, where `read` is the serial that it knew.
  // Returns a newer document if there is one, for the run to join. Then nothing is stored.
  store({read=0,sections}){
    const found=this.look(),{document,blocked}=found,now=serial(document),ours=document===this.memory
    if(blocked){this.status={mode:'none',reason:'newer'};return null}
    if(!ours&&now>Math.max(read,this.own))return now>this.offered?this.offer(true):null
    // A section that this version does not know stays. One that a later version of the game
    // wrote is not written over.
    const next={...document?.sections},newer=[]
    let changed=ours
    for(const [id,part] of Object.entries(sections)){
      if(next[id]?.version>part.version){newer.push(id);continue}
      if(JSON.stringify(next[id])===JSON.stringify(part))continue
      next[id]=part;changed=true
    }
    const done=(mode,serial)=>{this.status={mode,serial,...(newer.length&&{newer})};return null}
    if(!changed){this.own=now;return done('persistent',now)}
    const index=found.index===0?1:0
    const body={format:FORMAT,game:this.game,build:this.build,serial:found.head+1,index,sections:next}
    const hash=checksum(JSON.stringify(body)),text=JSON.stringify({...body,hash})
    if(new TextEncoder().encode(text).length>limit){this.status={...this.status,reason:'size'};return null}
    try{
      const disk=this.disk(),put=(name,text)=>disk.setItem(this.prefix+name,text)
      // The last document of another version, and one that can't be read, stay as they were.
      if(found.damaged)for(const i of [0,1]){const raw=this.get(i);if(raw!==null)put('damaged.'+i,raw)}
      else if(!ours&&document.build!==this.build)put('before',JSON.stringify(document))
      put(index,text)
      if(this.generation(index)?.hash!==hash)throw Error('Incomplete write')
      put('head',JSON.stringify({format:FORMAT,serial:body.serial,index,hash}))
      this.memory=null;this.own=body.serial
      return done('persistent',body.serial)
    }catch{
      // No room, or no storage at all. It lasts as long as the tab.
      this.memory={...body,hash}
      return done('memory',body.serial)
    }
  }
}
// The part of a page that passes documents between its store and its worker. A game may
// return progress on every tick, so a write waits until `every` milliseconds have passed.
export class Keeper {
  constructor(store,send,every=1000){
    this.progress=store;this.send=send;this.every=every
    this.waiting=null;this.timer=0;this.last=-Infinity;this.foreign=false
  }
  hand(document){if(document)this.send(document)}
  // Right after the message that starts or restores a run, so its first live tick has it.
  // The progress of this player has no business in a recording from somebody else.
  start(resumed=false,foreign=false){
    this.next=foreign;this.flush()
    if(!foreign)this.hand(this.progress.offer(resumed))
  }
  // The worker answered, so everything that the run before it wrote has arrived.
  begun(){
    this.flush();this.foreign=!!this.next
    if(!this.foreign)this.hand(this.progress.begin())
  }
  // The worker could not start that run and goes on with the one before.
  failed(){this.next=this.foreign}
  take(write,now=performance.now()){
    if(this.foreign)return
    this.waiting=write
    const rest=this.last+this.every-now
    if(rest<=0)this.flush(now)
    else if(!this.timer)this.timer=setTimeout(()=>this.flush(),rest)
  }
  flush(now=performance.now()){
    clearTimeout(this.timer);this.timer=0
    const write=this.waiting
    if(!write)return
    this.waiting=null;this.last=now
    this.hand(this.progress.store(write))
  }
}
