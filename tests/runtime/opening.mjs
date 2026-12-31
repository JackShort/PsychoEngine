// Which files an export asks for until its first picture is complete, and which the first seconds of play add.
// The export keeps both lists in its manifest, and its page sets the files out before the game asks for them.
import {delay} from './harness.mjs'

// What the renderer streams in for a picture: models, and textures up to 512. Finer ones come to a picture that
// is complete already, and what the page around the game loads never passes the loader of the game.
const streamed=/(^|\/)(scenery\/[^/]+\.mesh|materials\/\d+-(\d+)\.mat)$/
const shown=name=>{const part=streamed.exec(name);return !!part&&!(part[3]>512)}

export function openingLists(asked,menu,manifest){
  const names=new Map(Object.entries(manifest.files).map(([name,file])=>['/'+file.path,[name,file]]))
  const seen=new Set(),lists={view:[],later:[]}
  asked.forEach((path,i)=>{
    const [name,file]=names.get(path.replace(/\.br$/,''))??[]
    // The start itself asks for its own files at once, and pieces go the usual way
    if(!name||file.startup||file.piece||file.brotli?.piece||seen.has(name)||!shown(name))return
    seen.add(name)
    lists[i<menu?'view':'later'].push(name)
  })
  return lists
}

export function recordOpening(page,manifest){
  const asked=[]
  let menu=Infinity,open=0,last=performance.now()
  page.on('request',r=>{asked.push(decodeURIComponent(new URL(r.url()).pathname));open++;last=performance.now()})
  for(const event of ['requestfinished','requestfailed'])page.on(event,()=>{open--;last=performance.now()})
  return {
    // The menu stands. Its picture is complete once nothing has been asked for in a while.
    async menu(most=15000,rest=2500){
      const start=performance.now()
      while(performance.now()-start<most&&(open>0||performance.now()-last<rest))await delay(100)
      menu=asked.length
    },
    lists:()=>openingLists(asked,menu,manifest),
  }
}
