// Compile this file against the declarations emitted by sdk.types.
// Both modules below are also executed as Psychoscript in the native run.
const worldModule:GameModule = {
  step(f) {
    if (f.tick === 1) {
      f.schedule("flash", 1, {count:1})
      f.change("beacon", {
        light:{color:"#49a9fc",lumens:140,radius:8,scattering:0.5,spot:{inner:10,outer:25}},
        emitter:{color:"#ff5511",rate:37}
      })
    }
    if (f.tick === 2) {
      f.state.received = f.messages.length
      f.state.due = f.due.length
      const lamp = f.read("beacon","Light")
      const [embers] = f.readMany(["beacon"],"Emitter")
      if (!lamp || !embers) throw new Error("missing components")
      const committed:number[] = [lamp.lumens, embers.rate]
      f.state.committed = committed
      return { actors:{beacon:{light:{point:true},emitter:{rate:11}}} }
    }
    return {}
  },
  onTimer(c, timer) {
    c.state.timer = timer.key
    c.state.timerOwner = timer.owner
  },
  onMessage(c, message) {
    c.state.message = message.name
    c.state.payload = message.data
  },
  migrate(old, from, to) {
    old.versionPair = [from,to]
    return old
  },
  onReload(c) {
    c.state.reloaded = c.version
  }
}

const listeners:BehaviorModule = {
  onSequence(c, event) {
    if (event.type === "marker") c.track("last", event.label)
    if (event.type === "end" && !event.skipped) c.playSequence("next", {blendIn:30, skip:"start", skipBy:"majority", holdInput:true})
    if (c.sequence()?.canSkip) c.skipSequence()
  },
  onMarker(c, name) {
    const label:string = name
    c.track("last", label)
  },
  onBatch(frame, rows) {
    if (frame.tick === 1) {
      const clock = frame.soundClock()
      const value = frame.soundValue("missing")
      const cursor = frame.soundCursor("missing")
      const shot:string|undefined = frame.sequence()?.shot
      const voted:number|undefined = frame.sequence()?.skipVotes?.seats.length
      rows[0].send("world","pulse",{sample:clock.sample, silent:value === null && cursor === null})
    }
  }
}

// Compile-only coverage of invalid patches and callback boundaries.
function checkSurface(f:GameFrame, context:GameContext, batch:BatchFrame):GameChanges {
  const power:number|undefined = f.actors.beacon.light?.lumens
  f.change("beacon",{light:{point:true}})
  f.change("runner",{animation:{locomotion:{mode:"match",velocity:[1,0,0]},morphs:[{node:"face",target:"smile",weight:0.7}]}})
  // @ts-expect-error light cannot be both a point and spot
  f.change("beacon",{light:{point:true,spot:{inner:10,outer:25}}})
  // @ts-expect-error emitter capacity is fixed at authoring time
  f.change("beacon",{emitter:{capacity:512}})
  // @ts-expect-error the shadow algorithm is authored
  f.change("beacon",{light:{shadow:"map"}})
  // @ts-expect-error a world hook receives no actor collection
  context.actors
  // @ts-expect-error batch instruments can read but cannot set the parameter
  batch.soundParameter("speed",1)
  return {
    actors:{beacon:{light:{spot:{direction:[0,0,-1],inner:5,outer:20}},emitter:{rate:20}}},
    level:{to:"garden",carry:{state:["counter"],worldTimers:true},leadTicks:10},
    distant:{bridge:"pause"},
    npc:{forget:[{agent:"watcher",key:"target"}]},weather:{snowCover:0.7,linear:true,durationTicks:30}
  }
}
