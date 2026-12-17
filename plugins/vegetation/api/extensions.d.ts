// Requires the gameplay declarations from sdk.types. Generated from installed simulation-v2 schemas.
interface GameplayCalls {
  extension(id:"vegetation"): {
    read(target:Target, component:"Plot"):{"ageDays":number, "biome":number, "exposure":number, "fertility":number, "flowering":number, "guild":number, "health":number, "initial":number, "irrigation":number, "leaves":number, "light":number, "patch":boolean, "profile":number, "removed":boolean, "size":number, "species":number, "stable":number, "tint":Vec3, "water":number}|null
    members(component:"Plot"):string[]
    write(target:Target, component:"Plot", patch:{"ageDays"?:number, "biome"?:number, "exposure"?:number, "fertility"?:number, "flowering"?:number, "guild"?:number, "health"?:number, "initial"?:number, "irrigation"?:number, "leaves"?:number, "light"?:number, "patch"?:boolean, "profile"?:number, "removed"?:boolean, "size"?:number, "species"?:number, "stable"?:number, "tint"?:Vec3, "water"?:number}):void
    request(key:string, method:"airflow", args?:{"enabled"?:boolean, "gust"?:Vec3, "mean"?:Vec3, "responseTicks"?:number, "sourceTick"?:number}):void
    request(key:string, method:"calendar", args?:{"day"?:number, "days"?:number, "interval"?:number}):void
    request(key:string, method:"climate", args?:{"amplitude"?:number, "mean"?:number, "rain"?:number, "solar"?:number, "waterTable"?:number, "weather"?:number}):void
    request(key:string, method:"disturb", args?:{"amount"?:number, "center"?:[number,number], "radius"?:number}):void
    request(key:string, method:"flow", args?:Record<string,never>):void
    query(method:"flow", args?:Record<string,never>):{"active":boolean, "clipped":boolean, "gust":Vec3, "mean":Vec3, "ready":boolean, "receivedTick":number, "requested":Vec3, "responseTicks":number, "sourceTick":number, "tick":number, "wind":Vec3}
    request(key:string, method:"page", args?:{"offset"?:number}):void
    query(method:"page", args?:{"offset"?:number}):{"ageDays":Array<number> /* 32 entries */, "count":number, "flowering":Array<number> /* 32 entries */, "health":Array<number> /* 32 entries */, "leaves":Array<number> /* 32 entries */, "next":number, "plots":Array<string|null> /* 32 entries */, "removed":Array<boolean> /* 32 entries */, "size":Array<number> /* 32 entries */, "species":Array<number> /* 32 entries */, "stable":Array<number> /* 32 entries */, "tick":number, "tint":Array<Vec3> /* 32 entries */, "total":number}
    request(key:string, method:"phenotype", args?:{"plot"?:string|null}):void
    query(method:"phenotype", args?:{"plot"?:string|null}):{"ageDays":number, "event":number, "flowering":number, "found":boolean, "guild":number, "nextDay":number, "normalizedAge":number, "patch":boolean, "profile":number, "removed":boolean, "seedBank":Quat, "species":number, "stable":number, "tick":number}
    request(key:string, method:"plant", args?:{"plot"?:string|null}):void
    query(method:"plant", args?:{"plot"?:string|null}):{"age":number, "biome":number, "competition":number, "found":boolean, "health":number, "height":number, "humus":number, "leaves":number, "light":number, "radius":number, "recoveryDays":number, "seedBank":Quat, "size":number, "snow":number, "species":number, "water":number}
    request(key:string, method:"progress", args?:Record<string,never>):void
    query(method:"progress", args?:Record<string,never>):{"days":number, "deferred":number, "dormant":number, "dormantLimit":number, "elapsedDays":number, "interval":number, "nextUpdate":number, "paused":boolean, "plotLimit":number, "profiles":number, "removed":number, "seed":number, "speciesLimit":number, "tick":number, "visitLimit":number, "visits":number}
    request(key:string, method:"remove", args?:{"event"?:number, "plot"?:string|null}):void
    request(key:string, method:"site", args?:{"point"?:[number,number]}):void
    query(method:"site", args?:{"point"?:[number,number]}):{"biome":number, "flood":number, "ground":boolean, "height":number, "rain":number, "scores":Quat, "slope":number, "soil":number, "sun":number, "temperature":number}
    request(key:string, method:"sow", args?:{"amount"?:number, "center"?:[number,number], "guild"?:number, "radius"?:number}):void
    request(key:string, method:"species", args?:{"fallColor"?:Vec3, "flower"?:[number,number], "guild"?:number, "heightM"?:number, "leafOff"?:[number,number], "leafOn"?:[number,number], "matureDays"?:number, "radiusM"?:number, "sizeAtQuarters"?:Quat, "slot"?:number, "species"?:number, "summerColor"?:Vec3, "winterCover"?:number}):void
    request(key:string, method:"status", args?:Record<string,never>):void
    query(method:"status", args?:Record<string,never>):{"day":number, "edits":number, "living":number, "losses":number, "meanCover":number, "meanWater":number, "plots":number, "recruits":number, "season":number, "steps":number, "tick":number, "year":number}
    request(key:string, method:"survey", args?:{"points"?:Array<[number,number]> /* 16 entries */}):void
    query(method:"survey", args?:{"points"?:Array<[number,number]> /* 16 entries */}):{"biomes":Array<number> /* 16 entries */, "scores":Array<Quat> /* 16 entries */}
    methods:{
      "airflow"(key:string, args?:{"enabled"?:boolean, "gust"?:Vec3, "mean"?:Vec3, "responseTicks"?:number, "sourceTick"?:number}):void // results[key] is {"accepted":boolean}
      "calendar"(key:string, args?:{"day"?:number, "days"?:number, "interval"?:number}):void // results[key] is {"accepted":boolean, "effectiveTick":number}
      "climate"(key:string, args?:{"amplitude"?:number, "mean"?:number, "rain"?:number, "solar"?:number, "waterTable"?:number, "weather"?:number}):void // results[key] is {"accepted":boolean}
      "disturb"(key:string, args?:{"amount"?:number, "center"?:[number,number], "radius"?:number}):void // results[key] is {"affected":number, "effectiveTick":number, "ids":Array<number> /* 16 entries */, "truncated":boolean}
      "flow"(args?:Record<string,never>):{"active":boolean, "clipped":boolean, "gust":Vec3, "mean":Vec3, "ready":boolean, "receivedTick":number, "requested":Vec3, "responseTicks":number, "sourceTick":number, "tick":number, "wind":Vec3}
      "page"(args?:{"offset"?:number}):{"ageDays":Array<number> /* 32 entries */, "count":number, "flowering":Array<number> /* 32 entries */, "health":Array<number> /* 32 entries */, "leaves":Array<number> /* 32 entries */, "next":number, "plots":Array<string|null> /* 32 entries */, "removed":Array<boolean> /* 32 entries */, "size":Array<number> /* 32 entries */, "species":Array<number> /* 32 entries */, "stable":Array<number> /* 32 entries */, "tick":number, "tint":Array<Vec3> /* 32 entries */, "total":number}
      "phenotype"(args?:{"plot"?:string|null}):{"ageDays":number, "event":number, "flowering":number, "found":boolean, "guild":number, "nextDay":number, "normalizedAge":number, "patch":boolean, "profile":number, "removed":boolean, "seedBank":Quat, "species":number, "stable":number, "tick":number}
      "plant"(args?:{"plot"?:string|null}):{"age":number, "biome":number, "competition":number, "found":boolean, "health":number, "height":number, "humus":number, "leaves":number, "light":number, "radius":number, "recoveryDays":number, "seedBank":Quat, "size":number, "snow":number, "species":number, "water":number}
      "progress"(args?:Record<string,never>):{"days":number, "deferred":number, "dormant":number, "dormantLimit":number, "elapsedDays":number, "interval":number, "nextUpdate":number, "paused":boolean, "plotLimit":number, "profiles":number, "removed":number, "seed":number, "speciesLimit":number, "tick":number, "visitLimit":number, "visits":number}
      "remove"(key:string, args?:{"event"?:number, "plot"?:string|null}):void // results[key] is {"accepted":boolean, "effectiveTick":number, "event":number, "stable":number}
      "site"(args?:{"point"?:[number,number]}):{"biome":number, "flood":number, "ground":boolean, "height":number, "rain":number, "scores":Quat, "slope":number, "soil":number, "sun":number, "temperature":number}
      "sow"(key:string, args?:{"amount"?:number, "center"?:[number,number], "guild"?:number, "radius"?:number}):void // results[key] is {"affected":number, "effectiveTick":number, "ids":Array<number> /* 16 entries */, "truncated":boolean}
      "species"(key:string, args?:{"fallColor"?:Vec3, "flower"?:[number,number], "guild"?:number, "heightM"?:number, "leafOff"?:[number,number], "leafOn"?:[number,number], "matureDays"?:number, "radiusM"?:number, "sizeAtQuarters"?:Quat, "slot"?:number, "species"?:number, "summerColor"?:Vec3, "winterCover"?:number}):void // results[key] is {"accepted":boolean, "effectiveTick":number}
      "status"(args?:Record<string,never>):{"day":number, "edits":number, "living":number, "losses":number, "meanCover":number, "meanWater":number, "plots":number, "recruits":number, "season":number, "steps":number, "tick":number, "year":number}
      "survey"(args?:{"points"?:Array<[number,number]> /* 16 entries */}):{"biomes":Array<number> /* 16 entries */, "scores":Array<Quat> /* 16 entries */}
    }
  }
}
