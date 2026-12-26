// One optional local presentation for an invited peer. Only NetworkPeer
// advances simulation time. Asset loading can hold a frame, never a host tick.
import * as Player from './player.js'
import {compileLater,pipelineBatch} from './pipelines.mjs'

const extent=(value,fallback)=>{
  const size=value??fallback
  if(!Number.isSafeInteger(size)||size<64||size>16384)throw Error('Choose a canvas dimension from 64 through 16384 pixels')
  return size
}
const scaleValue=value=>{
  if(!Number.isFinite(value)||value<.5||value>2)throw Error('Choose a rendering scale from 0.5 through 2')
  return value
}
const decode=bytes=>new TextDecoder().decode(bytes)
const empty=new Uint8Array()
function indexOf(bytes){
  const index=JSON.parse(decode(bytes))
  const paths=Object.values(index.scenes||{})
  if(index.version!==1||!paths.length||paths.length>4096||index.scenes[index.initial]!==''||
      new Set(paths).size!==paths.length||paths.some(s=>s!==''&&!/^levels\/[0-9a-f]{20}\/$/.test(s)))
    throw Error('The level index is invalid.')
  return index.scenes
}
// The foundation, whose other files its page lists, one after the other.
async function foundation(read,[page]){
  if(!page?.parts?.length)return read('scenery/foundation.mesh')
  const files=[{name:'foundation',bytes:page.bytes},...page.parts]
  const out=new Uint8Array(files.reduce((sum,file)=>sum+file.bytes,0))
  let end=0
  // Each goes to its place as soon as it is there, so that they don't all wait beside the whole.
  await Promise.all(files.map(async({name,bytes})=>{
    const place=out.subarray(end,end+=bytes),file=await read('scenery/'+name+'.mesh')
    if(file.length!==bytes)throw Error('Incomplete file • '+name)
    place.set(file)
  }))
  return out
}
async function bundle(get,folder,compact,sky){
  const read=name=>get(folder+name)
  const graph=decode(await read('scenery.json'))
  const {materials=[],pages=[],backgroundWidth}=JSON.parse(graph)
  const [base,coarse,dome]=await Promise.all([foundation(read,pages),
    materials.length?read('materials/coarse.mat'):empty,sky?read('world.sky'):empty])
  const fine=[],chunks=[]
  for(const item of materials)fine.push(await read('materials/'+item.slot+'-'+(compact?256:512)+'.mat'))
  for(const page of pages)if(page.id!==0)chunks.push([page.id,await read('scenery/'+page.name+'.mesh')])
  const detail=compact?[]:materials.filter(layer=>layer.detailEdge).map(layer=>({
    slot:layer.slot,edge:layer.detailEdge,path:folder+'materials/'+layer.slot+'-'+layer.detailEdge+'.mat'}))
  if(!compact&&sky&&backgroundWidth)detail.push({background:true,path:folder+'background.sky'})
  return {base,coarse,dome,graph,fine,chunks,detail}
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
    width=extent(width,canvas.width);height=extent(height,canvas.height)
    if(resolveWidth!==undefined)resolveWidth=extent(resolveWidth,width)
    if(resolveHeight!==undefined)resolveHeight=extent(resolveHeight,height)
    scale=scaleValue(scale)
    canvas.width=width;canvas.height=height
    const levels=scene.game.play?.levels?indexOf(await get('levels.json')):null
    const header=levels?JSON.parse(peer.game.levelHeader()):null
    if(levels&&!Object.hasOwn(levels,header.scene))throw Error('The active level was not packaged.')
    const environment=header?.environment??scene.game.environment
    const [b,ui]=await Promise.all([
      planar?null:bundle(get,levels?levels[header.scene]:'',compact,environment.sky?.asset),
      portable?get('interface.pui'):null])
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
      const fallback=scene.scene.entities.find(e=>e.components.Camera&&!e.parent&&(!header||header.ids.includes(e.id)))
      if(fallback)view.#camera={...fallback.components.Camera,eye:fallback.components.Transform?.translation??[0,10,15]}
      return view
    }catch(error){
      gpu.free()
      throw error
    }
  }
  #desired(){return JSON.parse(this.#peer.game.levelStatus()).id}
  async #switch(id){
    if(!Object.hasOwn(this.#levels,id))throw Error('The destination is missing from this package.')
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
    if(this.closed)throw Error('The network view has been detached')
    if(!this.#levels)return true
    if(this.#loading)return false
    if(this.#fault){
      const problem=this.#fault
      this.#fault=null
      throw problem
    }
    const id=this.#desired()
    if(id===this.#resident)return true
    this.#loading=this.#switch(id).catch(e=>{this.#fault=e}).finally(()=>{
      this.#loading=null
      if(this.#closed)this.#dispose()
    })
    return false
  }
  resize(width,height,scale=this.#scale,resolveWidth,resolveHeight){
    if(this.closed||this.loading)throw Error('Wait until the view is ready before resizing.')
    this.#canvas.width=extent(width)
    this.#canvas.height=extent(height)
    if(resolveWidth!==undefined)resolveWidth=extent(resolveWidth,width)
    if(resolveHeight!==undefined)resolveHeight=extent(resolveHeight,height)
    this.#scale=scaleValue(scale)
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
    if(goals.length&&!item.background&&!goals[item.slot]){queue.push(item);return}
    const {slot,edge,path}=item
    this.#detailBusy=true
    try{
      if(item.background){
        if(!item.data){
          const bytes=await this.#get(path)
          if(this.closed||this.loading||this.#detail!==queue)return
          item.data=Player.prepare_background(bytes)
        }
        item.offset=this.#renderer.backgroundSlice(item.data,item.offset??0)
        if(item.offset)queue.push(item)
        return
      }
      if(this.#renderer.residentMaterials()[slot]>=edge)return
      const bytes=await this.#get(path)
      if(this.closed||this.loading||this.#detail!==queue)return
      this.#renderer.materials(bytes)
      // It can lose its place later, so a small pool keeps asking.
      if(goals.length)queue.push(item)
    }catch{
      if(this.#detail===queue)this.#detailMissing.push(item.background?{background:true}:{slot,edge})
    }finally{this.#detailBusy=false}
  }
  draw({camera,alpha=1,cut=false,interface:ui}={}){
    if(!this.ready())return false
    if(!Number.isFinite(alpha)||alpha<0||alpha>1)throw Error('Interpolation must be within [0, 1]')
    const peer=this.#peer
    const actor=peer.game
    const tick=actor.tick()
    const lens=camera??JSON.parse(actor.game_camera(alpha))??this.#camera
    const corrected=peer.revision!==this.#revision
    const changed=this.#cut||tick<this.#lastTick||corrected||cut||Boolean(lens?.cut&&tick!==this.#lastTick)
      ||!camera&&!!JSON.parse(actor.missed_cuts?.(this.#lastTick)||'null')?.camera
    const opts={...lens,alpha,seconds:Math.max(0,tick-1+alpha)/60,scale:this.#scale,
      cut:changed,clearGi:this.#cut||corrected||tick<this.#lastTick,live:true}
    this.#feedback=null
    if(ui)this.#renderer.interface_frame(JSON.stringify(ui))
    if(!this.#renderer.draw(actor,JSON.stringify(opts)))return false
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
