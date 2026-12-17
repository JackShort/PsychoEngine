// Psychoscript authoring modules. Runtime methods are in extensions.d.ts.
declare namespace Vegetation {
  type XZ = [number, number]
  type XYZ = [number, number, number]
  type Bounds = [number, number, number, number]
  type Data = Record<string, unknown>
  type Recipe = Data & {id: string, template?: string, seed?: number, form?: string}
  type Book = {templates: Record<string, Data>, species: Recipe[]}
  type Options = {age?: number, variant?: number, motion?: boolean, detail?: number, premium?: boolean,
    slope?: XZ, obstacles?: {min: XYZ, max: XYZ}[], light?: XYZ}
  type Plant = Data & {specimen: string, variant: number, age: number, stats: Data,
    recipe: Recipe, parts: Record<string, Data>, joints: Data[], colliders: Data[],
    bounds: {min: XYZ, max: XYZ}, animatedBounds: {min: XYZ, max: XYZ},
    skeleton: {key:string, order:number, parent:string|null, path: XYZ[], radii:number[]}[]}
  type Layer = Data & {layer:string, species:Record<string, number>}
  type Biomes = {version:1, layers:Record<string, Data>, biomes:Record<string, Layer[]>}
  type Road = {width:number, points:XZ[]}
  type Mask = {kind:"soil"|"sunlight"|"density", bounds:Bounds} &
    ({value:number, grid?:never}|{grid:number[][], value?:never})
  type Exclusion = {center:XZ, radiusM:number}|{ring:XZ[]}|{bounds:Bounds}
  type Override = {at:XZ,protect?:boolean}|{protect:true}|{remove:true}
  type AssetReceipt = {digest:string,sha256:string,bytes:number}
  type Config = Data & {id:string, base:string, seed:number, bounds:Bounds,
    assets:Record<string,{width:number,trunk:number}>, book:Biomes, biome:string|Layer[],
    cellM?:number, density?:number, roads?:Road[], streams?:Road[], rules?:Data,
    region?:{outer?:XZ[],holes?:XZ[][]}, masks?:Mask[], exclusions?:Exclusion[],
    overrides?:Record<string,Override>, soil?:number, sunlight?:number, candidateLimit?:number,
    propagation?:{steps:number,chance?:number,radiusM:number},
    blend?:{neighbour:string|Layer[],axis:"x"|"z",atM:number,widthM:number}}
  type Proposals = Data & {base:string,id:string,accepted:number,columns:string[],rows:unknown[][],
    counts:Data,reasons:Data,conflicts:unknown[],unmatched:unknown[],cache:unknown[][],
    binM:number,work:{execution?:"interactive"|"background",mode:"full"|"road"|"sites"|"overrides",scatter:number,terrainSamples:number,examined:number,halo:number,retained:number,cells:string[]}}
  type Plan = Proposals & {ops:Data[],index:Data,groups:Data,plan:string,assetsVerified:Record<string,AssetReceipt>}
}
declare const vegetation:{
  species(book:Vegetation.Book,item:string|Vegetation.Recipe):Vegetation.Recipe
  search(book:Vegetation.Book,q?:{form?:string,habitat?:string,heightM?:Vegetation.XZ,assets?:string[]}):Vegetation.Recipe[]
  generate(recipe:Vegetation.Recipe,options?:Vegetation.Options):Vegetation.Plant
  summary(plant:Vegetation.Plant,options?:{skeleton?:boolean}):Vegetation.Data
  prepare(plant:Vegetation.Plant,args:{id:string,base:string,surfaces?:Record<string,string>,dryRun?:boolean,requestKey?:string}):Promise<Vegetation.Data>
  imported(args:{base:string,id:string,source:string,rig?:Vegetation.Data,animations?:Vegetation.Data[],clip?:string,requestKey?:string}):Promise<Vegetation.Data>
  biome(book:Vegetation.Biomes,id:string|Vegetation.Layer[]):Vegetation.Layer[]
  /** Include prior proposals only when an edit changes site controls or individual overrides. */
  populate(cfg:Vegetation.Config, prior?:Vegetation.Proposals):Promise<Vegetation.Proposals>
  /** Prior proposals must match terrain, catalogue, overrides and all configuration except roads. */
  reroute(cfg:Vegetation.Config, prior:Vegetation.Proposals):Vegetation.Proposals
  /** Keep terrain, catalogue, candidate setup and overrides fixed when reevaluating site controls. */
  refresh(cfg:Vegetation.Config,prior:Vegetation.Proposals):Vegetation.Proposals
  explain(plan:Vegetation.Proposals,key:string|Vegetation.XZ):Vegetation.Data|null
  commit(args:{base:string,plan:Vegetation.Plan,requestKey:string,dryRun?:boolean}):Promise<Vegetation.Data>
}

// Optional project libraries. Link authoring/stages.psy when preparing
// assets, then runtime/{fields,stages,contacts}.psy in the gameplay module.
declare namespace Vegetation {
  type StageInput = {age:number,specimen:string,refs:Record<string,Data>,
    geometry:Record<string,string>,colliders:Data[]}
  type Stage = {age:number,min:number,parts:{actor:string,kind:string,asset:string,motion:boolean}[],
    bodies:{actor:string,center:XYZ,radius:number}[]}
  type Stand = {id:string,stable:number,specimen:string,rows:Stage[],initial:number}
  type Paint = {name:string,wood:XYZ,leaf:XYZ,flower?:XYZ,cover:boolean,bloom:boolean}
  type Sample = {stable:number,normalizedAge:number,tick:number,season?:number,
    appearance?:Paint,wind?:Data,removed?:boolean,occupied?:boolean}
  type Display = {slot:number,stable:number,specimen:string,parts:string[],bodies:string[],
    age:number,sourceTick:number,count:number,changed:number,deferred:boolean,appearance:string}
  type Contact = {id:string,point:XZ,contact:boolean,radius:number,strength:number}
  type Sweep = {from:XZ,to:XZ,radius:number,strength:number}
  type Bending = {tick:number,dx:number,dz:number}
}
declare const standAssets:{
  plan(args:{id:string,stable:number,origin:Vegetation.XYZ,records:Vegetation.StageInput[],
    initial?:number,solid?:boolean}):{plan:Vegetation.Stand,ops:Vegetation.Data[]}
}
declare const plantStages:{
  paints:Vegetation.Paint[]
  season(index:number,site?:{cover:number,flowering:number}):Vegetation.Paint
  select(plan:Vegetation.Stand,sample:Vegetation.Sample):number
  sync(f:{tick:number,change:(id:string,body:{enabled:boolean})=>void},actors:Vegetation.Data,
    plan:Vegetation.Stand,previous:Vegetation.Display|null,sample:Vegetation.Sample):Vegetation.Display
}
declare const plantTracks:{
  foot(id:string,p:Vegetation.XYZ,options?:{radius?:number,strength?:number,grounded?:boolean}):Vegetation.Contact
  wheels(methods:{wheel:(args:{target:string,index:number})=>unknown},target:string,count:number,
    options?:{radius?:number,strength?:number}):(Vegetation.Contact&{tick:number,slot:number})[]
  link(previous:Record<string,Vegetation.XZ>|null,readings:Vegetation.Contact[],limit?:number):
    {last:Record<string,Vegetation.XZ>,sources:Vegetation.Sweep[]}
  bend(positions:Vegetation.XZ[],sources:Vegetation.Sweep[],earlier:Vegetation.Bending[]|null,
    tick:number,recoverTicks?:number):{memory:Vegetation.Bending[],clipped:boolean,peak:number,
      rows:{bend:Vegetation.XZ,rotation:[number,number,number,number]}[]}
}
