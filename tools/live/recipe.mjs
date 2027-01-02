// Somebody writes the recipe of the scene in an editor (docs/scene-recipes.md). Each save shows in the
// game that runs, without a restart. The engine builds the scene before it answers the first command
// after a save, so this only has to notice the save and then ask for the newest state.
import fs from 'node:fs/promises'
import path from 'node:path'
import {setTimeout as delay} from 'node:timers/promises'

/** When the files of the program were written, also those beside the scene's own and in folders. Empty without a scene. */
export async function recipeStamp(root){
  const folder=path.join(root,'recipes')
  const names=(await fs.readdir(folder,{recursive:true}).catch(()=>[])).filter(name=>name.endsWith('.venom')).sort()
  if(!names.some(name=>name.endsWith('.scene.venom')))return ''
  const stats=await Promise.all(names.map(name=>fs.stat(path.join(folder,name)).catch(()=>null)))
  return names.map((name,i)=>stats[i]?`${name} ${stats[i].mtimeMs} ${stats[i].size}`:'').join('\n')
}

/** What keeps the files of the project from being the newest. The engine says it by itself with every start. */
const UNSAVED=['files_not_written','disk_conflict','save_incomplete']

/** Says what the engine has found out about the scene by itself. What a build has changed without anybody asking stands in
    Studio until somebody closes it, and comes again with every start until then. So does that a value of the code does not
    count, because somebody has changed it by hand. Gives the mistake because of which the
    scene waits. */
async function tellNotices({runPe,tell,told}){
  const notices=(await runPe('workspace.status',{}))?.notices||[]
  for(const {code,event,message} of notices){
    if(!event&&!UNSAVED.includes(code)||told.has(event??message))continue
    told.add(event??message)
    await tell({notice:message,event})
  }
  const why=notices.find(notice=>notice.code==='scene_not_built')
  if(why)await tell({error:why.message})
  return why
}

/** `show` brings the newest state of the project into the game, and `tell` says something in Studio. */
export async function showSaved({runPe,show,tell,told=new Set()}){
  try{
    if(await tellNotices({runPe,tell,told}))return
    const shown=await show()
    if(shown)await tell(shown)
  }catch(e){await tell({error:String(e?.message||e)})}
}

/** Looks four times a second until `signal` ends it. One save after the other is shown. What there was to tell before that
    comes first. */
export async function watchRecipe({root,signal,every=250,...rest}){
  const told=new Set()
  let seen=await recipeStamp(root)
  if(seen)await tellNotices({...rest,told}).catch(e=>rest.tell({error:String(e?.message||e)}))
  while(!signal?.aborted){
    await delay(every,undefined,{signal,ref:false}).catch(()=>{})
    const now=await recipeStamp(root)
    if(signal?.aborted||now===seen)continue
    seen=now
    await showSaved({...rest,told})
  }
}
