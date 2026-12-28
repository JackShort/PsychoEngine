//! One source for search results, declarations, examples and rule recovery.
use serde_json::{Value,json};
use crate::{reference,registry};
use anyhow::Result;
use std::sync::LazyLock;
const DOOR:&str=include_str!("recipes/door.psy");
const CHECK:&str=include_str!("recipes/check-door.psy");
type Symbol=(&'static str,&'static str,&'static str,&'static str);
const SYMBOLS:&[Symbol]=&[
 ("span","<T>(name: string, work: () => T): T","Measure a synchronous workload on the host. Returns the workload result. Names up to 48 characters. Spans nest to depth 12.","c.span('perception',()=>c.query({tag:'visible'}))"),
 ("gauge","(name: string, value: number, unit?: string): void","Sample a numeric value on an instrumented invocation, with a stable unit. No observation is returned to gameplay.","c.gauge('pace',6,'m/s')"),
 ("counter","(name: string, delta?: number, unit?: string): void","Report a counter delta. Defaults to one count. The harness accumulates deltas for the selected range.","c.counter('contacts',c.contacts.length,'pairs')"),
 ("track","(name: string, value: string|number|boolean, unit?: string): void","Track a value or label of at most 96 bytes. Diagnostics are outside the save. Each invocation accepts 256 marks and 128 module/name pairs per recording window.","c.track('state',c.enabled)"),
 ("valid","(ref: Target): boolean","Test whether an ID or generation-checked reference still resolves. Check after destruction or pooling.","if (c.valid(c.state.target)) c.read(c.state.target, 'Body')"),
 ("ref","(target: Target): Handle","Resolve a live entity to an ID, world and generation. Stale references are rejected.","c.ref('traveler')"),
 ("draw","(stream?: string): number","Next deterministic per-binding random value in [0,1). The default stream is main. The cursor survives save and rewind.","c.draw('idle')"),
 ("read","<K extends string = string>(target: Target, component?: K): ComponentValue<K>","Read a component or actor from the committed input view. A missing or unreadable component gives null.","c.read(c.me, 'Transform')"),
 ("readMany","<K extends string = string>(targets: Target[], component?: K): ComponentValue<K>[]","Read the same field on a batch of live targets in the supplied order.","c.readMany(['left','right'], 'Plate')"),
 ("query","(filter?: Selection): SelectionResult","Select by component, tag, layer, bounds or distance in metres. Aggregate up to eight numeric paths before limiting the rows. A path like ['Body','velocity',1] selects Y velocity. Missing values have their own count. Default 64 rows, maximum 256, 16,384 visits per invocation.","c.query({near:[0,0,0], radius:4, has:['Transform'], aggregate:{height:['Transform','translation',1]}, limit:8})"),
 ("write","(target: Target, key: string, value: unknown): void","Validate a write to a built-in field group or an existing typed component at commit. A second writer for the same field fails the tick.","c.write(c.me, 'Visual', {opacity:0.75})"),
 ("add","(target: Target, key: string, value: unknown): void","Attach a custom component. Declare a schema and write permission. Fails if already present.","c.add(c.me, 'Charge', {value:1})"),
 ("remove","(target: Target, key: string): void","Remove an existing custom component. Built-in components remain fixed.","c.remove(c.me, 'Charge')"),
 ("change","(target: Target, patch: ActorChange): void","Set transform, visibility, animation, billboard (face the camera), sortOffset (metres for the order of see-through things), runtime material overrides (tint, emission, opacity, roughness, metallic, wetness, wetnessDirect, layerBlend, layerBlendOffset, materialParams, and per-slot materials.<slot>.params; pass null to restore authored values), light, emitter, body motion or a flight along a known way. Position is in metres, speed in m/s, rotation XYZW and animation time in seconds.","c.change(c.me,{translation:[0,1,0],roughness:0.2,materialParams:{pulse:0.8}})"),
 ("spawn","(pool: string, pose?: ActorChange, components?: Data): Handle","Allocate a prepared prefab slot. Returns a handle for messaging this tick. Live reads start next tick. Check available capacity before spawning.","c.spawn('afterimage',{translation:[1,0,0]})"),
 ("destroy","(target?: Target): void","Retire a controlled pool instance at commit. The default target is this behavior's owner. Old handles become stale.","c.destroy(c.me)"),
 ("enable","(target: Target, binding: string, enabled?: boolean): void","Enable or disable a binding. The value defaults to true. Activation hooks run at dispatch.","c.enable(c.me,'walk',false)"),
 ("schedule","(key: string, delayTicks: number, data?: unknown, intervalTicks?: number): void","Start or replace an owner-scoped timer. Delay 0–36,000 ticks at 60 Hz. Zero schedules the next tick. Interval defaults to zero for one shot. Payload up to 2 KiB, at most 1,024 timers.","c.schedule('close',120,{room:1})"),
 ("cancel","(key: string): void","Cancel this owner's timer. A cancellation records whether a timer existed.","c.cancel('close')"),
 ("send","(target: Target, name: string, data?: unknown, binding?: string): void","Send a schema-checked event to a binding or world for the next dispatch. Use a valid handle and matching publish and subscribe declarations.","c.send('world','weight',{player:true,copy:false})"),
 ("emit","(name: string, data?: unknown): void","Broadcast an SDK message to declared subscribers. Data defaults to null.","c.emit('expired')"),
 ("scene","<Q extends SceneQuery | readonly [SceneQuery, ...SceneQuery[]] | readonly SceneQuery[]>(query: Q): SceneReply<Q>","Read the committed physics, animated hit-region, bone, navigation and scored-spot view immediately. Use ray, sweep, overlap (pass filter.hitRegions:true for animated skeletal hitboxes and headshots), bone, hitRegions, terrain, water, atmosphere, controller previewMove, route, routeCheck or spots. Batches preserve order. Behaviors need Transform and Body reads, except terrain, atmosphere and bone samples which require only Transform. Up to 64 items per tick including request. Use change with navigate to follow a goal, then read Body.navigation for obstructions.","c.scene({type:'ray',origin:[0,1.6,2],direction:[0,0,-1],distance:40,filter:{ignore:c.me,hitRegions:true,limit:1}})"),
 ("plugin","(id: string): NativePlugin","Call a compiled plugin that the project enables with its configure command. Declare its ID in behavior.plugins when a behavior uses it. methods.name(args) runs a query on the state of the tick before. Command methods take (key,args) and answer in results[key] at the next tick. sdk.types lists the methods of each plugin.","c.plugin('ocean').methods.surface({point:[2,0,3]})"),
 ("request","(key: string, query: Data): void","Enqueue a physics, terrain, path, reachability, sight, route or scored spots request. Points are metres. Up to 64 requests per tick including scene. Read c.results[key] next tick.","c.request('cover',{type:'spots',actor:c.me,from:{kind:'spots',tags:['cover'],unclaimed:true},criteria:[{kind:'coverFrom',from:'player',filter:true}]})"),
 ("event","(kind: string, detail?: unknown): void","Append a game.* telemetry event. Limit 64 events per step and 1 KiB per payload.","c.event('opened',{entity:'door'})"),
 ("sound","(cue: string, options?: Data): void","Schedule an audible cue. Limit 32 sounds per tick, 512 bytes each. This is separate from NPC hearing.","c.sound('footstep',{gain:0.7})"),
 ("soundClock","(): { tick:number, sample:number, samplesPerTick:number, rate:number }","Return the simulation mix clock at the start of this tick. Schedule a cue or event with sample or offsetSamples.","const start=c.soundClock().sample"),
 ("soundValue","(name:string): number | null","Read a declared, smoothed global audio parameter at tick start.","const speed=c.soundValue('speed')"),
 ("soundParameter","(name:string, value:number, offsetSamples?:number): void","Set an audio parameter at a sample within this tick. A new ramp begins at the current smoothed value.","c.soundParameter('speed',0.75,110)"),
 ("soundEvent","(event:string, options?:Data): void","Trigger a declared layered event. Select variations when each layer is due. The last 128 explicit IDs are deduplicated.","c.soundEvent('step',{sample:c.soundClock().sample+900})"),
 ("stopSound","(instance:string, offsetSamples?:number): void","Stop a continuous graph instance at this sample offset. For a tracked finite clip use soundControl.","c.stopSound('motor',120)"),
 ("moveSound","(instance:string, at:[number,number,number], options?:{velocity?:[number,number,number], offsetSamples?:number}): void","Move a playing continuous graph instance. With graphMix.spatial it glides to the new place and its velocity sets the Doppler shift.","c.moveSound('motor',[4,1,0],{velocity:[6,0,0]})"),
 ("soundCursor","(instance: string): SoundCursor | null","Read a named sound in original source sample frames at this tick. Returns a fresh snapshot or null. See docs/sound-cursors.md.","const cursor=c.soundCursor('narrator')"),
 ("soundControl","(instance: string, action: 'pause'|'resume'|'stop'|'rate'|'seek', options?: Data): void","Control a tracked WAV or graph cue previously started by c.sound(cue,{instance}). Seek to a source sample frame or set a playback rate.","c.soundControl('narrator','seek',{sourceSample:22050})"),
 ("joint","(id: string): JointReading | null","Read a named physics joint as committed at tick start. separation is the anchor gap in metres and enabled reports whether it is active. A hinge adds angle, a slider travel and a cone-twist joint swing and twist, in radians or metres. See docs/physics.md.","const door=c.joint('door.hinge')"),
 ("tuneJoint","(id: string, patch: JointChange): void","Change joint-level properties (enabled, anchorA, anchorB, breakForce, breakTorque) or kind fields (motor, limits, spring, target) on a named joint before this tick's physics step. null removes an optional field. Requires Body write permission. A second writer for the same joint fails the tick.","c.tuneJoint('door.hinge',{motorSpeed:2,maxTorque:5,breakForce:400})"),
 ("addJoint","(id: string, spec: JointChange): void","Create a named runtime physics joint between two existing bodies (requires a and b, optional anchorA/anchorB, kind, contacts, enabled, breakForce, breakTorque) before this tick's physics step. Requires Body write permission.","c.addJoint('grip',{a:'hand',b:'wand',kind:{type:'fixed'},breakForce:220})"),
 ("removeJoint","(id: string): void","Remove a named physics joint before this tick's physics step. Requires Body write permission.","c.removeJoint('grip')"),
 ("playSequence","(name: string, options?: SequenceOptions): void","Play a sequence of game.play.sequences from the next tick on. It takes over the picture, and another that plays stops. The format is that of film sequences, with framing, stabilization, gain tracks and bindings. skip names the control that skips, and skipBy (one, majority or all) says how many players must press it. See docs/cutscenes.md.","c.playSequence('intro',{blendOut:45,holdInput:true,skip:'start'})"),
 ("skipSequence","(): void","End the sequence that plays and leave what watching it to the end leaves. Does nothing if it may not be skipped.","c.skipSequence()"),
 ("stopSequence","(): void","Stop the sequence that plays where it is. Triggers and markers that are left don't fire.","c.stopSequence()"),
 ("sequence","(): SequenceState | null","Read the sequence that plays at this tick: name, shot, frame, seconds, duration, whether it can be skipped and, with skipBy, skipVotes with the seats that want to, how many count (of) and how many are needed.","if(!c.sequence())c.playSequence('ending')"),
 ("finish","(win: boolean, reason: string): void","Finish once with a nonempty 1–256 byte reason and a win or loss.","c.finish(true,'Both signals aligned')"),
 ("remember","(key: string, value: unknown, options?: Data): void","Store a typed NPC fact at the current committed tick under the declared expiry policy.","c.remember('lastSeen',[0,1,2])"),
 ("forget","(key: string): void","Remove a remembered fact.","c.forget('lastSeen')"),
 ("shareFact","(key: string, to: string): void","Share an existing fact subject to the NPC profile and permissions.","c.shareFact('lastSeen','watcher')"),
 ("emitSound","(category: string, intensity?: number, options?: Data): void","Emit an inaudible gameplay stimulus for nearby listening agents. Intensity defaults to one.","c.emitSound('step',0.8)"),
 ("decide","(selected: string, options?: Data): void","Record a behavior choice with named conditions and rejected alternatives.","c.decide('wait',{rejected:['follow']})"),
 ("claimSpot","(spot: string, options?: { priority?: number, leaseTicks?: number, preempt?: boolean }): void","Reserve a declared or entity-owned Spot deterministically with generation-safe ownership, optional lease duration and priority tie-breaking.","c.claimSpot('cover_west',{priority:5,leaseTicks:120})"),
 ("releaseSpot","(spot?: string): void","Release one claimed spot, or omit spot to release all spots held by this actor.","c.releaseSpot('cover_west')"),
];
const RULES:&[(&str,&str,&str)]=&[
 ("physics.invalid","Use a nonzero body layer and positive shape size. Sphere radius and box half extents must be 0.001–1000 metres. A collision mesh needs a static or kinematic body.","component.Body"),
 ("driver.data","Driver.data is a static JSON payload up to 4 KiB. Put changing values in typed state or components.","component.Driver"),
 ("sdk.required","Enable game.play.sdk with version 1 before declaring behavior bindings, custom components or pools.","component.Driver"),
 ("camera.bounds","Set a camera field of view of 10–100 degrees. Each authored target coordinate must have magnitude below 500 metres.","component.Camera"),
 ("camera.clip","Set optional nearMeters and farMeters within 0.01–10000 metres with far >= near * 1.0001 and far / near <= 100000.","component.Camera"),
 ("game.budgets","Unconstrained by default (no artificial caps enforced). Configure optional game.budgets overrides (target: any/web/native; profile: default/unconstrained/web/tactical/large/desktop/native/ultra; simulation, world.entities/bodies/pairs, geometry, particles, assets, rendering.tier/sunShadow/localShadowAtlas/texturePoolMiB/virtualCacheMiB/geometryPoolMiB/shadowPoolMiB/cutIndices/gpuBudgetMiB) when you want explicit guardrails or desktop render tiers. Run build.plan with usage:true for source bytes and unique texture layers by asset.","guide"),
 ("game.release","Optional details of an exported desktop program, which never reach the simulation. Set the whole object first: game.set field:'release' value:{version:'1.2.0',company:'Two Lamps',copyright:'© 2026 Two Lamps',icon:'assets/icon.png'}. Every field is optional. version is one to four numbers up to 65535 with dots between, and optionally a label, as in 1.2.0-beta.1. icon is a PNG in the project folder, best a square of 1024 pixels, read by export.native. The icon option of an export wins. See docs/native-player.md.","guide"),
 ("light.scattering","Use 0–4 to set a local lamp’s volumetric gain in authored mist or cloud volumes.","component.Light"),
 ("light.spot","Choose a nonzero local direction and half angles 0 ≤ inner < outer ≤ 89 degrees with a gap of at least 0.1°. Omit spot for a point light.","component.Light"),
 ("light.range","Set finite positive radius (metres), finite non-negative lumens, and an sRGB hex triplet.","component.Light"),
 ("environment.range","Check sun height, exposure 0.1–4, fog 0–4, cloud and rain fractions 0–1 and wind ±10.","guide"),
 ("transform.bounds","Use finite translation, finite positive scale, and a normalized XYZW quaternion.","component.Transform"),
 ("transform.parent_scale","Parent scale must be one on every axis. Bake mesh scale into geometry before parenting.","component.Transform"),
 ("visual.invalid","Select a valid primitive or a known model ID. Verify the part ranges, colors and scales reported on the offending path.","component.Visual"),
 ("material.invalid","Check material, materialInstance, and materialFunction IDs (pairwise disjoint with surface assets), parameter kinds/bounds/defaults, maxDisplacementMeters in [0, 64], parent references, and imported surface asset IDs. Run material.validate or material.inspect.","material.set"),
 ("material.shader","Fix WGSL syntax, types, bounded loop limits (<=1024 iterations or // oe:repeat), or disallowed constructs (global variables, '@', discard, recursion, barriers; plus no dpdx/dpdy/fwidth/oe_bump_height/oe_sample/oe_triplanar in vertex WPO displacement hooks) reported by per-Master Naga pipeline validation (no 64-master cap). Preflight snippets with material.validate.","material.validate"),
 ("emitter.capacity","Reserve GPU emitters and particle slots within game.budgets.particles (unconstrained by default; profile \"web\" uses 128 emitters, 32768 total slots, 8192 per emitter).","component.Emitter"),
 ("emitter.simulation","Check lifetime, spread, collision and presentation bounds. A floor needs downward acceleration.","component.Emitter"),
 ("terrain.surface","Import named surface tiles before setting terrain.surfaces. Cover requires an alpha atlas.","terrain.configure"),
 ("terrain.build","Preflight with terrain.plan and author Partitioned 3D Mesh Terrain chunks with terrain.build; query multi-surface heights with terrain.sample3d and clear with terrain.remove.","terrain.build"),
 ("emitter.sheet","Name an imported surface in simulation.sheet.surface.","component.Emitter"),
 ("emitter.bounds","Use a supported emitter kind, valid hex color, and a finite non-negative particle rate.","component.Emitter"),
 ("decal.bounds","Give each size axis 0.01–64 metres, an sRGB hex triplet, shape box or disc, and opacity, edge and roughness within 0–1.","component.Decal"),
 ("decal.capacity","A scene may have any number of decals, and a script may keep 2048 more at once. A frame draws at most 4096. The scene's come first, those nearest to the camera when there are more, and then as many of the newest from script as still fit.","component.Decal"),
 ("gas.invalid","Use a volume asset from fluid.bake with volumeEdge. Set nonnegative speed, density and fire values up to 256, turbulence in [0, 1] and two fade durations in seconds.","component.Gas"),
 ("gas.driver","For an independent playback clock set actorClock and add a Driver. Otherwise Gas plays on scene time.","component.Gas"),
 ("bendVolume.bounds","Give each size axis 0.05–16 metres, rotation a unit quaternion, edge 0.01–4 metres, strength 0–1, flex 0.01–1 and easeIn and easeOut 0–10 seconds.","component.BendVolume"),
 ("bendVolume.capacity","A level holds at most 4096 foliage bend volumes, authored and scripted together, and the 64 most important ones are drawn. Remove one, or move one from script with bends.set.","component.BendVolume"),
 ("clearing.bounds","Give areas 1 to 32 rectangles with a size of 0.05–1000 metres and a center within ±1000 metres of the entity.","component.Clearing"),
 ("collider.radius","Set a finite positive collider radius.","component.Collider"),
 ("prefab.binding","The named prefab and the scene instance must both exist.","scene.query"),
 ("asset.reference","Import the source and assign an existing logical asset ID in the same revision.","asset.import"),
 ("npc.invalid","Check entity Policy and Spot components: Policy belongs on a root Driver or Body with either policy or inline; Spot IDs must be unique with nonzero facing, capacity 1–32 and valid tags.","component.Policy"),
];
const ERRORS:&[(&str,&str)]=&[
 ("validation_failed","Inspect issues[].rule and path, then describe rule.<code>. Preview a corrected scene.patch with dryRun."),
 ("unknown_argument","Use describe with the dotted command name. Remove fields absent from its inputSchema."),
 ("bad_type","Use the JSON value type shown under expected. Objects and arrays must be passed as JSON, not double encoded."),
 ("request_key_mismatch","Reuse a requestKey only for a byte-equivalent intent after normalization. Choose a fresh key for a different intent."),
 ("capability_denied","Check session.attach and the operation's required grant. Changing toolsets cannot grant privileges."),
 ("tick_conflict","Read run.inspect, compare the current digest and tick, then rebase the action if still appropriate."),
 ("fork_required","Call run.fork with experiment true and apply changes to the new run."),
 ("experimental_run","Use run.snapshot for development experiments. Player proofs accept only ordinary recordings."),
 ("conflicting_write","Resolve the competing owners of the same actor field. Each field has one writer per commit."),
 ("stale_reference","Check a handle with valid before use. IDs can be reused with a new generation."),
 ("pool_exhausted","Prepare more slots with prefab.pool or limit concurrent spawns."),
 ("migration_rejected","Inspect the migration error and old schema. The previous state remains valid."),
 ("restart_required","Topology or runtime contracts changed. Start a fresh run from the target revision."),
];
pub fn rule(key:&str)->Option<Value>{
    RULES.iter().find(|(k,_,_)|*k==key).map(|(_,explanation,related)|json!({"rule":key,"explanation":explanation,"related":[related]}))
}
fn hook(name:&str)->(&'static str,&'static str){
    match name{
        "migrate"=>("(oldState: Data, fromVersion: number, version: number): Data","Return schema-compatible state during reload. A failed migration leaves the original run intact."),
        "onBatch"|"onDecideBatch"=>("(frame: BatchFrame, due: BehaviorContext[]): void","Process stable ordered rows scheduled for this tick. Requires batch mode in the behavior definition."),
        "onTick"=>("(c: BehaviorContext): void","Run a scheduled update at the behavior's tick interval."),
        "onTimer"=>("(c: BehaviorContext, timer: TimerEvent): void","Receive a scheduled timer before the next update."),
        "onContact"|"onTrigger"=>("(c: BehaviorContext, event: Contact): void","Receive committed physical or sensor overlaps. Check begin, stay and end before updating state."),
        "onMessage"=>("(c: BehaviorContext, message: Message): void","Process a targeted or broadcast event from the previous commit."),
        "onMarker"=>("(c: BehaviorContext, marker: string): void","Respond to a crossed animation marker by name."),
        "onSequence"=>("(c: BehaviorContext, event: SequenceEvent): void","Hear of the start, markers, skip, stop and end of a sequence, also outside the behavior's tick interval."),
        "onSpawn"=>("(c: BehaviorContext): void","Initialize the binding at first dispatch before onStart."),
        "onStart"=>("(c: BehaviorContext): void","Start once after initialization."),
        "onEnable"=>("(c: BehaviorContext): void","Run when a binding becomes active."),
        "onDisable"=>("(c: BehaviorContext): void","Run when deactivated, including before destruction of an active binding."),
        "onDestroy"=>("(c: BehaviorContext): void","Finalize before a pooled slot is retired."),
        "onReload"=>("(c: BehaviorContext): void","Reconcile persistent state after a compatible module change."),
        _=>("(c: BehaviorContext): void","Update the behavior on its scheduled decision tick.")
    }
}
pub fn types()->String{
   let mut d=include_str!("recipes/gameplay.d.ts").to_string();
   d.push_str("\ndeclare function useLibrary<T = Record<string, (...args: any[]) => any>>(name: string): T\n");
   d.push_str("\ninterface GameplayCalls {\n");
   for &(name,sig,_,_) in SYMBOLS{d.push_str(&format!("  {name}{sig}\n"))}
   d.push_str("}\ninterface BehaviorModule {\n");
   for name in world::sdk::HOOKS{let (sig,_)=hook(name);d.push_str(&format!("  {name}?{sig}\n"))}
   d.push_str("}\n");d
}
fn definition(kind:&str,name:&str,summary:&str)->Value{
    json!({"name":format!("{kind}.{name}"),"kind":kind,"summary":summary,"version":1,"targets":["cli","mcp","psychoscript"]})
}
pub static INDEX: LazyLock<Vec<Value>>=LazyLock::new(||{
    let mut entries=vec![];
    for name in reference::COMPONENTS{
        if let Ok(schema)=reference::component(name){
            let mut row=definition("component",name,&format!("Author {} fields on an entity. Use component.set for the whole value or set for one property.",name));
            row["inputSchema"]=schema["schema"].clone();
            row["class"]=schema["class"].clone();
            row["defaults"]=match *name{
                "Body"=>json!(world::Body::default()),"Driver"=>json!(world::Driver::default()),
                "Gas"=>json!(world::gas::Gas::default()),
                "Transform"=>json!(world::Transform::default()),_=>Value::Null
            };
            row["rules"]=json!(RULES.iter().filter(|(_,_,related)|row["name"]==*related).map(|(k,_,_)|format!("rule.{k}")).collect::<Vec<_>>());
            entries.push(row);
        }
    }
    if let Ok(controls)=reference::component("play.controls"){
        let mut row=definition("gameplay","controls","Keys, buttons, mouse and touch for a game: the fields of play.controls, its actions and axes.");
        for (to,from) in [("inputSchema","schema"),("example","example"),("script","script")]{row[to]=controls[from].clone()}
        entries.push(row);
    }
    if let Ok(ground)=reference::component("terrain"){
        let mut row=definition("gameplay","terrain","The simple ground of a scene: the fields of game.terrain, with hills, colours, trodden paths and brushes that raise or level it.");
        for (to,from) in [("inputSchema","schema"),("example","example")]{row[to]=ground[from].clone()}
        entries.push(row);
    }
    let mut lib=definition("gameplay","useLibrary","Load a fresh instance of a registered helper module in the calling gameplay sandbox. Return JSON from methods exercised with sdk.invoke.");
    lib["declaration"]=json!("useLibrary(name: string): Record<string, Function>");
    lib["fragment"]=json!("const actions=useLibrary('actions.rules')");
    lib["imports"]=json!(["Register a project script with play.sdk.libraries, or install an SDK kit with a libraries map."]);
    entries.push(lib);
    for &(name,sig,summary,example)in SYMBOLS{
        let mut row=definition("gameplay",name,summary);
        row["declaration"]=json!(format!("{}{}",name,sig));
        row["fragment"]=json!(example);
        row["imports"]=json!(["Enable game.play.sdk version 1. Access this method on the hook context. Declare component permissions in behaviors."]);
        row["limits"]=json!({"intentsPerBinding":256,"commandsPerStep":2048,"updateHz":world::HZ});
        entries.push(row);
    }
    for name in world::sdk::HOOKS{
        let (sig,summary)=hook(name);
        let mut row=definition("hook",name,summary);
        row["declaration"]=json!(format!("{}{}",name,sig));
        row["imports"]=json!(["Return the named function in the behavior module. Set hooks in the behavior definition or use the default hook set."]);
        entries.push(row);
    }
    for &(name,summary,related)in RULES{
        let mut row=definition("rule",name,summary);
        row["related"]=json!([related]);
        if name=="physics.invalid"{row["validFragment"]=json!({"kind":"static","sensor":true,"shape":{"type":"sphere","radius":0.25}})}
        entries.push(row)
    }
    for (name,summary) in ERRORS{entries.push(definition("error",name,summary));}
    let mut recipe=definition("recipe","trigger-door","Trigger a door when a player enters a sensor. Run this example in a blank project, then execute checkSource to measure the event and the opened door.");
    recipe["requires"]=json!(["blank","read","stage","commit","execute"]);
    recipe["run"]=json!({"operation":"script.run","arguments":{"source":DOOR,"requestKey":"door-1"}});
    recipe["source"]=json!(DOOR);recipe["checkSource"]=json!(CHECK);
    recipe["sourceDigest"]=json!(world::fingerprint(&(DOOR,CHECK)));
    recipe["expected"]=json!({"pass":true,"tick":10,"reach":{"tick":10,"value":3}});
    recipe["related"]=json!(["component.Body","hook.onTrigger","rule.physics.invalid","run.until","run.measure"]);
    recipe["verification"]=json!({"suite":"tests/e2e/reference.py","recheck":"Run both sources on a fresh blank revision after a schema or runtime change."});
    entries.push(recipe);
    entries
});
pub fn describe(name:&str)->Result<Value>{
    if let Some(item)=INDEX.iter().find(|d|d["name"]==name){
        let mut item=item.clone();item["schemaDigest"]=json!(&*registry::DIGEST);return Ok(item)
    }
    if let Some(comp)=name.strip_prefix("component."){
        if let Some(def)=crate::plugin::global_author_registry().schema(comp){
            let mut item=def.topic_entry();item["schemaDigest"]=json!(&*registry::DIGEST);return Ok(item)
        }
    }
    if registry::get(name).is_err()&&let Some(op)=crate::ops::get(name){
        let mut row=op.describe();
        row["name"]=json!(name);row["kind"]=json!("operation");
        row["summary"]=json!("An entry of the ops array of scene.patch and scene.plan");
        return Ok(row)
    }
    registry::get(name).map(|c|c.describe())
}

#[cfg(test)]
mod tests{
    /// Texts for authors state limits that are constants somewhere else.
    #[test]
    fn describe_gas_matches_the_playback_fields(){
        let entry=super::describe("component.Gas").unwrap();
        let fields=entry["inputSchema"]["properties"].as_object().unwrap();
        let defaults=entry["defaults"].as_object().unwrap();
        assert_eq!(fields.len(),defaults.len());
        for key in defaults.keys(){ assert!(fields.contains_key(key),"{key}"); }
        assert_eq!(entry["inputSchema"]["required"][0],"asset");
        assert_eq!(entry["rules"].as_array().unwrap().len(),2);
    }
    #[test]
    fn texts_state_the_limits_of_the_code(){
        let decals=include_str!("../../render/src/decals.rs").split_once("pub const MAX: usize = ").unwrap().1.split_once(';').unwrap().0.parse().unwrap();
        let (own,volumes,seats)=(world::MAX_RUNTIME_DECALS,world::MAX_SCENE_BENDS,crate::service::MAX_NETWORK_SEATS);
        let comma=|n:usize|if n<1000{n.to_string()}else{format!("{},{:03}",n/1000,n%1000)};
        let (rules,skill)=(include_str!("topics.rs"),include_str!("../skills/psychoengine/SKILL.md"));
        let network=include_str!("../../../plugins/network/src/author.rs");
        for (text,said) in [
            (rules,format!("a script may keep {own} more at once. A frame draws at most {decals}.")),
            (skill,format!("{} from script and {} drawn in all",comma(own),comma(decals))),
            (rules,format!("at most {volumes} foliage bend volumes, authored and scripted together, and the {} most",world::MAX_BENDS)),
            (skill,format!("{} per level and {} drawn",comma(volumes),world::MAX_BENDS)),
            (include_str!("recipes/gameplay.d.ts"),format!("At most {volumes} at once, {} of them drawn",world::MAX_BENDS)),
            (network,format!("sealed build for up to {seats} seats")),
            (network,format!("multiplayer listener for up to {seats} seats")),
            (include_str!("../../../docs/delivery.md"),format!("A build holds {} unique ones. **WebGPU guarantees {}**",comma(art::material::MAX_LAYERS),art::material::BROWSER_LAYERS)),
        ]{
            assert!(text.contains(&said),"no text says \"{said}\"");
        }
    }
}
