// Psychoscript contextual declarations. The gameplay host injects methods on
// the hook argument. The authoring host exposes separate global call overloads.
type Vec2 = [number,number]
type Vec3 = [number,number,number]
type Quat = [number,number,number,number]
type Data = Record<string,unknown>
interface Handle { world:string, id:string, generation:number }
type Target = string | Handle
/** A compiled plugin that the project enables. A query answers at once with the state of the tick before.
 * A command answers in results[key] at the next tick. Each plugin has its own typed overload below. */
interface NativePlugin {
  query(method:string, args?:Data):Data
  command(key:string, method:string, args?:Data):void
  request(key:string, method:string, args?:Data):void
  methods:Record<string, { (args?:Data):Data, (key:string,args?:Data):void }>
}
interface Selection { tag?:string, layer?:number, has?:string[], near?:Vec3, min?:Vec3, max?:Vec3, radius?:number, limit?:number, columns?:string[], aggregate?:Record<string,(string|number)[]> }
interface Aggregate { samples:number, missing:number, sum:number|null, min:number|null, max:number|null, mean:number|null }
interface SelectionResult { count:number, truncated:boolean, aggregate?:Record<string,Aggregate>, rows:({id:string,ref:Handle,distance:number}&Data)[] }
interface SceneFilter { layer?:number, mask?:number, ignore?:Target, sensors?:boolean, terrain?:boolean, hitRegions?:boolean, limit?:number, subtick?:number }
interface SceneConvex {type:"convex",vertices:Vec3[],triangles:[number,number,number][]}
interface SceneRevolved {type:"cylinder"|"cone", radius:number, halfHeight:number, center?:Vec3, axis?:Vec3}
type SceneShape = {type:"sphere", radius:number} | {type:"box", halfExtents:Vec3} | {type:"capsule", radius:number, halfHeight:number} | SceneRevolved | SceneConvex | {type:"compound", parts:(SceneConvex|SceneRevolved)[]}
interface SceneHit { id:string, sensor:boolean, point:Vec3, normal:Vec3, distance:number, fraction:number, penetration:number, surface?:string, triangle?:number, part?:number, section?:number, uv?:Vec2, region?:string, bone?:string }
type HitRegionShape = {type:"sphere", radius:number} | {type:"box", halfExtents:Vec3} | {type:"capsule", radius:number, halfHeight:number} | {type:"cylinder", radius:number, halfHeight:number, center?:Vec3, axis?:Vec3}
interface BoneTransform { translation:Vec3, rotation:Quat, matrix:number[], visible:boolean, socket:boolean }
interface PosedHitRegion { name:string, bone:string, surface?:string, layer:number, translation:Vec3, rotation:Quat, shape:HitRegionShape }
interface TerrainSample { height:number, normal:Vec3, road:number, ground:boolean, hole?:boolean, layers?:{[id:string]:number} }
interface WaterSample { id:string, kind:"ocean"|"lake"|"river"|"waterfall", height:number, normal:Vec3, velocity:Vec3, edge:number, depth:number, waterDepth:number|null, submerged:boolean, foam:number, wake:number }
interface CharacterMove { displacement?:Vec3, stepHeight?:number, snapDistance?:number, maxSlopeDegrees?:number, carry?:boolean, carryRotation?:boolean, localSpace?:boolean, maxSlides?:number }
interface Movement { translation:Vec3, rotation?:Quat, displacement:Vec3, grounded:boolean, support:string|null, normal:Vec3, stepped:boolean, blocked:boolean, hits:SceneHit[] }
interface NavigationGoal { to:Vec3, profile?:string, speed?:number, acceptance?:number, avoid?:boolean, priority?:number, lookAhead?:number, partial?:boolean, budget?:number, toLevel?:string, exit?:Vec3 }
interface Obstruction { reason:string, body?:string, link?:string }
interface NavigationHandoff { level:string, exit:Vec3, remaining?:number }
interface NavigationTrack { status:"planning"|"blocked"|"moving"|"waiting"|"boarding"|"riding"|"departing"|"jumping"|"dropping"|"climbing"|"falling"|"handoff"|"arrived", phase:"ground"|"board"|"ride"|"depart"|"hop"|"fall", handoff?:NavigationHandoff, search?:{budget:number,spent:number,retryIn:number}, toLevel?:string, target:Vec3, profile:string, speed:number, link:string|null, next:Vec3|null, navigationRevision:string, blocked:Obstruction|null, invalidated:Obstruction|null, expansions:number, totalExpansions:number, plans:number, invalidations:number, index:number, points:number, stuck:number }
interface WheelAction { mount?:Vec3, axis?:Vec3, forward?:Vec3, radius?:number, restLength?:number, stiffness?:number, damping?:number, friction?:number, drive?:number, brake?:number }
interface WheelContact { hit:SceneHit|null, center:Vec3, compression:number, forwardSpeed:number, lateralSpeed:number, force:Vec3 }
interface MassProperties { mass?:number, inertia?:Vec3, inertiaOrientation?:Quat, centerOfMass?:Vec3, autoInertia?:boolean, keep?:"velocity"|"momentum" }
type BodyAction = {type:"massProperties",value:MassProperties} | {type:"velocity"|"angularVelocity"|"impulse"|"angularImpulse"|"force"|"torque", value:Vec3}
  | {type:"rotation", value:Quat} | {type:"teleport"|"kinematicTarget", value:{translation:Vec3,rotation:Quat}}
  | {type:"moveAndSlide", value:CharacterMove} | {type:"frame", value:string|null}
  | {type:"collisionFilter", value:{layer?:number, mask?:number, group?:number}}
  | {type:"enabled", value:boolean} | {type:"wake"}
  | {type:"impulseAt",value:{point:Vec3,impulse:Vec3}} | {type:"forceAt",value:{point:Vec3,force:Vec3}}
  | {type:"wheel",value:WheelAction}
interface BodySnapshot { mass:number, inertia:Vec3, inertiaOrientation:Quat, centerOfMass:Vec3, worldCenterOfMass?:Vec3, autoInertia:boolean, velocity:Vec3, angularVelocity:Vec3, grounded:boolean, enabled:boolean, sleeping:boolean, support:string|null, frame?:string|null, movement?:Movement, wheels?:WheelContact[], navigation?:NavigationTrack }
interface RouteTicket { meshRevision:string, navigationRevision:string, profile:string, actor?:string, cells:number[], links:Record<string,number>, to:Vec3 }
interface RouteLink { index:number, id:string, kind:"passage"|"door"|"platform", body:string|null, reverse:boolean, ride:{board:Vec3,exit:Vec3,tolerance:number}|null }
interface RouteInfo { from:Vec3, to:Vec3, budget:number, expansions:number, visited:number, blockers:Obstruction[], meshRevision:string, navigationRevision:string, profile:string, actor:string|null, units:"m", controllerVerified:false }
type RouteResult = RouteInfo & ({status:"ready",reachable:true,path:Vec3[],polygons?:number[],via:RouteLink[],ticket:RouteTicket,cost:number} | {status:"blocked",reachable:false,reason:string,blocked:Obstruction} | {status:"budget",reachable:null,reason:"expansionLimit"})
interface RouteCheck { valid:boolean, changed:boolean, meshRevision:string, navigationRevision?:string, fromIndex?:number, invalidatedAt?:number|null, reason:string|null, blocked?:Obstruction|null }
interface AtmosphereSample { from:Vec3, to:Vec3, tick:number, sample:{wind:number,clouds:number,rain:number,snow:number}, altitudeM:number, solar:Vec3, lunar:Vec3, primary:"sun"|"moon",shadowDirection:Vec3,direct:Vec3,ambientGain:number,solarVisibility:number,phase:number,moonVisibility:number,solarDepth:Vec3,solarTransmission:Vec3,aerial:[number,number,number,number],clearDepth:number,clearTransmittance:number,transmittance:number }
type SpotsTargetRef = Vec3 | Target
type SpotsGenerator =
  | {kind:"navRing", center?:SpotsTargetRef, minRadius?:number, maxRadius:number, rings?:number, spokes?:number, snapToNav?:boolean, snapRadius?:number, startAngleDeg?:number}
  | {kind:"navGrid", center?:SpotsTargetRef, halfExtent:number, spacing?:number, snapToNav?:boolean, snapRadius?:number}
  | {kind:"spots", tags?:string[], unclaimed?:boolean, includeOwned?:boolean, owner?:string, maxDistance?:number, requireNavValid?:boolean}
  | {kind:"actors", tag?:string, team?:string, excludeSelf?:boolean, maxDistance?:number, includeHidden?:boolean}
type SpotsCriterion =
  | {kind:"reachable", name?:string, from?:SpotsTargetRef, maxCost?:number, filter?:boolean, weight?:number}
  | {kind:"pathCost", name?:string, from?:SpotsTargetRef, min?:number, max?:number, prefer?:number, filter?:boolean, weight?:number}
  | {kind:"coverFrom", name?:string, from?:SpotsTargetRef, fromList?:SpotsTargetRef[], any?:boolean, offset?:number, targetOffset?:number, layer?:number, mask?:number, terrain?:boolean, filter?:boolean, weight?:number}
  | {kind:"lineOfSight", name?:string, to:SpotsTargetRef, want?:boolean, offset?:number, targetOffset?:number, layer?:number, mask?:number, terrain?:boolean, filter?:boolean, weight?:number}
  | {kind:"exposure", name?:string, min?:number, max?:number, prefer?:number, offset?:number, filter?:boolean, weight?:number}
  | {kind:"distance", name?:string, to?:SpotsTargetRef, min?:number, max?:number, prefer?:number, planar?:boolean, filter?:boolean, weight?:number}
  | {kind:"facing"|"dot", name?:string, of?:Target, to?:SpotsTargetRef, direction?:Vec3, min?:number, max?:number, prefer?:number, planar?:boolean, filter?:boolean, weight?:number}
  | {kind:"spacing", name?:string, team?:string, tag?:string, includeClaimedSpots?:boolean, min?:number, max?:number, prefer?:number, planar?:boolean, filter?:boolean, weight?:number}
interface SpotsQuery {
  type:"spots", actor?:Target, origin?:Vec3, from:SpotsGenerator, criteria?:SpotsCriterion[],
  limit?:number, maxCandidates?:number, navProfile?:string, navBudget?:number, eyeHeight?:number, includeRejected?:boolean
}
interface SpotsCriterionScore { name:string, kind:string, passed:boolean, score:number, weighted:number, raw?:number, blocker?:string, nearest?:string }
interface SpotsCandidate {
  rank:number, id?:string, owner?:string, position:Vec3, facing?:Vec3, tags?:string[],
  claimed?:number, capacity?:number, available?:number, score:number, breakdown:SpotsCriterionScore[]
}
interface SpotsRejected { id?:string, position:Vec3, reason:string, breakdown:SpotsCriterionScore[] }
interface SpotsReport {
  type:"spots", origin:Vec3, evaluated:number, passed:number, returned:number,
  expansions:number, rays:number, budgetExhausted:boolean, candidates:SpotsCandidate[], rejected?:SpotsRejected[]
}
type SceneQuery =
  | {type:"atmosphere",point:Vec3,to?:Vec3}
  | {type:"ray", origin:Vec3, direction:Vec3, distance:number, filter?:SceneFilter}
  | {type:"overlap", shape:SceneShape, translation:Vec3, rotation?:Quat, filter?:SceneFilter}
  | {type:"sweep", shape:SceneShape, translation:Vec3, rotation?:Quat, displacement:Vec3, filter?:SceneFilter}
  | {type:"terrain", point:[number,number]}
  | {type:"water", point:Vec3}
  | {type:"previewMove", actor:Target, value:CharacterMove}
  | ({type:"route", to:Vec3, profile?:string, budget?:number, polygons?:boolean} & ({actor:Target,from?:never} | {from:Vec3,actor?:never}))
  | {type:"routeCheck", ticket:RouteTicket, fromIndex?:number}
  | {type:"bone", actor:Target, bone:string}
  | {type:"hitRegions", actor:Target}
  | SpotsQuery
type SceneReply<Q> = Q extends readonly SceneQuery[] ? { [I in keyof Q]:SceneReply<Q[I]> }
  : Q extends {type:"atmosphere"} ? AtmosphereSample
  : Q extends {type:"terrain"} ? TerrainSample : Q extends {type:"water"} ? WaterSample|null
  : Q extends {type:"previewMove"} ? Movement : Q extends {type:"route"} ? RouteResult
  : Q extends {type:"routeCheck"} ? RouteCheck
  : Q extends {type:"bone"} ? BoneTransform|null : Q extends {type:"hitRegions"} ? PosedHitRegion[]
  : Q extends {type:"spots"} ? SpotsReport : SceneHit[]
/** Spot cone angles are half angles in degrees. The default local axis is [0,0,-1]. */
interface LightSpot { direction?:Vec3, inner:number, outer:number }
/** Emitter size in metres. A rect spans local X by Y and emits towards local -Z. */
type LightSource = {kind:"sphere",radius:number}|{kind:"rect",width:number,height:number}|{kind:"tube",length:number,radius?:number}
/** Set point to true to clear an existing cone and source to null to return to a point. Shadow mode is fixed by the authored Light. */
type LightEdit = { color?:string, radius?:number, lumens?:number, scattering?:number, source?:LightSource|null, flicker?:LightFlicker|null }
/** Unsteady like a fire: `amount` of its lumens (0–1) up and down, `rate` times a second, up to `sway` metres from its place. */
type LightFlicker = { amount:number, rate:number, sway?:number }
  & ({ point?:boolean, spot?:never } | { point?:false, spot:LightSpot })
/** The rate (particles born per second, 0 to stop), color, size and speed of an existing emitter can change at runtime; authored Emitter.simulation fields (including opt-in GPU particle simulation) are configured via scene.patch.
 * size (0.01 to 100, default 1) multiplies the radius and spawn volume, and speed (0 to 100, default 1) the launch velocity, spread and outward speed, of the particles born from then on. Both need a simulation. */
interface EmitterEdit { color?:string, rate?:number, size?:number, speed?:number }
interface EmitterCollision { floor?:number, restitution?:number, extinguishInWater?:boolean }
/** 3D divergence-free curl-noise turbulence acceleration for stateful GPU particles. */
interface EmitterTurbulence { strength?:number, frequency?:number, scrollSpeed?:number }
/** Opt-in 3D scene collision (against the scene BoxProxy BVH and/or Reverse-Z depth buffer). */
interface EmitterSceneCollision { enabled?:boolean, friction?:number, restitution?:number, depthBuffer?:boolean, radiusScale?:number }
/** Point or vortex force center for stateful GPU particles. */
interface EmitterAttractor { center?:Vec3, strength?:number, radial?:number, swirl?:number, axis?:Vec3, radius?:number, local?:boolean }
/** Velocity-stretched sparks (segments === 1) or connected multi-segment 3D ribbons (segments 2..16). */
interface EmitterRibbon { enabled?:boolean, width?:number, segments?:number, stretch?:number }
/** Secondary impact burst emitter triggered via GPU atomic sub-spawn on collision or water entry. */
/** Frames of a film on one surface, in rows from the top left. Any number of emitters may play one. */
interface EmitterSheet {
  /** Asset ID of the surface. */
  surface:string,
  /** Cells across and down, default 8 by 8. */
  columns?:number, rows?:number,
  /** Cells in use, default all. */
  frames?:number,
  /** Seconds one run takes. Default 0, the particle's lifetime. */
  seconds?:number,
  /** How much the film slows toward its end, as an exponent: 1 (default) is even, 2 starts at twice the pace and comes to rest. Not with loop. */
  ease?:number,
  /** Start over at the end instead of holding the last frame. */
  loop?:boolean,
  /** Begin each particle at a random frame. */
  randomStart?:boolean,
  /** Blend each frame into the next. Default true. */
  blend?:boolean,
  /** Mirror a random half of the particles left to right. */
  mirror?:boolean,
  /** Greatest random turn at birth, either way, in radians. Default 0, upright. */
  turn?:number,
  /** Where on the frame the particle sits, from its lower edge (0) to its upper one (1). Default 0.5. */
  foot?:number,
  /** Metres over which it fades into geometry behind it. Default 0, by its size. */
  soft?:number,
  /** Shares of the lifetime spent fading in and out. Default [0,0.2]. */
  fade?:Vec2,
  /** For a film shot through a lens that pulls back: width of the first frame as a share of radius, and the exponent with which it grows. Default [1,1]. */
  zoom?:Vec2,
  /** How far a full value of the surface's normal map moves a frame on toward the next while they blend, as a share of the frame. Default 0, no such map. */
  motion?:number,
  /** Read the frames as gas that the scene lights: red is sunlight reaching it, blue light from the sky, metallic its heat, alpha how much it hides. */
  gas?:boolean,
  /** With gas: the sun of the film stood to its right, not its left. The picture is mirrored to agree with the scene's sun. */
  sunRight?:boolean,
  /** With gas: the surface's roughness says how bright the fire is at each place, and metallic only which colour it has. */
  fireMap?:boolean,
  /** With gas: never mirrored, for a film that fits one side of a thing beside it, such as smoke from a window. */
  oneSided?:boolean,
  /** With gas: brightness of what is hot, default 5. */
  fire?:number,
  /** With gas: colour of what is hot, default "#ff7e23". */
  fireColor?:string
}
interface EmitterSubEmitter { burstCount?:number, spread?:number, speed?:number, color?:string, lifetime?:number, radius?:number, onCollision?:boolean, onWater?:boolean }
/** Authored Emitter.simulation schema (component.Emitter). Setting gpuSim, turbulence, collideScene, attractor, ribbon or subEmitter opts into the presentation-only stateful GPU compute path without affecting deterministic 60 Hz gameplay digests. */
interface EmitterSimulation {
  /** "world" leaves particles where they were born and turns velocity, spread and volume with the emitter. "local" (default) keeps world axes and carries live particles along with the emitter. */
  space?:"local"|"world",
  /** Particles alive at once, default 256. */
  capacity?:number,
  /** Particles born at once when a pulse starts, on top of the rate: when rate goes from 0 to above 0, or the emitter enters with its rate set. At most capacity, default 0. */
  burst?:number,
  /** Seconds, default 3. */
  lifetime?:number,
  /** Seconds after the game starts before the first birth. */
  start?:number, seed?:number,
  /** At birth, in m/s. Default [0,2,0]. */
  velocity?:Vec3,
  /** Random addition to velocity, plus or minus m/s on each axis. Default [0.6,0.5,0.6]. */
  spread?:Vec3,
  /** Half extents of the birth box in metres. */
  volume?:Vec3,
  /** Speed at birth away from the emitter's upright axis, in m/s. Births then fill a disc of volume, not a box, so a burst leaves as a ring. Default 0. */
  outward?:number,
  /** m/s² in world axes. Gravity is [0,-9.81,0], the default none. */
  acceleration?:Vec3,
  /** Horizontal damping per second. */
  drag?:number,
  /** How strongly the weather's wind carries particles, a multiplier. Default 0.5. */
  wind?:number,
  /** Share of opacity lost in rain, 0 to 1. */
  rain?:number,
  /** Metres at birth and at the end of life. */
  radius?:Vec2,
  /** How far a particle's size may lie from radius, either way, as a share of it. 0 to 0.95, default 0. */
  sizeSpread?:number,
  opacity?:number,
  /** Radians per second. */
  spin?:number,
  /** Height over width. */
  aspect?:number,
  collision?:EmitterCollision,
  /** Light every sprite, including ribbon trails and subEmitter bursts, with the scene's sun, sky and lamps instead of its own brightness. Default false. */
  sceneLight?:boolean,
  /** Play a film on every particle, from its own birth. Drawn from back to front. */
  sheet?:EmitterSheet,
  gpuSim?:boolean, turbulence?:EmitterTurbulence, collideScene?:EmitterSceneCollision,
  attractor?:EmitterAttractor, ribbon?:EmitterRibbon, subEmitter?:EmitterSubEmitter
}
interface LightSnapshot {
  color:string, radius:number, lumens:number, scattering?:number,
  spot?:Required<LightSpot>, source?:LightSource, emissive?:string, flicker?:LightFlicker
}
type EmitterSnapshot = Required<EmitterEdit>
interface TransformSnapshot {
  translation:Vec3, rotation:Quat, scale:Vec3,
  local?:{translation:Vec3,rotation:Quat,scale:Vec3}
}
interface VisualSnapshot {
  clip:string|null, seconds:number, tint:Vec3, visible:boolean, emission:number, opacity:number, sortOffset?:number,
  roughness?:number, metallic?:number, wetness?:number, wetnessDirect?:boolean,
  layerBlend?:number, layerBlendOffset?:number,
  materials?:Record<string,MaterialOverrideSnapshot>
}
interface DriverSnapshot { data:unknown }
interface AnimationSnapshot { animation?:Data, markers?:string[], rootDelta?:Vec3 }
/** Built-in components readable via c.read(target, key). Author Decal via scene.patch and animate it via ActorChange (translation, rotation, scale, visible, opacity). */
type ComponentValue<K extends string> = K extends "Transform" ? TransformSnapshot|null
  : K extends "Body" ? BodySnapshot|null
  : K extends "Visual" ? VisualSnapshot|null
  : K extends "Light" ? LightSnapshot|null
  : K extends "Emitter" ? EmitterSnapshot|null
  : K extends "Driver" ? DriverSnapshot|null
  : K extends "Animation" ? AnimationSnapshot|null
  : unknown
type TransitionMode = "blend"|"inertialize"
interface LocomotionRequest {
  enabled?:boolean, mode?:"match"|"graph"|"manual", velocity?:Vec3, facing?:[number,number],
  path?:[[number,number],[number,number],[number,number]], action?:string, normal?:Vec3, grounded?:boolean,
  plant?:number, toePlant?:number, interval?:number, fade?:number, transitionMode?:TransitionMode,
  minRate?:number, maxRate?:number, stepHeight?:number, maxPin?:number, maxSlide?:number, maxDrop?:number, slopeLimit?:number
}
interface AnimationGraphEnter { state:string, blend?:number, offset?:number, mode?:TransitionMode }
interface AnimationGraphRequest {
  enabled?:boolean, id?:string, set?:Record<string,boolean|number>, fire?:string[],
  enter?:string|AnimationGraphEnter, reset?:boolean
}
interface FbikEffector {
  node:string, chainRoot?:string, target:Vec3, rotation?:Quat, pole?:Vec3,
  weight?:number, rotationWeight?:number, pull?:number, priority?:number
}
interface BoneLimit {
  node:string, swing?:number, twistAxis?:Vec3, twist?:[number,number],
  hingeAxis?:Vec3, hinge?:[number,number], stiffness?:number
}
type FbikRequest = { enabled:false } | {
  enabled?:true, root:string, effectors:FbikEffector[], limits?:BoneLimit[],
  iterations?:number, damping?:number, pelvisShift?:number, pelvisTwist?:number,
  weight?:number, tolerance?:number
}
type RigConstraintTarget = Vec3 | { node:string, offset?:Vec3 }
type RigConstraint =
  | { type:"aim", node:string, target:RigConstraintTarget, axis?:Vec3, upAxis?:Vec3, worldUp?:Vec3, limit?:number, weight?:number }
  | { type:"parentSpace", node:string, parent:string, offsetTranslation?:Vec3, offsetRotation?:Quat, translate?:boolean, rotate?:boolean, scale?:boolean, weight?:number }
  | { type:"twist", node:string, source:string, axis?:Vec3, factor?:number, additive?:boolean, weight?:number }
  | { type:"copyTransform", node:string, source:string, space?:"local"|"model", translate?:boolean, rotate?:boolean, scale?:boolean, additive?:boolean, weight?:number }
  | { type:"clamp", node:string, minTranslation?:Vec3, maxTranslation?:Vec3, minScale?:Vec3, maxScale?:Vec3, maxSwing?:number, twistAxis?:Vec3, twist?:[number,number], weight?:number }
interface ExpressionInput { source:string, from?:number, to?:number, curve?:"linear"|"smooth"|"square"|"cube" }
interface MorphDrive { node?:string, target:string, weight?:number, additive?:boolean }
interface JointDrive { node:string, translation?:Vec3, rotation?:Quat, scale?:Vec3 }
interface ExpressionRule {
  name:string, inputs:ExpressionInput[], combine?:"multiply"|"min"|"max"|"sum",
  gain?:number, clamp?:[number,number], morphs?:MorphDrive[], joints?:JointDrive[]
}
interface ExpressionsRequest { enabled?:boolean, controls?:Record<string,number>, rules?:ExpressionRule[], useRig?:boolean }
type RagdollRegion = "pelvis"|"spine"|"chest"|"head"|"upperArm"|"forearm"|"hand"|"thigh"|"shin"|"foot"
interface RagdollBone { node:string, rotation:Quat, translation?:Vec3 }
interface RagdollDriveParams { frequency?:number, dampingRatio?:number, maxAcceleration?:number }
interface RagdollDriveProfile extends RagdollDriveParams {
  regions?:Partial<Record<RagdollRegion,RagdollDriveParams>>, bones?:Record<string,RagdollDriveParams>
}
interface RagdollBlendWeights {
  default?:number, regions?:Partial<Record<RagdollRegion,number>>, bones?:Record<string,number>
}
interface RagdollImpactTrigger {
  impulse:number, regions?:RagdollRegion[], bones?:string[], blendIn?:number,
  drive?:RagdollDriveProfile, weights?:RagdollBlendWeights, impulseScale?:number
}
interface RagdollGetUp { node:string, axis?:Vec3, spine?:Vec3, up?:string, down?:string }
interface RagdollRequest {
  active?:boolean, bones?:RagdollBone[], blendIn?:number, blendOut?:number, getUp?:RagdollGetUp,
  drive?:RagdollDriveProfile|null, weights?:RagdollBlendWeights,
  impactTrigger?:RagdollImpactTrigger|null, enabled?:boolean
}
interface AnimationChange {
  fade?:number, fadeMode?:TransitionMode, rate?:number, locomotion?:LocomotionRequest,
  graph?:AnimationGraphRequest,
  layers?:{clip:string,seconds?:number,speed?:number,looping?:boolean,weight?:number,additive?:boolean,mask?:string}[],
  look?:{node:string,axis?:Vec3,target?:Vec3,weight?:number,limit?:number}[],
  ik?:{root:string,joint:string,end:string,target?:Vec3,pole?:Vec3,weight?:number}[],
  fbik?:FbikRequest,
  constraints?:RigConstraint[],
  morphs?:{node:string,target:string,weight:number,mix?:number}[],
  expressions?:ExpressionsRequest,
  ragdoll?:RagdollRequest
}
type ShadingFamily = "standard"|"clearcoat"|"glass"|"skin"|"hair"|"fabric"|"foliage"|"eye"
/** Optional composable top dielectric clearcoat slab over any base shading family. */
interface CoatSlab { weight?:number, roughness?:number, ior?:number, tint?:Vec3, normalScale?:number }
/** Optional composable Charlie micro-fibre fuzz / sheen slab over the base slab and beneath any top coat. */
interface SheenSlab { weight?:number, roughness?:number, color?:Vec3 }
type BlendMaskMode = "scalar"|"height"|"slope"|"heightSlope"|"vertexR"|"noise"
/** Procedural or height-aware blend mask controlling secondary material slab coverage. */
interface BlendMask { mode?:BlendMaskMode, contrast?:number, slopeBias?:number, slopeSharpness?:number, heightBias?:number }
/** Authored Visual.shading / model material shading declaration with composable Substrate slabs and micro-displacement. */
interface Shading {
  family:ShadingFamily, weight?:number, roughness?:number, ior?:number,
  iris?:number, depth?:number, skinSpecular?:number,
  coat?:CoatSlab, sheen?:SheenSlab, blendMask?:BlendMask,
  displacementScale?:number, displacementFrequency?:number,
  /** Standard only: metal keeps no matte light, as real metal. */
  conductor?:boolean,
  /** False keeps these pieces out of every shadow map. */
  castsShadow?:boolean
}
/** Runtime per-material-slot patch accepted by ActorChange.materials. Pass null on a field to clear it back to authored defaults. */
interface MaterialOverride {
  tint?:Vec3|string|null, emission?:number|null, emissionColor?:Vec3|string|null, opacity?:number|null,
  roughness?:number|null, metallic?:number|null, wetness?:number|null, wetnessDirect?:boolean|null,
  layerBlend?:number|null, layerBlendOffset?:number|null,
  uvOffset?:[number,number]|null, uvScale?:[number,number]|null,
  renderTarget?:string|null,
  /** Top clearcoat slab weight override in [0, 1]. */
  coatWeight?:number|null,
  /** Top clearcoat slab roughness override in [0, 1]. */
  coatRoughness?:number|null,
  /** Fuzz / sheen slab weight override in [0, 1]. */
  sheenWeight?:number|null,
  /** Fuzz / sheen slab roughness override in [0, 1]. */
  sheenRoughness?:number|null
}
/** Committed per-material-slot runtime overrides read from ActorSnapshot.materials or VisualSnapshot.materials. */
interface MaterialOverrideSnapshot {
  tint?:Vec3, emission?:number, emissionColor?:Vec3, opacity?:number,
  roughness?:number, metallic?:number, wetness?:number, wetnessDirect?:boolean,
  layerBlend?:number, layerBlendOffset?:number,
  uvOffset?:[number,number], uvScale?:[number,number],
  renderTarget?:string,
  coatWeight?:number, coatRoughness?:number, sheenWeight?:number, sheenRoughness?:number
}
/** A way that the engine takes the actor along by itself. */
interface Flight {
  /** How long the whole way takes. */
  seconds:number,
  /** The four points of a cubic Bézier curve. Without them give a velocity. */
  curve?:[Vec3,Vec3,Vec3,Vec3], velocity?:Vec3, acceleration?:Vec3,
  /** Seconds that are already over. */
  at?:number, hold?:boolean,
  /** "way": +Z along the way, +Y up. "camera": +Y back along the way, +Z toward the camera. */
  face?:"way"|"camera",
  /** Radians a second about its own axes. */
  spin?:Vec3,
  /** Metres beside the way, in the frame of face "way". */
  offset?:Vec3,
  /** At the end hide the actor, put out its light and stop its emitter. */
  hide?:boolean
}
interface ActorChange {
  light?:LightEdit, emitter?:EmitterEdit,
  /** `null` ends a flight, `{hold}` stops it for a while. */
  flight?:Flight|{hold:boolean}|null,
  mass?:number, inertia?:Vec3, inertiaOrientation?:Quat, centerOfMass?:Vec3, massProperties?:MassProperties,
  navigate?:NavigationGoal, translation?:Vec3, rotation?:Quat, scale?:Vec3, snap?:boolean, enabled?:boolean, frame?:string|null,
  visible?:boolean, sectionMask?:number, clip?:string, seconds?:number, animation?:AnimationChange, tint?:Vec3|string, emission?:number, opacity?:number,
  /** Metres added to the distance by which see-through pieces are sorted. Below 0 the actor draws later, over things that stand nearer. */
  sortOffset?:number,
  /** Draw local XY toward the camera. Anchor and sortCenter are local Y, roll is in radians, clearances in metres. Clear with null. */
  billboard?:{axis?:Vec3,anchor?:number,roll?:number,clearance?:number,sortCenter?:number,sortClearance?:number}|null,
  roughness?:number|null, metallic?:number|null, wetness?:number|null, wetnessDirect?:boolean|null, layerBlend?:number|null, layerBlendOffset?:number|null,
  materials?:Record<string,MaterialOverride|null>,
  velocity?:Vec3, angularVelocity?:Vec3, impulse?:Vec3, force?:Vec3, torque?:Vec3, actions?:BodyAction[]
}
interface TimerEvent { owner:string, key:string, due:number, interval:number, data:unknown }
interface Message { name:string, source:string, target:string, sender:Handle|null, data:unknown, tick:number, sequence:number }
interface Contact {
  a:string, b:string, me?:Handle, other?:Handle|null, otherId?:string, layer?:number, sensor:boolean,
  point:Vec3, normal:Vec3, phase:"begin"|"stay"|"end", impulse:number, penetration:number,
  tangentImpulse?:number, closingSpeed?:number, tangentSpeed?:number,
  partA?:number, partB?:number, surfaceA?:string, surfaceB?:string
}
/** A named physics joint at tick start. Angles are radians and lengths metres. */
interface JointReading { separation:number, enabled?:boolean, angle?:number, travel?:number, swing?:number, twist?:number }
interface JointSpring { stiffness?:number, damping?:number, rest?:number, maxForce?:number }
/** Deterministic record of a joint that exceeded its breakForce or breakTorque threshold on the prior tick. */
interface JointBreakEvent { id?:string, index:number, a:string, b:string, force:number, torque:number }
/** Fields to create, update, enable/disable, or break-configure a named joint. Pass null in changes.joints to remove. */
interface JointChange {
  a?:string, b?:string, anchorA?:Vec3, anchorB?:Vec3, kind?:Data, contacts?:boolean,
  enabled?:boolean, breakForce?:number|null, breakTorque?:number|null,
  motorSpeed?:number, maxTorque?:number, maxForce?:number, limits?:[number,number]|null, spring?:JointSpring|null,
  swing?:number, twist?:[number,number]|null, target?:Quat|null, distance?:number, length?:number
}
type SoundBus = "music"|"ambient"|"effects"|"dialogue"|"ui"
interface SoundDistance { model?:"range"|"inverse"|"linear"|"exponential", min?:number, max?:number, rolloff?:number }
interface SoundSpatial {
  panning?:"binaural"|"pan", distance?:SoundDistance, air?:number, doppler?:number,
  occlusion?:number, reverb?:number
}
interface SoundCue {
  cue?:string, id?:string, event?:string, sample?:number, offsetSamples?:number,
  instance?:string, stop?:string, move?:string, parameter?:string, value?:number,
  action?:"play"|"stop"|"pause"|"resume"|"seek"|"rate", sourceSample?:number, loop?:boolean, rate?:number,
  gain?:number, pitch?:number, range?:number, priority?:number, bus?:SoundBus,
  at?:Vec3, velocity?:Vec3, spatial?:SoundSpatial,
  [key:string]:unknown
}
interface SoundCursor {
  instance:string, cue:string, tick:number, sourceSample:number, sourceFraction:number, sampleRemainder:number,
  sourceRate:number, frames:number, rate:number, generation:number, revision:number, loop:boolean,
  status:"playing"|"paused"|"ended"|"stopped", playing:boolean, paused:boolean, ended:boolean, frozen:boolean,
  gain:number, at?:Vec3, bus?:SoundBus
}
interface BatchFrame extends Pick<GameplayCalls,"span"|"gauge"|"counter"|"track"|"scene"|"query"|"soundCursor"|"soundClock"|"soundValue"|"sequence"> {
  tick:number, seat:number, dt:number, seed:number, input:Record<string,number>
}
interface Weather {
  rain:number, snow:number, clouds:number, lightning:number, wind:number, fog:number, sun:Vec3,
  sunStrength:number, exposure:number, wetness?:number, snowCover?:number
}
/** World timer, message and reload callbacks receive this context. Only step receives the full scene snapshot. */
interface GameContext extends GameplayCalls, BatchFrame {
  owner:string, version:number, fromVersion:number, state:Data, results:Data, timers:TimerEvent[],
  due:TimerEvent[], messages:Message[], pressed:Record<string,boolean>, released:Record<string,boolean>, weather:Weather,
  /** When in the tick an action began, from 0 to 1. Only there if the platform measured one. */
  subtick?:Record<string,number>
}
interface NpcPolicyCursor {
  policy:string, mode:string, since:number, ticksInMode:number, serial:number,
  previousMode?:string, reason?:string, score?:number, cooldowns:Record<string,number>,
  scores?:Record<string,number>, data?:unknown
}
interface NpcClaimedSpot {
  spot:string, owner?:string, position:Vec3, facing:Vec3, tags?:string[],
  priority?:number, claimedAt:number, expires?:number, snapped:boolean, navValid:boolean
}
interface NpcClaimHolder { spot:string, holder:Handle, priority?:number, claimedAt:number, expires?:number }
interface NpcResolvedSpot {
  id:string, owner?:string, position:Vec3, facing:Vec3, tags?:string[],
  capacity:number, claimed:number, available:number, holders:NpcClaimHolder[],
  enabled:boolean, active:boolean, snapped:boolean, navValid:boolean
}
interface NpcObservation {
  profile:string, team?:string, sense:boolean, decide:boolean, senseTick:number|null,
  visible:Data[], proximity:Data[], heard:Data[], facts:Record<string,Data>,
  policy?:NpcPolicyCursor, claims:NpcClaimedSpot[]
}
interface BehaviorContext extends GameContext {
  id:string, binding:string, me:Handle, params:Data, started:boolean, active:boolean, enabled:boolean,
  scheduled:boolean, contacts:Contact[], markers:string[], level?:Data, npc?:NpcObservation
}
/** Actor projections can omit pose and component fields. Write intents belong in ActorChange. */
type ActorSnapshot = Data & Partial<BodySnapshot> & {
  handle:Handle, tags:string[], layer:number, components:Data, data?:unknown,
  translation?:Vec3, rotation?:Quat, scale?:Vec3, visible?:boolean, sectionMask?:number, clip?:string|null, seconds?:number,
  tint?:Vec3, emission?:number, opacity?:number, sortOffset?:number,
  roughness?:number, metallic?:number, wetness?:number, wetnessDirect?:boolean, layerBlend?:number, layerBlendOffset?:number,
  materials?:Record<string,MaterialOverrideSnapshot>,
  light?:LightSnapshot, emitter?:EmitterSnapshot,
  animation?:Data, clipDuration?:number, clipTime?:number, clipEnded?:boolean, rootDelta?:Vec3, markers?:string[]
}
interface RuntimeTrigger {
  name:string, source:"host"|"script"|"sequence", tick:number, count:number, detail?:unknown, skipped?:boolean
}
/** Quantized 6DoF rigid pose in the active WebXR reference space (metres, unit quaternion XYZW). */
interface XrPose { position:Vec3, orientation:Quat }
interface XrAimPose extends XrPose { direction:Vec3 }
interface XrHeadPose extends XrPose { forward:Vec3 }
/** Articulated WebXR hand joints and deterministic pinch reading (0..1). */
interface XrHand { wrist:XrPose, thumbTip:XrPose, indexTip:XrPose, pinch:number, pinching:boolean }
interface XrControllerEdges { select:boolean, squeeze:boolean, pinch:boolean, primary:boolean, secondary:boolean }
interface XrController {
  aim?:XrAimPose, grip?:XrPose, trigger:number, squeeze:number, thumbstick:[number,number],
  buttons:number, select:boolean, squeezePressed:boolean,
  pressed:XrControllerEdges, released:XrControllerEdges, hand?:XrHand
}
/** Deterministic committed WebXR input snapshot for the current tick. */
interface XrFrame {
  active:boolean, space:"local"|"local-floor", yawOffset:number,
  head?:XrHeadPose, left?:XrController, right?:XrController
}
interface RumbleRequest {
  seat?:number, hand?:"left"|"right"|"both", strong?:number, weak?:number, ticks:number
}
interface SeatView { eye:Vec3, target:Vec3, fov:number, roll?:number, cut?:boolean, nearMeters?:number, farMeters?:number, viewmodelFov?:number, viewmodelNearMeters?:number, viewmodel?:boolean }
interface RenderTargetChange {
  active?:boolean, eye?:Vec3, target?:Vec3, fov?:number, roll?:number, cut?:boolean,
  nearMeters?:number, farMeters?:number, exposure?:number, every?:number, refresh?:boolean
}
type ProgressSections=Record<string,{version:number,data:Data}>
interface StoredProgress { format:number, serial:number, sections:ProgressSections, resumed?:boolean }
/** The sequence that plays, at the start of this tick. */
interface SequenceState {
  name:string, shot:string, frame:number, frames:number, seconds:number, duration:number, speed:number,
  canSkip:boolean, holdsInput:boolean,
  /** With `skipBy` "majority" or "all": the seats that want to skip, how many seats have a player, and how many votes it takes. */
  skipVotes?:{seats:number[], of:number, needed:number}
}
/** `skipped` marks what the player didn't get to see. A stop gives no end. */
interface SequenceEvent {
  type:"start"|"marker"|"skip"|"stop"|"end", name:string, frame:number, label?:string, skipped?:boolean
}
/** Blends and `prepare` count in ticks, up to 600. `skip` is true for the command alone, or the control that skips as well. `skipBy` says how many players must press that control. */
interface SequenceOptions {
  speed?:number, blendIn?:number, blendOut?:number, holdInput?:boolean, skip?:boolean|string, skipBy?:"one"|"majority"|"all", prepare?:number
}
interface GameFrame extends GameContext {
  actors:Record<string,ActorSnapshot>, contacts:Contact[], hits:Data, uiEvents?:Data[], progress?:StoredProgress,
  joints?:Record<string,JointReading>, jointBreaks?:JointBreakEvent[],
  /** Only without the SDK. With it, call `sequence()` and listen with `onSequence`. */
  sequenceState?:SequenceState, sequenceEvents?:SequenceEvent[],
  params?:Data, triggers?:RuntimeTrigger[], xr?:XrFrame,
  noise:number, level?:Data, npc?:{agents:Record<string,NpcObservation>,sense:string[],decide:string[],spots?:Record<string,NpcResolvedSpot>}
}
interface DisplayGrade {
  curve?:"film"|"neutral"|"linear", stops?:number, whiteBalance?:Vec3,
  contrast?:number, saturation?:number, lift?:Vec3, gain?:Vec3, gamma?:number,
  bloom?:number, bloomThreshold?:number, sharpen?:number, vignette?:number, grain?:number,
  autoExposure?:{key?:number, minExposure?:number, maxExposure?:number, speed?:number},
  motionBlur?:{shutterAngle?:number, maxRadiusPx?:number}
}
interface LensOptics {
  focusMeters:number, aperture:number, sensorHeightMm?:number, maxRadiusPx?:number,
  blades?:number, shutterAngle?:number
}
interface LevelCarry {
  entities?:string[], state?:string[], camera?:boolean, weather?:boolean, worldTimers?:boolean,
  worldStreams?:boolean, extensions?:string[], rebase?:boolean
}
type LevelChange = { cancel:boolean } | {
  to:string, carry?:LevelCarry, place?:Record<string,{translation?:Vec3,rotation?:Quat,stop?:boolean}>, leadTicks?:number
}
interface NpcChanges {
  write?:{agent:string,key:string,value:unknown,ttl?:number,confidence?:number,subject?:Target}[]
  forget?:{agent:string,key:string}[]
  share?:{agent:string,key:string,to:string|string[]}[]
  sounds?:{category:string,source?:string,origin?:Vec3,intensity?:number,range?:number}[]
  decisions?:{agent:string,selected:string,reason?:string,inputs?:Data,
    conditions?:{name:string,passed:boolean,value?:unknown,expected?:unknown}[],
    rejected?:(string|{name:string,reason:string})[]}[]
  claims?:{agent:string,spot:string,priority?:number,leaseTicks?:number,preempt?:boolean}[]
  releases?:{agent:string,spot?:string}[]
}
/** Optional presentation-only spring arm for the spatial gameplay camera. */
interface CameraArm {
  radius?:number, padding?:number, minimum?:number, returnHalfLife?:number, ignore?:string,
  /** Optional seconds of static mesh anticipation during steady tracking (0–0.3). */
  lookAhead?:number,
  /** Up to eight world [x, y, z, radius] spheres. Margin is per viewport edge. */
  subjects?:[number,number,number,number][], margin?:number,
  /** Widening requires explicit permission in vertical degrees. */
  maxFov?:number
}
/** "#rrggbb", "#rrggbbaa", or [r, g, b] / [r, g, b, a] with channels from 0 to 1. */
type DebugColor = string|[number,number,number]|[number,number,number,number]
/** Shared by every debug primitive. xray draws through scene geometry. */
interface DebugStyle { color?:DebugColor, xray?:boolean }
/**
 * Presentation-only debug primitives in world metres, replaced by every step.
 * Drawn only where the host enabled debug draw. Never saved, recorded or hashed.
 * Malformed entries are skipped. Widths and point sizes are pixels.
 */
interface DebugDraw {
  lines?:(DebugStyle&{from:Vec3,to:Vec3,width?:number})[],
  /** size is the full extent on each local axis. rotation is a quaternion XYZW. */
  boxes?:(DebugStyle&{center:Vec3,size:Vec3,rotation?:[number,number,number,number],width?:number})[],
  spheres?:(DebugStyle&{center:Vec3,radius:number,width?:number})[],
  points?:(DebugStyle&{at:Vec3,size?:number})[],
  /** Up to 64 printable ASCII characters. size is pixels per font cell, 1 to 6. */
  labels?:(DebugStyle&{at:Vec3,text:string,size?:number})[]
}
interface ActorBatch {
  ids:string[], translations?:Vec3[], rotations?:Quat[], scales?:Vec3[], visibles?:boolean[], sectionMasks?:number[], snap?:boolean
}
type DecalColor = string|[number,number,number]
interface RuntimeDecalSpec {
  id?:string, translation?:Vec3, rotation?:Quat, size:Vec3, color?:DecalColor,
  opacity?:number, shape?:"box"|"disc", edge?:number, roughness?:number, metallic?:number,
  normal?:number, emission?:number, texture?:string, emissive?:string,
  attach?:string, bone?:string, targetOnly?:boolean, localSpace?:boolean,
  ttlTicks?:number, fadeTicks?:number
}
interface RuntimeDecalPatch {
  translation?:Vec3, rotation?:Quat, size?:Vec3, color?:DecalColor,
  opacity?:number, shape?:"box"|"disc", edge?:number, roughness?:number|null, metallic?:number|null,
  normal?:number, emission?:number, texture?:string|null, emissive?:string|null,
  attach?:string|null, bone?:string|null, targetOnly?:boolean, localSpace?:boolean,
  ttlTicks?:number|null, fadeTicks?:number|null
}
interface DecalChanges {
  clear?:boolean, remove?:string[], spawn?:RuntimeDecalSpec[], set?:Record<string,RuntimeDecalPatch>
}
/** A box that presses foliage with wind bend weights down to its underside. Visual only: no body or query sees it. */
interface BendPatch {
  /** Centre of the underside, in world space or in the space of `attach`. */
  translation?:Vec3, rotation?:Quat,
  /** Follow this actor. The leaves rise while it is hidden or gone. */
  attach?:string|null,
  /** Width, height above the underside and length in metres. A new volume needs it. */
  size?:Vec3,
  /** Metres outside the box over which the press fades. Default 0.15. */
  edge?:number, strength?:number,
  /** Bend weight from which a leaf goes all the way down. Default 0.1. */
  flex?:number,
  /** Seconds. Defaults 0.2 and 0.5. */
  easeIn?:number, easeOut?:number, active?:boolean
}
/** `set` adds or changes volumes by ID; an authored BendVolume has its entity's ID. At most 4096 at once, 64 of them drawn. */
interface BendChanges { clear?:boolean, remove?:string[], set?:Record<string,BendPatch> }
interface GameChanges {
  state?:Data, actors?:Record<string,ActorChange>, actorBatches?:ActorBatch[], joints?:Record<string,JointChange|null>, ui?:Data, debug?:DebugDraw|null, progress?:{sections:ProgressSections},
  materials?:Record<string,[number,number,number,number]|null>, passes?:Record<string,[number,number,number,number]|null>,
  decals?:DecalChanges|null, bends?:BendChanges|null,
  camera?:{eye:Vec3,target:Vec3,fov:number,roll?:number,focus?:number,probeTarget?:Vec3,nearMeters?:number,farMeters?:number,viewmodelFov?:number,viewmodelNearMeters?:number,viewmodel?:boolean,cut?:boolean,grade?:DisplayGrade,optics?:LensOptics,arm?:CameraArm},
  views?:SeatView[], renderTargets?:Record<string,RenderTargetChange>, rumble?:RumbleRequest[],
  sounds?:(string|SoundCue)[], weather?:Partial<Weather>&{durationTicks?:number,linear?:boolean,autoSurface?:boolean},
  events?:{kind:string,detail?:unknown}[], queries?:Data, finish?:{win:boolean,reason:string}|null,
  sequence?:(SequenceOptions&{play:string})|{skip:true}|{stop:true},
  level?:LevelChange, distant?:Record<string,"pause"|"resume"|"restart">,
  npc?:NpcChanges
}
interface GameModule {
  step(f:GameFrame):GameChanges | void
  onTimer?(c:GameContext, timer:TimerEvent):void
  onMessage?(c:GameContext, message:Message):void
  onSequence?(c:GameContext, event:SequenceEvent):void
  onReload?(c:GameContext):void
  migrate?(oldState:Data, fromVersion:number, version:number):Data
}
