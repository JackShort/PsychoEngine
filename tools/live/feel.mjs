// All timestamps originate in the development browser. We never infer physical
// display or speaker latency. A missing pixel readback is distinct from zero.
const subtract=(a,b)=>a.map((x,i)=>x-b[i])
const derivative=(a,b)=>subtract(a,b).map(x=>x*60)
const length=v=>Math.hypot(...v)
function compact(row,origin){
  if(!row)return null
  const {frame,tick,at,input,speed,clip,position,velocity}=row
  return {frame,tick,at,input,speed,clip,position,velocity,elapsedMs:origin==null?null:at-origin}
}
function image(row,origin){
  if(!row)return null
  return {frame:row.frame,gpuFrame:row.gpuFrame,tick:row.tick,sampleTicks:row.sampleTicks,
    alpha:row.alpha,pose:row.pose,visibility:row.visibility,internal:row.depthSize,
    output:[row.width,row.height],camera:row.camera,submittedMs:row.workerMs,
    opportunityMs:row.renderOpportunity,presentedByMs:row.presentedBy,
    latencyUpperMs:origin==null?null:row.presentedBy-origin}
}
export function feel(history,args){
  const {entity,keyCode:key,axis,after=0,limit=64,start=0}=args
  const epsilon=args.epsilon??.01
  if(!(epsilon>0&&epsilon<=10000))throw Error('epsilon is a positive speed threshold in metres per second')
  const all=history.frames.filter(f=>f.frame>after)
  const run=all.at(-1)?.run
  const frames=all.filter(f=>f.run===run&&(f.pose||f.ticks?.length))
  const down=history.inputs.find(e=>e.kind==='keydown'&&(!key||e.key===key)&&(e.before??0)>=after&&e.arrival>=(frames[0]?.workerMs??0)-350)
  const up=down&&history.inputs.find(e=>e.kind==='keyup'&&e.key===down.key&&e.serial>down.serial)
  const rows=[],transitions=[],audio=[]
  let previous,discontinuities=0,baseline
  for(const f of frames){
    for(const e of f.events||[])if(e.kind==='audio')audio.push({frame:f.frame,tick:e.tick,source:'game cue',detail:e.detail})
    for(const t of f.ticks||[]){
      if(t.initial&&previous?.tick===t.tick)continue
      const v=t.actor
      if(!v){previous=null;discontinuities++;continue}
      const pos=v.translation
      const adjacent=previous?.tick===t.tick-1
      if(previous&&!adjacent)discontinuities++
      const velocity=adjacent?derivative(pos,previous.position):null
      const speed=velocity?length(velocity):null
      const acceleration=adjacent&&previous.velocity?derivative(velocity,previous.velocity):null
      const eye=t.camera?.eye,target=t.camera?.target
      const change=previous&&previous.clip!==v.clip
      if(change)transitions.push({tick:t.tick,frame:f.frame,from:previous.clip,to:v.clip,transition:v.animation?.transition??null})
      const sample={tick:t.tick,at:t.at,frame:f.frame,input:t.input,inputCursor:f.inputCursor,initial:t.initial,
        position:pos,velocity,bodyVelocity:v.bodyVelocity,speed,acceleration,braking:acceleration?Math.max(0,previous.speed-speed)*60:null,
        clip:v.clip,rotation:v.rotation,seconds:v.seconds,transition:v.animation?.transition,eye,target,
        cameraOffset:target?subtract(target,pos):null}
      if(t.initial){baseline??=sample;previous=sample;continue}
      rows.push(sample);previous=sample
    }
  }
  const on=r=>axis?Math.abs(r.input?.[axis]??0)>1e-5:true
  const startRow=rows.find(r=>on(r)&&(!down||r.inputCursor>=down.serial&&r.at>=down.arrival))
  const stopRow=rows.find(r=>r.tick>startRow?.tick&&(!axis||!on(r))&&(!up||r.inputCursor>=up.serial&&r.at>=up.arrival)&&(up||axis))
  const head=rows.find(r=>r.tick===startRow?.tick-1)||baseline
  const movement=rows.find(r=>r.tick>=startRow?.tick&&r.speed>epsilon)
  const rest=rows.find(r=>r.tick>=stopRow?.tick&&r.speed!=null&&r.speed<=epsilon)
  const camera=rows.find(r=>r.tick>=movement?.tick&&head?.eye&&r.eye&&
    (length(subtract(r.eye,head.eye))>epsilon/60||length(subtract(r.target,head.target))>epsilon/60))
  const shown=frames.filter(f=>f.presentedBy&&!f.superseded&&f.visibility?.pixels>0&&f.pose?.visible)
  const displaced=(f,o)=>f.pose&&o&&length(subtract(f.pose.translation,o.position))>epsilon/60
  const first=shown.find(f=>f.tick>=movement?.tick&&displaced(f,head))
  const stopped=shown.find(f=>f.tick>=rest?.tick&&!displaced(f,rest))
  const obscured=frames.filter(f=>f.visibility?.obstructed)
  const firstBlock=obscured[0],miss=frames.filter(f=>!f.visibility)
  const saved=frames.filter(f=>f.visibility)
  const missing=[]
  if(!frames.length)missing.push('Subscribe with motion true before driving the subject.')
  if(!saved.length)missing.push('Coverage not available. Subscribe with coverage true on a build with GPU survey support.')
  if(!rows.length)missing.push('No committed ticks for this entity in the current run window.')
  if(key&&!down)missing.push('No matching browser key press in this interval.')
  if(!axis)missing.push('Select an axis to distinguish simulation acceptance from a coincident input.')
  if(!movement)missing.push('No movement above threshold after the selected input.')
  if(!rest)missing.push('No measured rest after release.')
  if(!camera)missing.push('No camera motion relative to the baseline in the measured interval.')
  const last=frames.at(-1)
  const startMs=down?.arrival,stopMs=up?.arrival
  const motionRows=args.raw?rows.slice(start,start+limit):[]
  const frameRows=args.raw?frames.slice(start,start+limit).map(f=>({frame:f.frame,gpuFrame:f.gpuFrame,tick:f.tick,sampleTicks:f.sampleTicks,
      alpha:f.alpha,observedInput:f.inputCursor,submittedMs:f.workerMs,presentedByMs:f.presentedBy,superseded:f.superseded,position:f.pose?.translation,
      status:f.visibility?'measured':f.surveyUnavailable||'pending or missing',visibility:f.visibility})):undefined
  return {entity,key,axis,run,after,gap:after>0&&history.oldest>after+1,discontinuities,
    frame:last?.frame,tick:last?.tick,coverage:{tested:saved.length,visible:shown.length,occluded:obscured.length,
      coveredButSuperseded:saved.filter(f=>f.superseded&&f.visibility.pixels>0).length,missing:miss.length,
      dropped:last?.droppedSurveys,firstObstruction:image(firstBlock,startMs),firstMotion:image(first,startMs),firstRest:image(stopped,stopMs)},
    input:{press:down??null,release:up??null,accepted:compact(startRow,startMs),released:compact(stopRow,stopMs)},
    simulation:{movement:compact(movement,startMs),rest:compact(rest,stopMs),camera:compact(camera,startMs),
      cameraLagTicks:camera&&movement?camera.tick-movement.tick:null,peakSpeed:max(rows,'speed'),maxBraking:max(rows,'braking'),
      maxAcceleration:max(rows.map(r=>({tick:r.tick,a:r.acceleration?length(r.acceleration):null})),'a')},
    transitions:transitions.slice(0,96),audio:audio.slice(0,96),totalTransitions:transitions.length,totalCues:audio.length,
    unavailable:missing,rows:motionRows,frameRows,total:rows.length,totalFrames:frames.length,
    next:args.raw&&Math.max(frames.length,rows.length)>start+limit?start+limit:null,
    measurement:{simulation:'Committed pose differences at 60 Hz. Acceleration and braking in m/s².',
      restThresholdMetresPerSecond:epsilon,coverage:'Internal-resolution ID/depth pass on submitted scene geometry and alpha tests, before effects and UI. Obstruction tests the projected actor origin.',
      presentation:'First observed browser frame opportunity, upper bound from the following requestAnimationFrame. Physical scanout unavailable.',
      audio:'Simulation cue events. Inspect runtime.query audio for Web Audio scheduling. Speaker latency unavailable.'}}
}
function max(rows,key){
  let best
  for(const r of rows)if(Number.isFinite(r[key])&&(!best||r[key]>best.value))best={tick:r.tick,value:r[key]}
  return best??null
}
