// Cross-check engine film receipts, per-tick published world rows and the
// actual atlas texture. Use one sealed build and a single take throughout.
import {strict as assert} from 'node:assert'
import {readFile,writeFile,copyFile,mkdir} from 'node:fs/promises'
import {createRequire} from 'node:module'
import path from 'node:path'
import {sha256,openCache,openAtlas,projector} from './playback.mjs'
const require=createRequire(import.meta.url)
const {PNG}=require(process.env.NODE_LIB?path.join(process.env.NODE_LIB,'pngjs'):'pngjs')
const folder=path.resolve(process.argv[2]), evidence=path.join(folder,'evidence')
await mkdir(evidence,{recursive:true})
const load=(...parts)=>readFile(path.join(folder,...parts))
const json=async (...parts)=>JSON.parse(await load(...parts))
const pathOf=(...parts)=>path.join(evidence,...parts)
const copy=(name,from=name)=>copyFile(path.join(folder,from),pathOf(name))
const zeros='0'.repeat(64)
const mean=list=>list.reduce((a,b)=>a+b,0)/list.length
const max=list=>Math.max(...list)
const close=(a,b,epsilon=1e-7)=>assert.ok(Math.abs(a-b)<epsilon,a+' vs '+b)
const record=await json('author.json'),take=await json('recording.json')
const commits=await json('commits.json'),seal=await json('build-verify.json')
const agent=await json('agent-atlas.json'),pages=await json('agent-cache.json')
assert.equal(agent.build,record.build)
assert.equal(agent.revision,record.revision)
assert.equal(seal.build,record.build)
assert.equal(pages.staleRejected,true)
const source={build:record.build,revision:record.revision,seal:seal.manifestSha256,
  document:record.source.effect,release:record.release,plugin:record.manifests.vfx,
  take:take.integrity,player:record.playerSha256,seed:take.seed,simulation:take.simulation}

const result={schema:1,source,profiles:[],clips:[],pipeline:{
  sampleRate:60,temporal:3,spatial:1,warmupDrawsPerFrame:2,exposureSeconds:1/120,
  quality:'review',width:512,height:288,sealedGpu:'BrowserWebGpu',
  limitations:['The CPU cache covers sprite particle rows, prior centers and rotation.',
    'The atlas includes its background. Threshold masks compare the open and closed controls.',
    'Projected quad area is an estimate. Fragment overdraw was unavailable.']}}
let cache,viewChecks,firstPlan
for(const profile of ['standard','compact']){
  const at='capture-'+profile
  const header=await load(at,'cache.json'),bytes=await load(at,'cache.bin')
  const expected={metadataSha256:await sha256(header),source}
  const page=await openCache(header,bytes,expected)
  const m=page.metadata
  assert.equal(m.profile,profile)
  assert.equal(m.sha256,pages.sha256)
  assert.equal(m.bytes,pages.matchedBytes)
  assert.equal(m.bytes,pages.pages.reduce((n,p)=>p.bytes+n,0))
  assert.equal(page.first,1)
  assert.equal(page.last,take.ticks)
  for(const c of commits)assert.equal(m.rows[c.tick-1].state,c.digest)
  assert.deepEqual(m.rows[240].emitters,[110,288])
  assert.deepEqual(m.rows.slice(0,241).reduce(([a,b],r)=>[a+r.born[0],b+r.born[1]],[0,0]),[640,1584])
  if(cache){
    assert.equal(cache.metadata.birthSchedule,m.birthSchedule)
    assert.equal(cache.metadata.sha256,m.sha256)
  }else{
    cache=page
    const stale={...expected,source:{...source,release:zeros}}
    await assert.rejects(openCache(header,bytes,stale),/stale source.release/)
    assert.throws(()=>cache.sample(take.ticks+1),/outside/)
    assert.throws(()=>cache.sample(0),/outside/)
  }
  const proof=await json(at,'checks.json')
  const {backward,other,restored}=proof
  assert.equal(backward.tick,121)
  assert.equal(backward.sha256,other.sha256)
  assert.equal(backward.sha256,restored.sha256)
  assert.equal(backward.sha256,m.rows[120].sha256)
  assert.ok(other.frame>backward.frame && restored.frame>other.frame)
  const rows=proof.scans.flatMap(s=>s.rows)
  assert.equal(rows.length,510)
  for(const row of rows){
    assert.equal(row.sha256,m.rows[row.tick-1].sha256)
    assert.equal(row.count,m.rows[row.tick-1].count)
    assert.ok(row.centerDepthPassed>0 && row.maxError<1e-5)
  }
  if(viewChecks){
    const baseline=viewChecks.scans.flatMap(s=>s.rows)
    rows.forEach((r,i)=>{
      for(const k of ['tick','frame','view','time','alpha','count','sha256'])
        assert.equal(r[k],baseline[i][k])
    })
  }else viewChecks=proof
  result.profiles.push({profile,backend:m.gpu.backend,
    committedTicks:m.rows.length,birthSchedule:m.birthSchedule,particleSha256:m.sha256,
    seek:{backwardFrom:page.last,checkpoint:89,target:121,cameraRepeat:true,sha256:backward.sha256},
    logicalBirthsThroughTick241:{drops:640,spray:1584},
    shutterViews:rows.length,maximumGpuPositionErrorMeters:max(rows.map(r=>r.maxError)),
    minimumCentersPassingDepth:Math.min(...rows.map(r=>r.centerDepthPassed))})
}
result.cache={verifiedBytes:pages.matchedBytes,firstTick:pages.firstTick,lastTick:pages.lastTick,
  cachePages:pages.pages.map(({startStep,count,sha256,bytes,fuel})=>({startStep,count,sha256,bytes,fuel})),
  staleDependencyRejected:true}

function compare(left,right){
  assert.equal(left.width,right.width)
  assert.equal(left.height,right.height)
  let error=0,changed=0
  for(let i=0;i<left.data.length;i+=4){
    let different=false
    for(let c=0;c<3;c++){
      const d=Math.abs(left.data[i+c]-right.data[i+c])
      error+=d
      different ||= d>=8
    }
    if(different)changed++
  }
  const count=left.width*left.height
  return {meanAbsolute8:error/(count*3),changedFraction8:changed/count}
}
const shared=new Map(),pairs=[]
for(const fps of [24,60]){
  const info=await json('receipt-'+fps+'.json')
  const plan=await json('clip-'+fps+'.json')
  const clip=plan.report.clip
  assert.equal(clip.source.document,source.document)
  assert.equal(clip.source.dependencies.release,source.release)
  assert.equal(clip.source.dependencies.recording,source.take)
  const {movie,replay,verification,sequence,settings}=info
  assert.deepEqual(sequence,clip.filmPlan.sequence)
  assert.equal(verification.valid,true)
  assert.equal(verification.complete,true)
  assert.equal(verification.failures,0)
  assert.equal(verification.frames,2*fps+1)
  assert.equal(movie.verified,true)
  assert.equal(movie.decoded,verification.frames)
  assert.equal(movie.plan,info.plan)
  assert.equal(movie.build,record.build)
  assert.equal(replay.matchesPlan,true)
  assert.equal(replay.take,take.integrity)
  assert.equal(replay.differences,0)
  assert.equal(replay.compared,243)
  assert.equal(replay.finalState,take.digest)
  if(firstPlan)assert.equal(firstPlan.stateHash,replay.stateHash)
  else firstPlan=replay
  for(const k of ['width','height','temporal','spatial','rays','warmup','shadows'])
    assert.equal(settings[k],clip.filmPlan[k])
  const root=path.join('project',info.root)
  const manifest=await load(root,'manifest.json')
  assert.equal(await sha256(manifest),info.manifest)
  const m=JSON.parse(manifest)
  assert.equal(m.buildSeal,source.seal)
  assert.equal(m.take,source.take)
  const name='falls-'+fps+'.webm'
  const video=await load(root,movie.media.path)
  assert.equal(await sha256(video),movie.media.sha256)
  const scan=viewChecks.scans.find(s=>s.fps===fps)
  const poses=[[],[],[]], visuals=[]
  const offsets=clip.shutterOffsetsTicks
  const decoded=new Set()
  const clock=await json(root,'states.json')
  for(let index=0;index<verification.frames;index++){
    const frame=String(index).padStart(6,'0')
    const row=await json(root,'frames',frame+'.json')
    const png=await load(root,'png',frame+'.png')
    const h=await sha256(png)
    assert.equal(row.files['png/'+frame+'.png'].sha256,h)
    assert.equal(row.frame,index)
    assert.equal(row.plan,info.plan)
    assert.equal(row.reports.beauty.samples,3)
    assert.equal(row.reports.beauty.draws,5)
    decoded.add(h)
    const view=row.sample.views[0], camera=view.camera
    const shot=Math.floor(index/fps), j=index%fps
    const spec=sequence.shots[shot]
    assert.equal(view.shot,spec.id)
    assert.equal(view.state,cache.metadata.rows[camera.tick-1].state)
    assert.equal(view.state,clock.digests[camera.tick])
    assert.equal(camera.tick,Math.ceil(camera.takeTick))
    close(camera.takeTick,121+j*60/fps)
    close(camera.shutter,3*fps)
    close(camera.fov,56)
    assert.deepEqual(camera.eye,spec.tracks.eye)
    assert.deepEqual(camera.target,spec.tracks.target)
    assert.equal(view.cut,j===0)
    const samples=scan.rows.slice(index*3,index*3+3)
    const projection=projector(camera,settings.width,settings.height)
    for(const [k,s] of samples.entries()){
      close(s.time,camera.takeTick+offsets[k])
      assert.equal(s.view,shot)
      assert.equal(s.subsample,k-1)
      assert.equal(s.tick,Math.ceil(s.time))
      const sample=cache.sample(s.time)
      assert.equal(sample.particles.length,s.count)
      close(sample.alpha,s.alpha)
      const inFrame=sample.particles.map(projection).filter(p=>p?.inFrame).length
      assert.ok(inFrame>=s.centerDepthPassed && inFrame<=s.count)
      poses[shot].push(inFrame)
    }
    const key=shot+'-'+camera.takeTick
    if(j===0)visuals.push(PNG.sync.read(png))
    if(fps===24&&j%2===0){
      shared.set(key,{png,samples,view})
    }else if(fps===60&&j%5===0){
      const a=shared.get(key)
      assert.equal(a.view.state,view.state)
      assert.deepEqual(a.view.camera.eye,camera.eye)
      for(const [k,s] of samples.entries()){
        close(a.samples[k].time,s.time)
        assert.equal(a.samples[k].sha256,s.sha256)
      }
      const difference=compare(PNG.sync.read(a.png),PNG.sync.read(png))
      assert.ok(difference.meanAbsolute8<8,'shutter pair diverged '+JSON.stringify(difference))
      pairs.push({key,...difference})
    }
  }
  assert.equal(decoded.size,verification.frames)
  const switchView=compare(visuals[0],visuals[1]),restoreView=compare(visuals[0],visuals[2])
  assert.ok(restoreView.meanAbsolute8<8)
  assert.ok(switchView.meanAbsolute8>restoreView.meanAbsolute8+3)
  await writeFile(pathOf(name),video)
  result.clips.push({fps,file:name,sha256:movie.media.sha256,frames:movie.decoded,
    enginePlan:info.plan,packagePlan:clip.digest,manifestSha256:info.manifest,
    verifiedStates:replay.compared,verifiedFrames:verification.frames,
    sourceFrames:grid(movie),stateHash:replay.stateHash,verificationFailures:verification.failures,
    shutterOffsetsTicks:offsets,cameras:sequence.shots.map((s,i)=>({
      id:s.id,range:s.range,eye:s.tracks.eye,target:s.tracks.target,
      focalMm:s.tracks.focalMm,exposureDegrees:sequence.shutter,firstCenter:121,
      minimumProjectedCenters:Math.min(...poses[i])})),switchView,restoreView})
  console.log(name,switchView.meanAbsolute8,restoreView.meanAbsolute8)
}
function grid(movie){
  return {codec:movie.video,decoded:movie.decoded,maximumGridError8:movie.maxGridError8,
    gridChecks:movie.gridChecks.length,maxFrameErrorSeconds:movie.maxFrameErrorSeconds}
}
assert.equal(pairs.length,25)
result.matched={centers:pairs.length,subframes:pairs.length*3,
  identicalPublishedWorldRows:true,identicalCenterState:true,
  meanAbsolute8:mean(pairs.map(p=>p.meanAbsolute8)),maxMeanAbsolute8:max(pairs.map(p=>p.meanAbsolute8)),
  gate:8,channelRange:[0,255]}
console.log('matched',result.matched)

const controls=await json('agent-control.json')
const texture=await load('agent-atlas.png'), manifest=await load('atlas-manifest.json')
const metadataSha256=agent.files.metadata.metadata.sha256
const pins={metadataSha256,source:{document:source.document,dependencies:{
  buildSeal:source.seal,release:source.release,player:source.player}}}
const book=await openAtlas(manifest,texture,pins)
assert.deepEqual(book.metadata,agent.metadata)
assert.equal(book.at(.5).index,0)
assert.equal(book.at(.5,false).index,5)
assert.throws(()=>book.at(-.1))
await assert.rejects(openAtlas(manifest,texture,{...pins,source:{document:zeros}}),/stale/)
await assert.rejects(openAtlas(manifest,texture,{...pins,metadataSha256:zeros}),/stale/)
const corrupt=texture.slice(0,-1)
await assert.rejects(openAtlas(manifest,corrupt,pins),/stale/)
const atlas=PNG.sync.read(texture)
const mask=new PNG({width:atlas.width,height:atlas.height})
mask.data.fill(0)
const items=[]
let compared=0
const pad=book.metadata.padding, stride=atlas.width
for(const [i,t] of agent.tiles.entries()){
  const sourceBytes=await load('agent-source-'+i+'.png')
  const closedBytes=await load('agent-closed-'+i+'.png')
  const src=PNG.sync.read(sourceBytes), closed=PNG.sync.read(closedBytes)
  const frame=book.at((i+.5)/book.metadata.fps[0])
  assert.equal(frame.index,i)
  assert.equal(frame.sha256,await sha256(sourceBytes))
  assert.equal(t.sha256,frame.sha256)
  assert.equal(await sha256(closedBytes),controls.tiles[i].sha256)
  assert.equal(controls.tiles[i].checks[0].words[2],0)
  assert.equal(t.tick,frame.takeTick)
  assert.equal(t.digest,cache.metadata.rows[t.tick-1].state)
  const [x,y,w,h]=frame.rect
  assert.equal(src.width,w); assert.equal(src.height,h)
  let changed=0
  const bounds=[w,h,0,0]
  for(let row=-pad;row<h+pad;row++){
    for(let col=-pad;col<w+pad;col++){
      const py=Math.max(0,Math.min(h-1,row))
      const px=Math.max(0,Math.min(w-1,col))
      const to=4*((y+row)*stride+x+col), from=4*(py*w+px)
      let delta=0
      for(let channel=0;channel<4;channel++){
        assert.equal(src.data[from+channel],atlas.data[to+channel])
        if(channel<3)delta=Math.max(delta,Math.abs(src.data[from+channel]-closed.data[from+channel]))
      }
      compared++
      if(row===py&&col===px&&delta>=8){
        mask.data.fill(255,to,to+4)
        changed++
        bounds[0]=Math.min(bounds[0],px)
        bounds[1]=Math.min(bounds[1],py)
        bounds[2]=Math.max(bounds[2],px+1)
        bounds[3]=Math.max(bounds[3],py+1)
      }
    }
  }
  const stats=t.checks[0].words
  assert.equal(stats[0],t.tick)
  assert.equal(stats[1],t.frame)
  assert.equal(stats[2],cache.metadata.rows[t.tick-1].count)
  assert.ok(changed>w*h*.04 && changed<w*h*.65,'empty or invalid camera match')
  items.push({tick:t.tick,index:i,state:t.digest,live:stats[2],
    centersPassingDepth:stats[5],estimatedQuadPixels:stats[12],
    changedPixels:changed,fraction:changed/(w*h),boundsPx:bounds,
    open:t.sha256,closed:controls.tiles[i].sha256})
}
await copy('falls-atlas.png','agent-atlas.png')
await copy('falls-atlas.json','atlas-manifest.json')
const visibility=PNG.sync.write(mask)
await writeFile(pathOf('falls-mask.png'),visibility)
result.atlas={metadata:'falls-atlas.json',metadataSha256,
  texture:'falls-atlas.png',textureSha256:book.metadata.sha256,
  mask:'falls-mask.png',maskSha256:await sha256(visibility),
  comparison:'Unlabelled open vs closed tiles. Any absolute RGB8 channel difference >= 8. Top-left exclusive-max bounds.',
  caller:'script.run through atlas.psy',guest:agent.cost,
  privateAsset:agent.asset.details.asset.distribute===false,
  frames:items,exactRgbaPixelsIncludingGutters:compared,
  staleMetadataRejected:true,staleMediaRejected:true,staleDocumentRejected:true}
console.log('atlas',compared,items.map(f=>f.changedPixels))
await writeFile(pathOf('qualification.json'),JSON.stringify(result,null,2)+'\n')
