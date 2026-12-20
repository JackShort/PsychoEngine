// Exercise a static build with both project buffers and no authoring service.
import {exercise} from "../../../tests/plugins/device.mjs"
await exercise(async({capture,key,phase,tick,check})=>{
    await key("Enter")
    await phase("playing")
    await tick(18)
    const early=await capture("spindle")
    await tick(early.tick+40)
    const late=await capture("sheet")
    check.equal(early.build,late.build)
    check(late.tick>early.tick+30)
    return {ticks:[early.tick,late.tick],build:late.build}
})
