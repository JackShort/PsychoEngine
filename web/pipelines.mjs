// Compile the renderer's startup pipelines together. Created one at a time,
// they compile in sequence whenever the system's shader cache cannot help.
// The renderer builds twice: the first pass starts every compilation, and the
// second receives the results in the same order. A pipeline that failed is
// created the ordinary way, so its error reaches the renderer as before.
export function pipelineBatch(proto=globalThis.GPUDevice?.prototype){
  const calls=['createRenderPipeline','createComputePipeline']
  if(!calls.every(call=>proto?.[call+'Async']))return
  const own=calls.map(call=>proto[call]),jobs=[],waiting=new Set()
  const install=make=>calls.forEach((call,i)=>{proto[call]=make(call,own[i])})
  const finish=()=>install((call,create)=>create)
  let done=[]
  return {
    collect(){
      install(call=>function(desc){
        const job={label:desc.label}
        waiting.add(job)
        jobs.push(this[call+'Async'](desc).then(pipeline=>({call,label:desc.label,pipeline}),()=>null)
          .finally(()=>waiting.delete(job)))
        return {}
      })
    },
    async compile(){finish();done=await Promise.all(jobs)},
    replay(){
      let next=0
      install((call,create)=>function(desc){
        const job=done[next++]
        return job?.call===call&&job.label===desc.label?job.pipeline:create.call(this,desc)
      })
    },
    finish,
    // How many are compiled, of how many, and the names of the others.
    progress:()=>({ready:jobs.length-waiting.size,total:jobs.length,waiting:[...waiting].map(job=>job.label)}),
    again:()=>pipelineBatch(proto)
  }
}

// Compile what the game draws without so far, one pipeline or group at a time,
// while it runs. `current` tells whether this renderer is still in use. `turn`
// runs a step once no other call holds the renderer. Preparing a level and live
// edits hold it while they wait, and a step in between would throw.
export async function compileLater(renderer,current,turn=step=>step()){
  let kind,batch,compiled
  const generation=renderer.surfaceGeneration
  const step=()=>{
    // The renderer survives scene swaps. Its new painter needs a fresh
    // collection pass even if it requests the same surface kind.
    if(!current()||renderer.surfaceGeneration!==generation)return false
    if(batch)try{batch.replay();renderer.admitPipeline(kind)}finally{batch.finish()}
    kind=renderer.laterPipeline();batch=pipelineBatch()
    if(kind===undefined)return false
    // Without asynchronous pipelines the next frame waits for this one.
    if(!batch){renderer.admitPipeline(kind);return false}
    let asyncWork
    try{batch.collect();asyncWork=renderer.createPipeline(kind)}finally{batch.finish()}
    compiled=asyncWork?Promise.all([batch.compile(),asyncWork]):batch.compile()
    return true
  }
  while(await turn(step))await compiled
}
