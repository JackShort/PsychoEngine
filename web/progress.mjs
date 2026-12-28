// One progress journal per game. The page delivers documents to its worker
// and sets a timer only when the player has a deferred write.
import {playerBindings} from './input.mjs'
import {JournalDisk} from './storage.mjs'

export const FORMAT=1
export class Progress {
  constructor(game,build,disk=()=>globalThis.localStorage){
    this.book=new (playerBindings().ProgressBook)(game,build,new JournalDisk(disk))
    this.status=JSON.parse(this.book.status())
  }
  get offered(){return this.book.offered()}
  result(text){this.status=JSON.parse(this.book.status());return JSON.parse(text)}
  offer(resumed=false){return this.result(this.book.offer(resumed))}
  begin(){return this.result(this.book.begin())}
  store(write){return this.result(this.book.store(JSON.stringify(write)))}
}

export class Keeper {
  constructor(store,send,every=1000){
    this.progress=store;this.send=send
    this.schedule=new (playerBindings().WriteSchedule)(every)
    this.waiting=null;this.timer=0
  }
  hand(document){if(document)this.send(document)}
  start(resumed=false,foreign=false){
    const offer=this.schedule.start(foreign)
    this.flush()
    if(offer)this.hand(this.progress.offer(resumed))
  }
  begun(){
    this.flush()
    if(this.schedule.begun())this.hand(this.progress.begin())
  }
  failed(){this.schedule.failed()}
  take(write,now=performance.now()){
    const delay=this.schedule.wait(now)
    if(delay<0)return
    this.waiting=write
    if(!delay)this.flush(now)
    else if(!this.timer)this.timer=setTimeout(()=>this.flush(),delay)
  }
  flush(now=performance.now()){
    clearTimeout(this.timer);this.timer=0
    const write=this.waiting
    if(!write)return
    this.waiting=null;this.schedule.flushed(now)
    this.hand(this.progress.store(write))
  }
}
