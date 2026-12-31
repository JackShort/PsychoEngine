import assert from 'node:assert/strict'
import {EventEmitter} from 'node:events'
import {test} from 'node:test'
import {openingLists,recordOpening} from '../runtime/opening.mjs'

const files={
  'world.json':{startup:true},'scenery/a.mesh':{brotli:{only:1}},'scenery/big.mesh':{brotli:{only:1,piece:10}},
  'levels/two/scenery/b.mesh':{},'materials/3-512.mat':{},'materials/4-256.mat':{},
  // None of these belongs to the picture that the loader of the game waits for
  'materials/3-2048.mat':{},'materials/3-2048-1.mat':{},'audio/song.wav':{},'loading/face.ttf':{},
}
const manifest={files:Object.fromEntries(Object.entries(files).map(([name,file])=>[name,{path:'app-1/'+name,...file}]))}

test('the first picture and the first seconds of play have a list each, in the order of the requests',()=>{
  const asked=['/','/app-1/world.json','/app-1/loading/face.ttf','/app-1/audio/song.wav','/app-1/materials/3-512.mat','/app-1/scenery/big.mesh.br.0',
    '/app-1/scenery/a.mesh.br','/app-1/materials/3-2048.mat','/app-1/materials/3-2048-1.mat','/app-1/levels/two/scenery/b.mesh','/app-1/materials/4-256.mat','/app-1/materials/3-512.mat']
  assert.deepEqual(openingLists(asked,9,manifest),{view:['materials/3-512.mat','scenery/a.mesh'],later:['levels/two/scenery/b.mesh','materials/4-256.mat']})
})

test('the first picture ends when nothing is asked for any more',async()=>{
  const page=new EventEmitter(),ask=path=>page.emit('request',{url:()=>'http://127.0.0.1/app-1/'+path})
  const record=recordOpening(page,manifest)
  ask('materials/3-512.mat')
  const menu=record.menu(1000,30)
  setTimeout(()=>{ask('scenery/a.mesh.br');page.emit('requestfinished');page.emit('requestfinished')},50)
  await menu
  ask('materials/4-256.mat')
  assert.deepEqual(record.lists(),{view:['materials/3-512.mat','scenery/a.mesh'],later:['materials/4-256.mat']})
})
