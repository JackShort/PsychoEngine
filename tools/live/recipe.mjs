// Somebody writes the recipe of the scene in an editor (docs/scene-recipes.md). Each save shows in the
// game that runs, without a restart. The engine builds the scene before it answers the first command
// after a save, so this only has to notice the save and then ask for the newest state.
import fs from 'node:fs/promises'
import path from 'node:path'
import {setTimeout as delay} from 'node:timers/promises'

/** When the recipes of a project were written. Empty without any. */
export async function recipeStamp(root){
  const folder=path.join(root,'recipes')
  const names=(await fs.readdir(folder).catch(()=>[])).filter(name=>name.endsWith('.scene.venom')).sort()
  const stats=await Promise.all(names.map(name=>fs.stat(path.join(folder,name)).catch(()=>null)))
  return names.map((name,i)=>stats[i]?`${name} ${stats[i].mtimeMs} ${stats[i].size}`:'').join('\n')
}

/** `show` brings the newest state of the project into the game, and `tell` says something in Studio. */
export async function showSaved({runPe,show,tell}){
  try{
    const status=await runPe('workspace.status',{})
    const why=(status?.notices||[]).find(notice=>notice.code==='scene_not_built')
    if(why)return tell({error:why.message})
    const shown=await show()
    if(shown)await tell(shown)
  }catch(e){await tell({error:String(e?.message||e)})}
}

/** Looks four times a second until `signal` ends it. One save after the other is shown. */
export async function watchRecipe({root,signal,every=250,...rest}){
  let seen=await recipeStamp(root)
  while(!signal?.aborted){
    await delay(every,undefined,{signal,ref:false}).catch(()=>{})
    const now=await recipeStamp(root)
    if(signal?.aborted||now===seen)continue
    seen=now
    await showSaved(rest)
  }
}
