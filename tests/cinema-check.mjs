// Independent acceptance checks for the public Under the Arch scripts.
// Keep judgments about a particular composition out of the renderer.
import fs from 'node:fs'
import path from 'node:path'
import {createRequire} from 'node:module'
import assert from 'node:assert/strict'

const require=createRequire(import.meta.url)
const {PNG}=require(process.env.NODE_LIB?path.join(process.env.NODE_LIB,'pngjs'):'pngjs')

function artifactRows(call,id){
  const doc=call('artifact.read',{id}).data
  if(doc.pages){
    const rows=[]
    for(const page of doc.pages){
      assert.equal(rows.length,page.offset)
      const block=artifactRows(call,page.artifact)
      assert.equal(block.length,page.count)
      rows.push(...block)
    }
    assert.equal(rows.length,doc.count)
    return rows
  }
  return doc.rows
}

function matte(root,subject){
  const v=subject.visibility
  const {data,width,height}=PNG.sync.read(fs.readFileSync(path.join(root,v.mask)))
  assert.deepEqual([width,height],[640,360])
  let numerator=0,denominator=0
  let left=width,top=height,right=0,bottom=0
  const isolated=[width,height,0,0]
  for(let y=0,offset=0;y<height;y++){
    for(let x=0;x<width;x++,offset+=4){
      if(!data[offset]){
        if(data[offset+1])throw Error('visible pixel outside isolated silhouette')
        continue
      }
      denominator++
      isolated[0]=Math.min(isolated[0],x)
      isolated[1]=Math.min(isolated[1],y)
      isolated[2]=Math.max(isolated[2],x+1)
      isolated[3]=Math.max(isolated[3],y+1)
      if(!data[offset+1])continue
      numerator++
      left=Math.min(left,x)
      top=Math.min(top,y)
      right=Math.max(right,x+1)
      bottom=Math.max(bottom,y+1)
    }
  }
  assert.equal(denominator,v.isolatedPixels)
  assert.equal(numerator,v.visiblePixels)
  assert.equal(denominator-numerator,v.occluders.reduce((n,x)=>n+x.pixels,0))
  assert.equal(v.visibleFraction,denominator?numerator/denominator:null)
  assert.deepEqual(subject.visibleBoundsPx,numerator?[left,top,right,bottom]:null)
  return {isolated,visible:subject.visibleBoundsPx}
}

function minimumMargin([l,t,r,b]){
  return Math.min(l/640,t/360,1-r/640,1-b/360)
}

export function reviewCheck({call,project,arch,sheet,review}){
  assert.equal(arch.valid.take,sheet.take)
  assert.equal(arch.valid.take,review.take)
  assert.equal(review.stateHash,sheet.stateHash)
  assert.notEqual(arch.source.revision,review.revision)
  assert.equal(review.queuedMasters,0)
  assert.equal(arch.valid.ticks,1440)
  assert.equal(arch.valid.samples,1152000)
  assert.equal(arch.rider.focusErrorMeters,0)
  assert.equal(arch.rider.entity,'oak_riders-06')
  const repeated=artifactRows(call,sheet.repeats)
  assert.deepEqual(repeated.map(r=>r.frame),[364,143,364])
  assert.deepEqual(repeated[0],repeated[2])
  const selected=artifactRows(call,sheet.measurements)
  const expected=[143,144,335,336,364,479,480,575]
  assert.deepEqual(sheet.tiles.map(t=>t.frame),expected)
  const film=id=>path.join(project,'.engine/films',id)
  const json=(plan,file)=>JSON.parse(fs.readFileSync(path.join(film(plan),file),'utf8'))
  for(const [i,frame] of expected.entries()){
    const row=selected[i],tile=sheet.tiles[i]
    const code=[0,0,Math.floor(frame/24),frame%24].map(n=>String(n).padStart(2,'0')).join(':')
    assert.equal(row.frame,frame)
    assert.equal(row.time.timecode,code)
    assert.equal(tile.timecode,code)
    assert.deepEqual(row.samples,[frame*2000,frame*2000+2000])
    assert.equal(row.take,arch.valid.take)
    assert.equal(json(sheet.plan,tile.measurements).sample.views[0].state,row.views[0].state)
    assert(fs.existsSync(path.join(film(sheet.plan),tile.image)))
  }
  const rows=artifactRows(call,review.rail.measurements)
  const possible=artifactRows(call,review.feasible)
  const limited=artifactRows(call,review.infeasible)
  assert.deepEqual([rows.length,possible.length,limited.length],[192,192,192])
  let margin=1,isolatedMargin=1,visibleMargin=1,leastVisible=1
  for(let i=0;i<rows.length;i++){
    const sample=rows[i],v=sample.views[0]
    assert.equal(sample.frame,i+144)
    assert.equal(v.shot,'rail')
    assert.equal(v.cut,i===0)
    assert.equal(v.trajectory.discontinuity,i===0)
    assert.deepEqual(v.subjects.map(s=>s.id),['oak-rider','oak-companion'])
    assert.equal(new Set(v.subjects.map(s=>s.entity)).size,2)
    const a=possible[i].views[0],b=limited[i].views[0]
    assert.deepEqual(a.camera,v.camera)
    assert.equal(v.state,a.state)
    assert.equal(v.state,b.state)
    assert.equal(v.camera.framing.feasible,true)
    assert.equal(b.camera.framing.feasible,false)
    assert(b.camera.framing.offsetMeters.every(n=>n===0))
    assert.equal(v.camera.focalMm,50)
    assert.equal(b.camera.focalMm,50)
    assert(b.subjects.some(s=>!s.composition?.insideSafe))
    for(const [j,s] of v.subjects.entries()){
      assert.deepEqual(s.worldAnchor,b.subjects[j].worldAnchor)
      assert.deepEqual(s.rotation,b.subjects[j].rotation)
      assert.equal(s.composition.insideSafe,true)
      assert.equal(s.motionPxPerSecond===null,i===0)
      margin=Math.min(margin,minimumMargin(s.boundsPx))
      const mask=matte(film(review.rail.preview),s)
      assert(mask.visible)
      visibleMargin=Math.min(visibleMargin,minimumMargin(mask.visible))
      isolatedMargin=Math.min(isolatedMargin,minimumMargin(mask.isolated))
      leastVisible=Math.min(leastVisible,s.visibility.visibleFraction)
    }
  }
  assert(margin>=.05-1e-8&&visibleMargin>=.05&&isolatedMargin>=.05)
  const tracking=['oak-rider','oak-companion'].map((subject,column)=>{
    const scan=call('film.metrics',{plan:review.rail.preview,subject,shot:'rail',
      fields:['visibleFraction','absoluteFocusErrorMeters','minimumSafeMargin'],
      test:{field:'visibleFraction',op:'lt',value:.5},limit:0})
    assert.equal(scan.committed,192)
    assert.equal(scan.summary.visibleFraction.samples,192)
    const samples=rows.map(row=>row.views[0].subjects[column].visibility)
    const expected=samples.reduce((v,s)=>v.visibleFraction<=s.visibleFraction?v:s)
    const index=samples.indexOf(expected)
    assert.equal(scan.summary.visibleFraction.min.frame,rows[index].frame)
    assert.equal(scan.summary.visibleFraction.min.value,expected.visibleFraction)
    assert.equal(scan.matches.count,samples.filter(s=>s.visibleFraction<.5).length)
    assert(scan.summary.minimumSafeMargin.min.value>=-1e-8)
    return {subject,summary:scan.summary,belowHalf:scan.matches,dominantAtMinimum:expected.occluders[0]??null}
  })
  const blocker='tree_8'
  const obstruction=artifactRows(call,review.obstruction.measurements)
  const occluders=[]
  for(const row of obstruction){
    const v=row.views[0],s=v.subjects[0]
    matte(film(review.obstruction.preview),s)
    assert.equal(v.clearance.collision,false)
    const pixels=s.visibility.occluders.find(o=>o.id===blocker)?.pixels||0
    const dominant=s.visibility.occluders[0]?.id
    assert.equal(s.sightLine.blocker,dominant)
    occluders.push({frame:row.frame,dominant,pixels})
  }
  const frames=occluders.filter(o=>o.pixels>0).map(o=>o.frame)
  const dominant=occluders.filter(o=>o.dominant===blocker).map(o=>o.frame)
  const matching=review.obstruction.intervals.filter(r=>r.occluder===blocker)
  assert.equal(matching.length,1)
  const [start,end]=matching[0].range
  assert.deepEqual(frames,Array.from({length:end-start},(_,i)=>i+start))
  assert(dominant.length>0&&dominant.length<=frames.length)
  const hit=review.cameraCollision
  assert.equal(hit.blocker,'arch')
  assert(hit.collision&&hit.nearPlane.penetrating)
  assert(hit.contact.frame>336&&hit.contact.frame<337)
  return {replay:arch.valid.take,states:review.stateHash,frames:rows.length,affected:review.affected,
    isolatedMargin,visibleMargin,margin,leastVisible,pairedMasks:2*rows.length+obstruction.length,
    collision:hit.contact.frame,cameraCollision:hit,blocker,obstruction:[start,end],dominant,occluders,
    obstructionIntervals:review.obstruction.intervals,
    tracking,framingPlan:review.rail.preview,obstructionPlan:review.obstruction.preview,
    repeated:repeated.map(r=>r.frame),tiles:expected,preview:sheet.plan,queuedMasters:review.queuedMasters}
}
