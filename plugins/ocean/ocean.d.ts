// Requires the gameplay declarations from sdk.types. Generated from installed simulation-v2 schemas.
interface GameplayCalls {
  extension(id:"ocean"): {
    read(target:Target, component:"Hull"):{"ballast":number, "bowMinusZ":boolean, "buoyancy":Vec3, "capacity":number, "center":Vec3, "columns":Array<Quat> /* 12 entries */, "contactFrame":[Vec3,Vec3,Vec3], "damping":number, "density":number, "displacement":number, "drag":Vec3, "dragForce":Vec3, "friction":number, "geometry":number, "heights":Array<number> /* 12 entries */, "immersion":number, "lift":[number,number], "liftForce":Vec3, "load":Array<number> /* 12 entries */, "moment":Vec3, "sectionArea":number, "spin":number, "wake":number}|null
    members(component:"Hull"):string[]
    write(target:Target, component:"Hull", patch:{"ballast"?:number, "bowMinusZ"?:boolean, "buoyancy"?:Vec3, "capacity"?:number, "center"?:Vec3, "columns"?:Array<Quat> /* 12 entries */, "contactFrame"?:[Vec3,Vec3,Vec3], "damping"?:number, "density"?:number, "displacement"?:number, "drag"?:Vec3, "dragForce"?:Vec3, "friction"?:number, "geometry"?:number, "heights"?:Array<number> /* 12 entries */, "immersion"?:number, "lift"?:[number,number], "liftForce"?:Vec3, "load"?:Array<number> /* 12 entries */, "moment"?:Vec3, "sectionArea"?:number, "spin"?:number, "wake"?:number}):void
    read(target:Target, component:"Piece"):{"buoyancy":Vec3, "capacity":number, "center":Vec3, "column":Quat, "damping":number, "density":number, "displacement":number, "drag":Vec3, "dragForce":Vec3, "friction":number, "geometry":number, "halfExtents":Vec3, "model":number, "moment":Vec3, "sectionArea":number, "spin":number}|null
    members(component:"Piece"):string[]
    write(target:Target, component:"Piece", patch:{"buoyancy"?:Vec3, "capacity"?:number, "center"?:Vec3, "column"?:Quat, "damping"?:number, "density"?:number, "displacement"?:number, "drag"?:Vec3, "dragForce"?:Vec3, "friction"?:number, "geometry"?:number, "halfExtents"?:Vec3, "model"?:number, "moment"?:Vec3, "sectionArea"?:number, "spin"?:number}):void
    read(target:Target, component:"PieceParts"):{"columns":Array<Quat> /* 16 entries */, "count":number, "halfExtents":Array<Vec3> /* 16 entries */, "orientations":Array<Quat> /* 16 entries */}|null
    members(component:"PieceParts"):string[]
    write(target:Target, component:"PieceParts", patch:{"columns"?:Array<Quat> /* 16 entries */, "count"?:number, "halfExtents"?:Array<Vec3> /* 16 entries */, "orientations"?:Array<Quat> /* 16 entries */}):void
    read(target:Target, component:"Rock"):{"radius":number, "top":number}|null
    members(component:"Rock"):string[]
    write(target:Target, component:"Rock", patch:{"radius"?:number, "top"?:number}):void
    request(key:string, method:"airflow", args?:{"enabled"?:boolean, "gust"?:Vec3, "mean"?:Vec3, "rain"?:number, "responseTicks"?:number, "sourceTick"?:number}):void
    request(key:string, method:"configure", args?:{"current"?:[number,number], "fetch"?:number, "foamLife"?:number, "level"?:number, "seed"?:number, "sources"?:number, "swellA"?:Quat, "swellB"?:Quat, "weather"?:number, "wind"?:[number,number]}):void
    request(key:string, method:"flow", args?:Record<string,never>):void
    query(method:"flow", args?:Record<string,never>):{"active":boolean, "clipped":boolean, "gust":Vec3, "gustApplied":boolean, "mean":Vec3, "rain":number, "rainApplied":boolean, "receivedTick":number, "requested":Vec3, "responseTicks":number, "sourceTick":number, "tick":number, "verticalApplied":boolean, "wind":Vec3}
    request(key:string, method:"ripple", args?:{"amplitude"?:number, "point"?:[number,number], "radius"?:number}):void
    request(key:string, method:"sample", args?:{"point"?:Vec3}):void
    query(method:"sample", args?:{"point"?:Vec3}):{"depth":number, "foam":number, "height":number, "normal":Vec3, "seconds":number, "velocity":Vec3, "waterDepth":number, "wet":boolean}
    request(key:string, method:"sources", args?:{"enabled"?:number}):void
    request(key:string, method:"status", args?:Record<string,never>):void
    query(method:"status", args?:Record<string,never>):{"current":[number,number], "fetch":number, "hulls":number, "impulses":number, "level":number, "rain":number, "rocks":number, "seed":number, "sources":number, "swellA":Quat, "swellB":Quat, "tick":number, "wind":[number,number]}
    request(key:string, method:"surface", args?:{"point"?:Vec3}):void
    query(method:"surface", args?:{"point"?:Vec3}):{"foam":number, "height":number, "normal":Vec3, "velocity":Vec3, "wet":boolean}
    methods:{
      "airflow"(key:string, args?:{"enabled"?:boolean, "gust"?:Vec3, "mean"?:Vec3, "rain"?:number, "responseTicks"?:number, "sourceTick"?:number}):void // results[key] is {"accepted":boolean}
      "configure"(key:string, args?:{"current"?:[number,number], "fetch"?:number, "foamLife"?:number, "level"?:number, "seed"?:number, "sources"?:number, "swellA"?:Quat, "swellB"?:Quat, "weather"?:number, "wind"?:[number,number]}):void // results[key] is {"accepted":boolean}
      "flow"(args?:Record<string,never>):{"active":boolean, "clipped":boolean, "gust":Vec3, "gustApplied":boolean, "mean":Vec3, "rain":number, "rainApplied":boolean, "receivedTick":number, "requested":Vec3, "responseTicks":number, "sourceTick":number, "tick":number, "verticalApplied":boolean, "wind":Vec3}
      "ripple"(key:string, args?:{"amplitude"?:number, "point"?:[number,number], "radius"?:number}):void // results[key] is {"accepted":boolean}
      "sample"(args?:{"point"?:Vec3}):{"depth":number, "foam":number, "height":number, "normal":Vec3, "seconds":number, "velocity":Vec3, "waterDepth":number, "wet":boolean}
      "sources"(key:string, args?:{"enabled"?:number}):void // results[key] is {"accepted":boolean}
      "status"(args?:Record<string,never>):{"current":[number,number], "fetch":number, "hulls":number, "impulses":number, "level":number, "rain":number, "rocks":number, "seed":number, "sources":number, "swellA":Quat, "swellB":Quat, "tick":number, "wind":[number,number]}
      "surface"(args?:{"point"?:Vec3}):{"foam":number, "height":number, "normal":Vec3, "velocity":Vec3, "wet":boolean}
    }
  }
}
