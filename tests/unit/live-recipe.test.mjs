// A saved recipe shows in the running game, and a mistake in it is told and leaves the game alone.
import {test} from 'node:test'
import assert from 'node:assert/strict'
import fs from 'node:fs/promises'
import os from 'node:os'
import path from 'node:path'
import {recipeStamp,showSaved,watchRecipe} from '../../tools/live/recipe.mjs'

const project=async t=>{
  const root=await fs.mkdtemp(path.join(os.tmpdir(),'live-recipe-'))
  t.after(()=>fs.rm(root,{recursive:true,force:true}))
  return root
}

/** Writes a file in one step, so that a look in between never finds half of it. */
const save=async(root,name,text)=>{
  await fs.writeFile(path.join(root,'half'),text)
  await fs.rename(path.join(root,'half'),path.join(root,name))
}
const until=async done=>{for(let i=0;i<1000&&!done();i++)await new Promise(r=>setTimeout(r,10))}

test('each save of the recipe asks the game for the newest state once',async t=>{
  const root=await project(t),end=new AbortController(),told=[]
  // The watch keeps no program alive, and here is nothing else that does.
  const alive=setInterval(()=>{},1000)
  t.after(()=>clearInterval(alive))
  assert.equal(await recipeStamp(root),'')
  await fs.mkdir(path.join(root,'recipes'))
  const recipe='recipes/main.scene.venom'
  await save(root,recipe,'one')
  let shows=0
  const saved=()=>new Promise(resolve=>{wake=resolve})
  let wake=()=>{}
  const watching=watchRecipe({root,signal:end.signal,every:5,
    runPe:async op=>{assert.equal(op,'workspace.status');return {notices:[]}},
    show:async()=>({ok:true,revision:'r'+ ++shows}),tell:news=>{told.push(news);wake()}})
  await new Promise(r=>setTimeout(r,40))
  assert.equal(shows,0)
  for(const text of ['one and two','one, two and three']){const shown=saved();await save(root,recipe,text);await shown}
  // The program has more files than that of the scene, also in folders.
  await fs.mkdir(path.join(root,'recipes/town'))
  for(const name of ['recipes/sounds.venom','recipes/town/houses.venom']){const shown=saved();await save(root,name,'pub fn a() {}');await shown}
  // What the engine writes beside it is no save of the recipe.
  await fs.writeFile(path.join(root,'recipes/main.built.json'),'{}')
  await new Promise(r=>setTimeout(r,40))
  end.abort()
  await watching
  assert.deepEqual(told.map(n=>n.revision),['r1','r2','r3','r4'])
})

test('a mistake is told with its line, and the game stays as it is',async()=>{
  const told=[]
  await showSaved({runPe:async()=>({notices:[{code:'scene_not_built',message:'Line 4: no such model'}]}),
    show:()=>assert.fail('the game must not change'),tell:news=>told.push(news)})
  assert.deepEqual(told,[{error:'Line 4: no such model'}])
  await showSaved({runPe:async()=>{throw Error('the engine is gone')},show:()=>assert.fail(),tell:news=>told.push(news)})
  assert.equal(told[1].error,'the engine is gone')
})

test('what the engine built anew is told once, also if it happened before Studio opened',async t=>{
  const root=await project(t),end=new AbortController(),told=[],anew={code:'scene_built_anew',message:'lamp is as the code says',event:7}
  const alive=setInterval(()=>{},1000)
  t.after(()=>clearInterval(alive))
  await fs.mkdir(path.join(root,'recipes'))
  await save(root,'recipes/main.scene.venom','one')
  let notices=[anew]
  const watching=watchRecipe({root,signal:end.signal,every:5,runPe:async()=>({notices}),show:async()=>null,tell:news=>told.push(news)})
  await until(()=>told.length)
  notices=[anew,{code:'scene_not_built',message:'Line 2'}]
  // The watch begins after it has told that.
  await new Promise(r=>setTimeout(r,40))
  await save(root,'recipes/main.scene.venom','one and two')
  await until(()=>told.length>1)
  end.abort()
  await watching
  assert.deepEqual(told,[{notice:'lamp is as the code says',event:7},{error:'Line 2'}])
})
