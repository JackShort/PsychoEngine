declare const ctx: { session:string, revision:string, task:string, input:unknown, profile:"interactive"|"background" }
declare function checkpoint(percent:number, data?:unknown):Promise<{percent:number}>
type PreviewCamera = string | {eye:number[], target:number[], fov?:number, roll?:number,
  nearMeters?:number, farMeters?:number, viewmodelFov?:number, viewmodelNearMeters?:number, viewmodel?:boolean,
  grade?:object, optics?:object}
type PreviewPass = "beauty"|"direct"|"indirect"|"specular"|"normals"|"shadow"|"shadows"|"albedo"|"bounce"|"emission"|"fog"|"material"|"localRadiance"|"airVisibility"|"cloud"|"skin"
  |"color"|"velocity"|"objectIds"|"ids"|"materialIds"|"depth"|"wireframe"|"cost"
  |"geomNormals"|"tangents"|"bitangents"|"tangentSign"|"uv"|"uvChecker"|"backfaces"|"position"|"roughness"|"metallic"|"ao"|"matcap"
interface PreviewOptions {
  camera?:PreviewCamera, views?:PreviewCamera[], resolution?:[number,number], warmup?:number,
  revision?:string, build?:string, backend?:"auto"|"native"|"browser", tick?:number, recording?:object,
  frames?:number, duration?:number, durationMs?:number, fps?:number,
  audio?:boolean, buses?:string[], format?:"webm"|"mp4",
  pass?:PreviewPass,
  source?:"replay"|"live", attachment?:string, passes?:PreviewPass[]|"all", pathTrace?:boolean|object,
  hdrPoints?:[number,number][], previewStops?:Record<string,number>
}
interface PreviewResult {
  revision:string, build:string, tick:number, digest?:string, image:{id:string},
  previews?:string[], thumbnails:string[],
  video?:{id:string}, videoPath?:string, audio?:{id:string}, audioPath?:string,
  hasAudio?:boolean, audioUnavailable?:string, format?:"webm"|"mp4", duration?:number,
  encoding?:{decoded:number,verified:boolean,video?:string,audio?:string|null},
  warm?:boolean, loaded?:boolean, reloaded?:boolean|string, backend?:"native"|"browser", backendFallback?:string
}
interface FilmShot {
  camera?:string|Pick<Exclude<PreviewCamera,string>,"eye"|"target"|"fov"|"roll"|"nearMeters"|"farMeters">,
  tick?:number, duration?:number, focus?:number|string, aperture?:number,
  stabilization?:{version:1, mode:"transport"|"worldUp", up?:[number,number,number]},
  nearMeters?:number, farMeters?:number
}
interface FilmOptions {
  quality?:"preview"|"review"|"master", resolution?:"720p"|"1080p"|"4k"|[number,number],
  format?:"webm"|"mp4"|"png", audio?:boolean, waitMs?:number, benchmark?:boolean,
  frame?:number, frames?:number[], temporal?:number, spatial?:number, warmup?:number,
  passes?:string[], rays?:number, shadows?:number, contactSheet?:object, samplingSeed?:number,
  subjects?:string[], measures?:string[], safe?:[number,number,number,number], radius?:number, focusTolerancePx?:number
}
interface FilmSource extends FilmShot {
  sequence?:string|object, shots?:(FilmShot & {id?:string,dissolve?:number,tracks?:object})[],
  title?:string, fps?:number, shutter?:number, take?:string, recording?:object, recordingText?:string,
  revision?:string, build?:string, fromPreview?:string
}
interface FilmResult {
  plan:string, build:string, state?:string, job?:string, error?:object, imagePath?:string, videoPath?:string, audioPath?:string,
  apertureSampling?:{limitPx:number, samplesPerView:number, pupilSampled:boolean, mode:string},
  previews?:string[], thumbnails?:string[], encoding?:{decoded:number,verified:boolean}, estimate?:object
}
interface FilmActions<T> {
  preview(options?:T):Promise<FilmResult>, still(options?:T):Promise<FilmResult>,
  estimate(options?:T):Promise<FilmResult>, render(options?:T):Promise<FilmResult>
}
interface FilmStudio extends FilmActions<FilmSource & FilmOptions> {
  shot(options:FilmSource):FilmActions<FilmOptions & {fps?:number}>,
  sequence(shots:NonNullable<FilmSource["shots"]>, options?:FilmSource):FilmActions<FilmOptions>,
  promote(preview:FilmResult|string, options?:FilmOptions):Promise<FilmResult>,
  wait(ticket:FilmResult|string, timeoutMs?:number):Promise<FilmResult>
}
declare function studio(): {
  film:FilmStudio,
  scene:{snapshot():string, update(ops:object[]):Promise<{revision:string}>, undo(edit?:string):Promise<{revision:string}>},
  render:{capture(options?:PreviewOptions):Promise<PreviewResult>, close():Promise<{closed:boolean}>,
    compare(left:PreviewResult,right:PreviewResult):Promise<{verdict:string,conditionsMatch:boolean,difference:{changed:number}}>}
}
