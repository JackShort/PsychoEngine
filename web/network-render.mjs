// One optional local presentation for an invited peer. Only NetworkPeer
// advances simulation time. Asset loading can hold a frame, never a host tick.
import {networkBindings} from './network.mjs'
import {compileLater,pipelineBatch} from './pipelines.mjs'

function plan(op,values){
  const result=JSON.parse(networkBindings().pe_net_query('scene',JSON.stringify({...values,op})))
  if(result?.error)throw Error(result.error)
  return result
}
const decode=bytes=>new TextDecoder().decode(bytes)
const empty=new Uint8Array()
export async function readRemoteFoundation(read,base){
  if(base.direct)return read(base.direct)
  const out=new Uint8Array(base.bytes)
  await Promise.all(base.files.map(async({name,bytes,path,offset})=>{
    const file=await read(path)
    if(file.length!==bytes)throw Error('Incomplete file • '+name)
    out.set(file,offset)
  }))
  return out
}
async function bundle(get,folder,compact,sky){
  const read=name=>get(folder+name)
  const graph=decode(await read('scenery.json'))
  const request=plan('bundle',{folder,compact,sky:!!sky,graph:JSON.parse(graph)})
  const [base,coarse,dome]=await Promise.all([readRemoteFoundation(read,request.base),
    request.coarse?read(request.coarse):empty,request.dome?read(request.dome):empty])
  const fine=[],chunks=[]
  for(const path of request.fine)fine.push(await read(path))
  for(const item of request.chunks)chunks.push([item.id,await read(item.path)])
  return {base,coarse,dome,graph,fine,chunks,detail:request.detail}
}
function install(gpu,b){
  for(const bytes of b.fine)gpu.materials(bytes)
  for(const [id,bytes] of b.chunks)gpu.page(id,bytes)
}

export class NetworkView{
  #peer
  #renderer
  #canvas
  #cut=true
  #lastTick=-1
  #corrections=0
  #revision=0
  #scale=1
  #camera=null
  #feedback=null
  #hasInterface=false
  #closed=false
  #compact
  #detail=[]
  #detailBusy=false
  #completing=false
  #detailMissing=[]
  #get
  #levels=null
  #resident=null
  #loading=null
  #switches=0
  #fault
  get feedback(){return this.#feedback}
  get portable(){return this.#hasInterface}
  get level(){return this.#resident}
  get loading(){return !!this.#loading}
  get closed(){return this.#closed}
  static async create(peer,canvas,get,scene,{width,height,resolveWidth,resolveHeight,scale=1,compact=true,portable=false,planar=false}={}){
    const Player=networkBindings()
    const size=plan('size',{width,height,resolveWidth,resolveHeight,scale,canvasWidth:canvas.width,canvasHeight:canvas.height})
    canvas.width=width=size.width
    canvas.height=height=size.height
    const levels=scene.game.play?.levels?plan('index',{index:JSON.parse(decode(await get('levels.json')))}).scenes:null
    const header=levels?JSON.parse(peer.game.levelHeader()):null
    const start=plan('setup',{levels,header,environment:scene.game.environment,entities:scene.scene.entities,portable,planar})
    const [b,ui]=await Promise.all([
      start.planar?null:bundle(get,start.folder,compact,start.sky),start.ui?get(start.ui):null])
    if(typeof canvas.transferControlToOffscreen==='function')canvas=canvas.transferControlToOffscreen()
    const gpu=planar?await Player.PlanarRenderer.connect(canvas,compact,width,height):
      await Player.Renderer.connect(canvas,peer.game,b.graph,b.base,compact,width,height,scale,undefined,resolveWidth,resolveHeight,undefined,pipelineBatch())
    try{
      if(ui)gpu.interface_load(ui)
      if(b){
        if(b.dome.length)gpu.sky(b.dome)
        if(b.coarse.length)gpu.materials(b.coarse)
        install(gpu,b)
      }
      const view=new NetworkView()
      view.#peer=peer
      view.#renderer=gpu
      view.#canvas=canvas
      view.#scale=scale
      view.#hasInterface=!!ui
      view.#levels=levels
      view.#resident=header?.scene??null
      view.#get=get
      view.#compact=compact
      view.#detail=b?.detail??[]
      view.#camera=start.camera
      return view
    }catch(error){
      gpu.free()
      throw error
    }
  }
  #desired(){return JSON.parse(this.#peer.game.levelStatus()).id}
  async #switch(id){
    const game=this.#peer.game
    const header=JSON.parse(game.levelHeader())
    const b=await bundle(this.#get,this.#levels[id],this.#compact,header.environment.sky?.asset)
    if(this.closed||this.#desired()!==id)return
    // The peer can process new deltas while WebGPU allocates the replacement.
    // Never keep a borrow on the active Wasm cursor across an asynchronous call.
    const scratch=game.navigationCopy()
    let prepared
    try{
      prepared=await this.#renderer.prepareLevel(scratch,id,b.graph,b.base,b.coarse,b.dome)
    }finally{scratch.free()}
    if(this.closed||this.#desired()!==id){prepared.free();return}
    this.#renderer.commitLevel(game,prepared)
    install(this.#renderer,b)
    this.#detail=b.detail
    this.#detailMissing=[]
    this.#resident=id
    this.#switches++
    this.#cut=true
  }
  // Return false while holding the previous valid image. A failed load is
  // reported to the host page and can be retried on the next sync.
  ready(){
    const id=this.#levels&&!this.#closed&&!this.#loading?this.#desired():null
    const action=plan('ready',{closed:this.#closed,loading:this.loading,levels:!!this.#levels,
      fault:!!this.#fault,resident:this.#resident,desired:id,included:!!this.#levels&&Object.hasOwn(this.#levels,id)})
    if(action==='ready')return true
    if(action==='wait')return false
    if(action==='fault'){
      const problem=this.#fault
      this.#fault=null
      throw problem
    }
    this.#loading=this.#switch(id).catch(e=>{this.#fault=e}).finally(()=>{
      this.#loading=null
      if(this.#closed)this.#dispose()
    })
    return false
  }
  resize(width,height,scale=this.#scale,resolveWidth,resolveHeight){
    const size=plan('size',{unavailable:this.closed||this.loading,width,height,resolveWidth,resolveHeight,scale})
    this.#canvas.width=size.width
    this.#canvas.height=size.height
    this.#scale=size.scale
    this.#renderer.resize(width,height,scale,resolveWidth,resolveHeight)
    this.#cut=true
  }
  // Defer optional packets until an ordinary frame has been submitted.
  // A late response belongs only to the exact level bundle that queued it.
  async #upgrade(){
    const queue=this.#detail
    const item=queue.shift()
    // A texture pool too small for every layer names what to load now. The
    // rest waits at the end of the queue for its turn.
    const goals=this.#renderer.materialGoals?.()??[]
    const {slot,path}=item
    const step=plan('detail',{item:{slot,edge:item.edge,background:item.background},tracked:!!goals.length,
      wanted:!!goals[slot],resident:item.background?null:this.#renderer.residentMaterials()[slot]})
    if(step.action==='defer'){queue.push(item);return}
    if(step.action==='skip')return
    this.#detailBusy=true
    try{
      if(step.action==='background'){
        if(!item.data){
          const bytes=await this.#get(path)
          if(this.closed||this.loading||this.#detail!==queue)return
          item.data=networkBindings().prepare_background(bytes)
        }
        item.offset=this.#renderer.backgroundSlice(item.data,item.offset??0)
        if(item.offset)queue.push(item)
        return
      }
      const bytes=await this.#get(path)
      if(this.closed||this.loading||this.#detail!==queue)return
      this.#renderer.materials(bytes)
      // It can lose its place later, so a small pool keeps asking.
      if(step.repeat)queue.push(item)
    }catch{
      if(this.#detail===queue)this.#detailMissing.push(step.missing)
    }finally{this.#detailBusy=false}
  }
  draw({camera,alpha=1,cut=false,interface:ui}={}){
    if(!this.ready())return false
    const peer=this.#peer
    const actor=peer.game
    const tick=actor.tick()
    const {options}=plan('draw',{camera,alpha,requested:cut,scale:this.#scale,tick,last:this.#lastTick,
      revision:peer.revision,previous:this.#revision,cut:this.#cut,fallback:this.#camera,
      scripted:camera?null:JSON.parse(actor.game_camera(alpha)),missed:!camera&&!!JSON.parse(actor.missed_cuts?.(this.#lastTick)||'null')?.camera})
    this.#feedback=null
    if(ui)this.#renderer.interface_frame(JSON.stringify(ui))
    if(!this.#renderer.draw(actor,JSON.stringify(options)))return false
    if(!this.#completing&&this.#renderer.laterPipeline()!==undefined){
      const owner=this.#renderer
      this.#completing=true
      compileLater(owner,()=>owner===this.#renderer,async step=>{
        while(this.#loading)await this.#loading
        return step()
      }).then(()=>{this.#completing=false},e=>console.warn('Later pipelines:',e))
    }
    if(this.#hasInterface){
      const packet=this.#renderer.interface_feedback()
      if(packet)this.#feedback=JSON.parse(packet)
    }
    this.#lastTick=tick
    this.#corrections=peer.corrections.length
    this.#revision=peer.revision
    if(this.#detail.length&&!this.#detailBusy)void this.#upgrade()
    this.#cut=false
    return true
  }
  report(){
    const peer=this.#peer
    return {client:peer.client,confirmed:peer.tick,predicted:peer.game.tick(),displayed:this.#lastTick,
      corrections:this.#corrections,status:peer.status,renderer:JSON.parse(this.#renderer.report()),
      unavailableMaterials:this.#detailMissing,
      level:this.#resident,loading:this.loading,switches:this.#switches}
  }
  #dispose(){this.#renderer?.free();this.#renderer=null}
  close(){
    this.#closed=true
    if(!this.#loading)this.#dispose()
  }
}
