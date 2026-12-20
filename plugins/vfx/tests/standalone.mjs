// Use the exported game after removal from the source project's current revision.
// Only ordinary browser controls and the shipping game's public telemetry.
import {exercise} from "../../../tests/plugins/device.mjs"
await exercise(async({capture,wait,check,key,down,up,phase,tick})=>{
    await key("Enter")
    await phase("playing")
    await tick(120)
    const hot=await capture("hot")
    check(hot.hud.play.embers>=12)
    await down("KeyL")
    await wait(s=>s.hud.play.intensity<.1&&s.hud.play.embers<=3,"embers cooling",30)
    const dim=await capture("dim")
    await up("KeyL")
    await wait(s=>s.hud.play.intensity===1&&s.hud.play.embers>=13,"fire recovered",30)
    const lit=await capture("lit")
    check.equal(hot.build,lit.build)
    check(lit.tick>dim.tick&&dim.tick>hot.tick)
    return {points:[hot,dim,lit].map(s=>({tick:s.tick,embers:s.hud.play.embers,intensity:s.hud.play.intensity}))}
})
