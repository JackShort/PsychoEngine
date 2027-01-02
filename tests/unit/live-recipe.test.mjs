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

test('each save of the recipe asks the game for the newest state once',async t=>{
  const root=await project(t),end=new AbortController(),told=[]
  // The watch keeps no program alive, and here is nothing else that does.
  const alive=setInterval(()=>{},1000)
  t.after(()=>clearInterval(alive))
  assert.equal(await recipeStamp(root),'')
  await fs.mkdir(path.join(root,'recipes'))
  const recipe=path.join(root,'recipes/main.scene.venom')
  await fs.writeFile(recipe,'one')
  let shows=0
  const saved=()=>new Promise(resolve=>{wake=resolve})
  let wake=()=>{}
  const watching=watchRecipe({root,signal:end.signal,every:5,
    runPe:async op=>{assert.equal(op,'workspace.status');return {notices:[]}},
    show:async()=>({ok:true,revision:'r'+ ++shows}),tell:news=>{told.push(news);wake()}})
  await new Promise(r=>setTimeout(r,40))
  assert.equal(shows,0)
  for(const text of ['one and two','one, two and three']){const shown=saved();await fs.writeFile(recipe,text);await shown}
  // What the engine writes beside it is no save of the recipe.
  await fs.writeFile(path.join(root,'recipes/main.built.json'),'{}')
  await new Promise(r=>setTimeout(r,40))
  end.abort()
  await watching
  assert.deepEqual(told.map(n=>n.revision),['r1','r2'])
})

test('a mistake is told with its line, and the game stays as it is',async()=>{
  const told=[]
  await showSaved({runPe:async()=>({notices:[{code:'scene_not_built',message:'Line 4: no such model'}]}),
    show:()=>assert.fail('the game must not change'),tell:news=>told.push(news)})
  assert.deepEqual(told,[{error:'Line 4: no such model'}])
  await showSaved({runPe:async()=>{throw Error('the engine is gone')},show:()=>assert.fail(),tell:news=>told.push(news)})
  assert.equal(told[1].error,'the engine is gone')
})
