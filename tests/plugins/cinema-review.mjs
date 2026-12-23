// Local, read-only review of any film manifest. Writes HTML beside the supplied review destination.
// Images and movies stay in the project. This is deliberately not an editor.
import {createHash,randomUUID} from 'node:crypto'
import fs from 'node:fs'
import path from 'node:path'
import {fileURLToPath} from 'node:url'
import assert from 'node:assert/strict'
import {reviewHtml} from './cinema-review-page.mjs'

const engine=path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..')
const digest=bytes=>createHash('sha256').update(bytes).digest('hex')
const read=file=>JSON.parse(fs.readFileSync(file,'utf8'))
const normal=value=>Number.isFinite(value)?Number(value.toPrecision(7)):null
const pad=i=>String(i).padStart(6,'0')
const validate=plan=>assert.match(plan,/^film_[0-9a-f]{64}$/)
function local(project,name){
  const file=path.resolve(project,name)
  if(!file.startsWith(project+path.sep)||file!==fs.realpathSync(file))
    throw Error('Expected a local project file')
  return file
}
function bytes(file,entry){
  const blob=fs.readFileSync(file)
  assert.equal(blob.length,entry.bytes,'Size mismatch '+entry.path)
  assert.equal(digest(blob),entry.sha256,'Checksum mismatch '+entry.path)
  return blob
}
function checkMedia(file,entry,chunk){
  // Movies may be several GiB. Verify each independently with a bounded buffer.
  const fd=fs.openSync(file,'r')
  try{
    assert.equal(fs.fstatSync(fd).size,entry.bytes)
    const h=createHash('sha256')
    const buf=Buffer.alloc(2**20)
    let offset=0
    for(;;){
      const n=fs.readSync(fd,buf,0,buf.length,null)
      if(!n)break
      const block=buf.subarray(0,n)
      h.update(block)
      if(chunk)chunk(block,offset)
      offset+=n
    }
    assert.equal(h.digest('hex'),entry.sha256,'Media checksum mismatch')
  }finally{fs.closeSync(fd)}
}
function readFrames(project,base,m){
  const rows=[]
  for(const i of m.settings.frames){
    assert(Number.isSafeInteger(i)&&i>=0&&i<72000)
    const name='frames/'+pad(i)+'.json'
    const item=m.receipts[i]
    assert.equal(item.path,name)
    const row=JSON.parse(bytes(local(project,base+name),item))
    assert.equal(row.plan,m.plan)
    assert.equal(row.frame,i)
    const views=row.sample.views
    const view=views.reduce((a,b)=>a.weight>b.weight?a:b)
    const camera=view.camera
    const focusOn=view.subjects?.find(v=>v.id===view.focusOn)
    const exposure=views.reduce((n,v)=>n+v.camera.exposure*v.weight,0)
    const b=row.reports.beauty
    const image='png/'+pad(i)+'.png'
    const png=row.files[image]
    if(m.settings.outputs.includes('png')){
      assert.equal(fs.statSync(local(project,base+image)).size,png.bytes)
    }
    const masks=[],targets=[]
    for(const camera of views){
      for(const s of camera.subjects||[]){
        const m=s.visibility
        const projection=v=>Array.isArray(v)&&v.every(Number.isFinite)?v.map(normal):undefined
        targets.push({id:s.id,shot:camera.shot,entity:s.entity,weight:normal(camera.weight),
          status:s.status,anchor:projection(s.anchor),bounds:projection(s.bounds),
          safe:projection(camera.safe),visible:m?.mask?projection(s.visibleBounds):undefined,
          margin:normal(s.composition?.minimumSafeMargin),velocity:projection(s.motionPxPerSecond)})
        if(!m?.mask)continue
        assert.match(m.mask,/^masks\/\d{6}-\d{2}-\d{2}\.png$/)
        assert.equal(m.mask.slice(6,12),pad(i))
        bytes(local(project,base+m.mask),row.files[m.mask])
        masks.push({id:s.id,shot:camera.shot,entity:s.entity,weight:normal(camera.weight),
          file:m.mask,status:m.status,visible:normal(m.visibleFraction),blocker:m.occluders?.[0]?.id})
      }
    }
    rows.push({
      masks:masks.length?masks:undefined,targets:targets.length?targets:undefined,
      i,timecode:row.timecode,shot:views.map(v=>v.shot).join(' / '),cut:views.some(v=>v.cut),
      tick:normal(camera.takeTick),lens:normal(camera.focalMm),focus:normal(camera.focusMeters),
      aperture:normal(camera.aperture),shutter:normal(camera.shutter),exposure:normal(exposure),
      peak:normal(b.linear?.peak),clipped:normal(b.clippedFraction),light:normal(b.linear?.mean*exposure),
      gi:normal(b.irradiance?.resolved?.mean),probes:b.irradiance?.resolved?.valid,
      follow:view.focusOn||view.lookAt||view.follow,error:normal(focusOn?.focusErrorMeters),
      start:row.sample.samples[0],end:row.sample.samples[1]
    })
  }
  assert.equal(rows.length,m.frames)
  return rows
}
function readSound(project,base,m,rows){
  if(!m.files['mix.wav'])return null
  const entry=m.files['mix.wav'],sound=m.audio.master
  assert.equal(entry.bytes,44+sound.samples*4)
  assert.equal(rows.at(-1).end-rows[0].start,sound.samples)
  let index=0
  const ledger=JSON.parse(bytes(local(project,base+'mix.json'),m.files['mix.json']))
  const origin=rows[0].start
  assert.equal(ledger.origin,origin)
  assert.equal(ledger.samples,sound.samples)
  assert.deepEqual(ledger.mix.master,sound)
  const cues=[]
  let previous=-1,cursor=0,preRoll=0
  for(const trigger of ledger.events){
    const sample=trigger.sample
    assert(Number.isSafeInteger(sample)&&sample>=0&&sample>=previous&&sample<origin+ledger.samples)
    previous=sample
    if(sample<origin){preRoll++;continue}
    while(sample>=rows[cursor].end)cursor++
    assert(sample>=rows[cursor].start)
    cues.push({index:cursor,sample,id:trigger.id,cue:trigger.cue,tick:trigger.tick,
      actor:trigger.actor,caption:trigger.caption?.slice(0,240)})
  }
  for(const row of rows){row.left=0;row.right=0}

  checkMedia(local(project,base+'mix.wav'),entry,(block,offset)=>{
    assert.equal(block.length%4,0)
    for(let j=offset?0:44;j<block.length;j+=4){
      const i=(offset+j-44)/4+rows[0].start
      while(i>=rows[index].end)index++
      const row=rows[index]
      row.left=Math.max(row.left,Math.abs(block.readInt16LE(j)))
      row.right=Math.max(row.right,Math.abs(block.readInt16LE(j+2)))
    }
  })
  for(const row of rows){
    row.left=normal(row.left/32768)
    row.right=normal(row.right/32768)
    row.audio=Math.max(row.left,row.right)
  }
  return {rate:sound.rate,samples:sound.samples,origin,cues,preRoll,peak:normal(sound.peak),clipped:sound.clipped}
}
export function buildReview({project,plan,proof,output}){
  validate(plan)
  project=fs.realpathSync(project)
  output=path.resolve(output||path.join(engine,'target','cinema-review',plan,'index.html'))
  if(!output.endsWith('.html'))throw Error('Choose an HTML output path')
  const here=path.dirname(output)
  const url=file=>path.relative(here,file).split(path.sep).map(encodeURIComponent).join('/')
  const base='.engine/films/'+plan+'/'
  const manifest=local(project,base+'manifest.json')
  const m=read(manifest)
  assert.equal(m.plan,plan)
  const root=(url(path.dirname(manifest))||'.')+'/'
  const rows=readFrames(project,base,m)
  const indices=new Map(rows.map((row,index)=>[row.i,index]))
  const markers=[]
  const sequence=read(local(project,base+'plan.json')).sequence
  for(const mark of sequence.markers||[]){
    if(indices.has(mark.frame)&&typeof mark.label==='string')
      markers.push({index:indices.get(mark.frame),label:mark.label})
  }
  const sound=readSound(project,base,m,rows)
  const movies=[]
  for(const name of fs.readdirSync(path.dirname(manifest)).sort()){
    if(!/^delivery(-\d+x\d+)?\.(mp4|webm)\.json$/.test(name))continue
    const receipt=local(project,base+name)
    const movie=read(receipt)
    assert(movie.verified&&movie.plan===m.plan&&movie.decoded===m.frames)
    assert.equal(movie.media.path,name.slice(0,-5))
    checkMedia(local(project,base+movie.media.path),movie.media)
    movies.push({file:movie.media.path,width:movie.width,height:movie.height,format:movie.format,
      codec:movie.video,duration:movie.seconds,bytes:movie.media.bytes,decoded:movie.decoded,
      maxError:normal(movie.maxGridError8),offset:movie.waveform?.peakOffsetSamples})
  }
  movies.sort((a,b)=>b.width-a.width)
  const gallery=[],checks=[],related=[]
  const add=(name,rel)=>{
    if(!rel)return
    assert.match(rel,/^\.engine\/films\/film_[0-9a-f]{64}\/(contact|inspections\/ev_[0-9a-f]+)\.png$/)
    const src=url(local(project,rel))
    if(!gallery.some(v=>v.src===src))gallery.push({name,src})
  }
  if(m.files['contact.png'])add('Contact sheet',base+'contact.png')
  if(proof){
    const r=typeof proof==='string'?read(proof):proof
    assert.equal(r.master.plan,m.plan)
    assert.equal(r.master.take,m.take)
    assert.equal(r.master.states,m.stateHash)
    checks.push(['Files verified',r.master.checked],['Replay ends in state',r.master.device.finalState],
      ['Integrated samples',r.master.work?.samples],['Scheduled cue drift',r.master.audio?.scheduledDriftSamples,' samples'])
    if(r.master.headless)checks.push(['Headless states compared',r.master.headless.compared],['Replay mismatches',r.master.headless.differences])
    if(r.seekAudio)checks.push(['Compared PCM components',r.seekAudio.components],['Largest PCM difference',r.seekAudio.largest,' codes'])
    if(r.repair)checks.push(['Complete frames reused',r.repair.reusedFrames])
    if(r.comparisons?.length)checks.push(['Isolated frames matched',r.comparisons.filter(v=>v.match).length,' / '+r.comparisons.length])
    if(r.review?.pairedMasks)checks.push(['Visibility masks checked',r.review.pairedMasks])
    if(r.review?.frames)checks.push(['Two-subject frames',r.review.frames])
    for(const [title,id,tag] of [['Two-subject framing',r.review?.framingPlan,'framing'],['Obstruction test',r.review?.obstructionPlan,'obstruction']]){
      if(!id)continue
      validate(id)
      if(id===m.plan)continue
      const alternate=read(local(project,'.engine/films/'+id+'/manifest.json'))
      assert.equal(alternate.take,m.take)
      assert.equal(alternate.stateHash,m.stateHash)
      assert.equal(alternate.mode,'preview')
      const page=buildReview({project,plan:id,output:output.slice(0,-5)+'-'+tag+'.html'})
      related.push({title,url:url(page.output),frames:page.frames})
    }
    add('Preview and master',r.master.paired?.path)
    add('Render passes',r.master.passes?.path)
    add('Focus transition',r.master.focus?.path)
    add('Largest light change in each shot',r.master.changes?.path)
    for(const item of r.comparisons||[])add('Isolated frame '+pad(item.frame),item.sheet)
  }
  const s=m.settings
  assert(s.passes.every(key=>/^[A-Za-z][A-Za-z0-9_]*$/.test(key)))
  const data={title:m.film||'Film review',root,plan,build:m.build,take:m.take,mode:m.mode,preset:s.preset,
    width:s.width,height:s.height,fps:m.fps,samples:s.temporal*s.spatial,rays:s.rays,shadows:s.shadows,
    png:s.outputs.includes('png'),exr:s.outputs.includes('exr'),passes:s.passes,
    files:['credits.txt','states.json','review.json','mix.json','mix.wav'].filter(key=>m.files[key]),
    ticks:m.ticks,movies,sound,gallery,markers,related,rows,checks:checks.filter(row=>Number.isFinite(row[1]))}
  fs.mkdirSync(here,{recursive:true,mode:0o700})
  const work=output+'.'+randomUUID()+'.tmp'
  fs.writeFileSync(work,reviewHtml(data),{mode:0o600,flag:'wx'})
  fs.renameSync(work,output)
  return {plan,output,bytes:fs.statSync(output).size,frames:rows.length,movies:movies.length,sheets:gallery.length,cues:sound?.cues.length,preRoll:sound?.preRoll,related}
}
if(path.resolve(process.argv[1]||'')===fileURLToPath(import.meta.url)){
  const [project,plan,output,proof]=process.argv.slice(2)
  if(!project||!plan)throw Error('Use node tests/plugins/cinema-review.mjs PROJECT PLAN [OUTPUT.html [PROOF.json]]')
  console.log(JSON.stringify(buildReview({project,plan,output,proof})))
}
