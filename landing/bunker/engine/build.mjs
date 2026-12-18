import {execFileSync} from 'node:child_process'
import {copyFileSync,existsSync,mkdirSync,readFileSync,readdirSync,renameSync,rmSync,writeFileSync,cpSync,statSync} from 'node:fs'
import {resolve,dirname} from 'node:path'
import {fileURLToPath} from 'node:url'
import {glyph} from '../glyphs.js'
import {createHash,randomUUID} from 'node:crypto'
import {brotliDecompressSync} from 'node:zlib'

const dir=dirname(fileURLToPath(import.meta.url)),root=resolve(dir,'../../..')
const out=resolve(root,'target/bunker'),transfer=resolve(out,'transport'),project=resolve(out,'spatial')
const read=name=>readFileSync(resolve(dir,name),'utf8')
const data=name=>JSON.parse(read(name))
const record=(name,row)=>writeFileSync(resolve(out,name),JSON.stringify(row,null,2))
const receipt=resolve(out,'spatial.json')
// The engine build ID can survive a runtime change. Version the files we
// actually serve, including the worker's entire relative import graph.
function versionTree(web,name){
 const folder=resolve(web,name),hash=createHash('sha256')
 const paths=readdirSync(folder,{recursive:true}).map(p=>p.replaceAll('\\','/')).sort()
 for(const path of paths){
   const file=resolve(folder,path)
   if(!statSync(file).isFile())continue
   hash.update(path).update('\0').update(createHash('sha256').update(readFileSync(file)).digest())
 }
 const versioned=name+'-'+hash.digest('hex').slice(0,20)
 renameSync(folder,resolve(web,versioned))
 return versioned
}
function writeHost(build,web,hosted=false){
 const player=hosted?versionTree(web,'player'):build
 const media=hosted?versionTree(web,'media'):'bunker'
 if(!existsSync(resolve(web,player,'app-'+build,'runtime.mjs')))throw Error('Export the WebGPU player first')
 const assets=hosted?resolve(web,'host'):web
 mkdirSync(assets,{recursive:true})
 const icons=resolve(root,'assets/favicons')
 for(const name of readdirSync(icons)){
   if(/\.(ico|png)$/.test(name))copyFileSync(resolve(icons,name),resolve(assets,name))
 }
 for(const file of ['landing.css','sequence.js','combustion.js'])copyFileSync(resolve(dir,file),resolve(assets,file))
 copyFileSync(resolve(root,'web/embed.mjs'),resolve(assets,'embed.mjs'))
 copyFileSync(resolve(dir,'../reveal-logo.js'),resolve(assets,'reveal-logo.js'))
 const host=hosted?versionTree(web,'host'):''
 const hostBase=host?'./'+host:'.'
 const links=readFileSync(resolve(icons,'head.html'),'utf8').trim().replaceAll('href="/','href="'+hostBase+'/')
 for(const [,href] of links.matchAll(/href="([^"]+)"/g)){
   if(!existsSync(resolve(web,href)))throw Error('Missing site icon: '+href)
 }
 writeFileSync(resolve(web,'index.html'),read('index.html').replaceAll('__BUILD__',build)
   .replaceAll('__PLAYER__',player).replaceAll('__MEDIA__',media).replaceAll('__HOST__',hostBase)
   .replace('__ICONS__',links)
   .replace('__LETTERING__',read('loading.js')).replace('__GLYPHS__',JSON.stringify(glyph)))
 return {host,player,media}
}
function writePage(build){
 const web=resolve(out,'live')
 const reveal=resolve(out,'reveal')
 const media=resolve(web,'bunker')
 mkdirSync(media,{recursive:true})
 // Package only finished, composited frames. The source maps and scene stay local.
 const still=(source,name,quality)=>{
   const file=resolve(media,name)
   if(existsSync(file)&&statSync(file).mtimeMs>=statSync(source).mtimeMs)return
   execFileSync('cwebp',['-quiet','-q',String(quality),source,'-o',file])
 }
 const masters=resolve(reveal,'rupture/masters')
 const {generation}=data(resolve(masters,'current.json'))
 copyFileSync(resolve(masters,generation,'sdr.mp4'),resolve(media,'rupture.mp4'))
 still(resolve(reveal,'rupture/wide/frame_0142.png'),'end.webp',96)
 for(let i=0;i<=30;i++){
   const file='frame_'+String(4*i+1).padStart(4,'0')+'.png'
   still(resolve(reveal,'inside',file),'room-'+i+'.webp',82)
 }
 writeHost(build,web)
}
let session
function pe(command,args={},write=false){
  const payload={...args,session,requestKey:write?randomUUID():undefined}
  let output
  try{
    output=execFileSync(resolve(root,'pe'),[command,JSON.stringify(payload)],{input:JSON.stringify(payload),encoding:'utf8',cwd:root,maxBuffer:16<<20,stdio:['pipe','pipe','inherit']})
  }catch(e){throw Error(command+' '+e.stdout?.slice(0,1800))}
  return JSON.parse(output)
}
const action=process.argv[2]
if(action==='site'){
 const web=resolve(out,'site')
 const manifest=data('../player/manifest.json')
 const {build}=manifest
 if(!/^[a-f0-9]{20}$/.test(build))throw Error('Invalid player build ID')
 rmSync(web,{recursive:true,force:true})
 const player=resolve(web,'player')
 cpSync(resolve(dir,'../player'),player,{recursive:true})
 const onlyBrotli=new Set(
   Object.values(manifest.files)
     .filter(f=>f.brotli?.only===1)
     .map(f=>f.path+'.br')
 )
 // Restore plain files from .br except compressed-only assets (e.g. >25 MiB geometry).
 for(const name of readdirSync(player,{recursive:true})){
   const normalized=String(name).replaceAll('\\','/')
   if(!normalized.endsWith('.br')||onlyBrotli.has(normalized))continue
   const file=resolve(player,normalized)
   writeFileSync(file.slice(0,-3),brotliDecompressSync(readFileSync(file)))
 }
 cpSync(resolve(dir,'../media'),resolve(web,'media'),{recursive:true})
 for(const asset of ['end.webp','rupture.mp4',...Array.from({length:31},(_,i)=>'room-'+i+'.webp')]){
   if(!statSync(resolve(web,'media',asset),{throwIfNoEntry:false})?.size)throw Error('Missing or empty site media: '+asset)
 }
 const folders=writeHost(build,web,true)
 writeFileSync(resolve(web,'_headers'),[
   '/', '  Cache-Control: no-cache',
   '/index.html', '  Cache-Control: no-cache',
   ...Object.values(folders).flatMap(folder=>[
     '/'+folder+'/*',
     '  Cache-Control: public, max-age=31536000, immutable',
     '  X-Content-Type-Options: nosniff',
   ]),
   '',
 ].join('\n'))
 const maxBytes=25*1024*1024
 let largest=0,largestName=''
 for(const name of readdirSync(web,{recursive:true})){
   const file=resolve(web,name)
   const st=statSync(file)
   if(!st.isFile())continue
   if(st.size>largest){largest=st.size;largestName=String(name)}
   if(st.size>maxBytes)throw Error(`Site file exceeds 25 MiB (${st.size} bytes): ${name}`)
 }
 console.log('Built',web,'(largest file:',largestName,`${(largest/1024/1024).toFixed(2)} MiB)`)
 console.log('Hosted player:',resolve(web,folders.player))
 process.exit(0)
}
if(action==='page'){
 writePage(data(resolve(out,'export.json')).build)
 process.exit(0)
}
if(!['import','scene','effects','shader','web','capture','reference','close'].includes(action))throw Error('Expected site, import, scene, reference, effects, shader, web, page, capture or close')
if(!existsSync(receipt)||!data(receipt).active){
  if(!existsSync(resolve(project,'game.json')))pe('project.create',{path:project,id:'bunker',template:'blank'},true)
  record('spatial.json',pe('session.open',{project,branch:'main'},true))
}
session=data(receipt).session
let head=pe('session.attach').revision
const models=readdirSync(transfer).filter(s=>s.endsWith('.glb')).map(s=>s.slice(0,-4)).sort()
if(action==='import'){
 const assets=resolve(project,'assets','source')
 mkdirSync(assets,{recursive:true})
 for(const id of models){
  const file=id+'.glb'
  copyFileSync(resolve(transfer,file),resolve(assets,file))
  const edit=pe('asset.import',{base:head,id,path:'assets/source/'+file,author:'Psycho Engine • Baku bunker, concrete by Quixel Megascans',
   license:'Original scene with baked Old Concrete and Cast In Situ Concrete under Fab Standard License. Integrated use only. https://www.fab.com/eula',
   distribute:true,settings:{visual:true,pivot:'source',triangles:500000,coarseTriangles:500000,clustered:false,textureEdge:['floor','shell'].includes(id)?1024:512,clips:[]}},true)
  head=edit.revision;console.log(id,edit.details.report?.triangles,head)
 }
}
if(action==='scene'||action==='import'){
 const source=read('../../../examples/programs/lib/scene.psy')+'\n'+read('bunker.psy')
 const edit=pe('script.run',{source,input:{models,modules:{},gameplay:read('bunker.game.psy')}},true)
 head=edit.result.revision
 console.log('Scene',head)
}
if(action==='effects'){
 const path='assets/source/relight.png'
 copyFileSync(resolve(transfer,'relight.png'),resolve(project,path))
 head=pe('asset.import',{base:head,id:'relight',path,
   author:'Psycho Engine • Baku Cycles lighting transfer',
   license:'Integrated use only. Includes lighting contributions from Quixel materials under Fab Standard License. https://www.fab.com/eula',
   distribute:true,settings:{kind:'surface',textureEdge:2048,slot:16}},true).revision
}
if(action==='effects'||action==='shader'){
 const {plugin}=await import('./effects.mjs')
 const manifest=plugin(data(resolve(transfer,'path.json')),read)
 head=pe('plugin.install',{base:head,id:'afterglow',wasm:'',manifest,grants:manifest.capabilities},true).revision
 console.log('Effects',head)
}
if(['scene','import','effects','shader'].includes(action))pe('workspace.sync',{base:head},true)
if(action==='capture'||action==='reference'){
 const reference=action==='reference'
 const [width=1280,tick=1]=process.argv.slice(3).map(Number)
 const r=pe('render.capture',{revision:head,camera:'camera',tick,resolution:[width,Math.round(width*9/16)],warmup:48},true)
 copyFileSync(r.previews[0],reference?resolve(transfer,'native.png'):resolve(out,'PsychoEngine.png'))
 record(reference?'reference.json':'capture.json',r);console.log(JSON.stringify(r.previews??r.image).slice(0,600))
}
if(action==='web'){
 let job=pe('build.create',{revision:head},true)
 while(['queued','running','interrupted'].includes(job.state))job=pe('job.wait',{job:job.id,timeoutMs:120000})
 if(job.state!=='succeeded')throw Error(JSON.stringify(job).slice(0,1200))
 const build=job.build
 const path='dist/'+build
 const exported=pe('export.web',{build,path,deliveryProfile:'static-25mib'},true)
 const web=resolve(out,'live')
 mkdirSync(web,{recursive:true})
 cpSync(resolve(project,path),resolve(web,build),{recursive:true})
 writePage(build)
 record('export.json',exported)
 console.log('Exported',build,web)
}
if(action==='close'){
 pe('render.close')
 pe('session.close',{},true)
 record('spatial.json',{...data(receipt),active:false})
}
