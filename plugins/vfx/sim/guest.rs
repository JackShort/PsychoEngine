//! Compile this file as a no_std cdylib. Only the optional simulation host
//! and fixed config refer to the PsychoEngine SDK. The cook shares sim/mod.rs.
#![no_std]
#![allow(dead_code)]

#[path = "../modules/runtime.rs"]
mod ir;
#[path = "../plan.rs"]
mod plan;
#[path = "../../../sdk/simulation/mod.rs"]
mod psy;
#[path = "mod.rs"]
mod sim;

use plan::{Plan, Vec3, Vec4};
use psy::key;
use sim::{Anchor, Environment, Reply, Socket, State, Surface};

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    core::arch::wasm32::unreachable()
}

static mut CHECKPOINT: State = State::EMPTY;
// Scratch, never persisted. All bit patterns are valid in Plan's scalar
// records. No host memory or transient guest pointers survive this call.
static mut CONFIG: Plan = unsafe { core::mem::zeroed() };
static mut PREVIOUS_CONFIG: Plan = unsafe { core::mem::zeroed() };
static mut PACKET: [[u32; 16]; plan::SLOTS] = [[0; 16]; plan::SLOTS];
static mut EXTRAS: [[u32; 4]; plan::SLOTS] = [[0; 4]; plan::SLOTS];
static mut VEILS: [[f32; 24]; sim::INSTANCES * plan::EMITTERS] =
    [[0.; 24]; sim::INSTANCES * plan::EMITTERS];

#[unsafe(no_mangle)]
pub extern "C" fn state_ptr() -> usize {
    (&raw mut CHECKPOINT) as usize
}

#[derive(Default)]
struct Host {
    stamp: Option<u32>,
    casts:u32,
    denied:u32,
}
impl Environment for Host {
    fn anchor(&mut self, owner: u32, socket: &Socket) -> Result<Anchor, u32> {
        if socket.part != 0 {
            let pose = psy::bone(
                owner,
                socket.part,
                socket.asset,
                socket.node,
                socket.mesh_id,
            )?;
            self.stamp = Some(pose.tick);
            let m = pose.current;
            return Ok(Anchor {
                position: [m[12], m[13], m[14]],
                axes: [[m[0], m[1], m[2]], [m[4], m[5], m[6]], [m[8], m[9], m[10]]],
            });
        }
        self.stamp = None;
        let pose = psy::pose(owner).ok_or(sim::UNAVAILABLE)?;
        let [x, y, z, w] = pose.rotation;
        let axes = [
            [
                1. - 2. * (y * y + z * z),
                2. * (x * y + z * w),
                2. * (x * z - y * w),
            ],
            [
                2. * (x * y - z * w),
                1. - 2. * (x * x + z * z),
                2. * (y * z + x * w),
            ],
            [
                2. * (x * z + y * w),
                2. * (y * z - x * w),
                1. - 2. * (x * x + y * y),
            ],
        ];
        Ok(Anchor {
            position: pose.translation,
            axes: core::array::from_fn(|i| axes[i].map(|v| v * pose.scale[i])),
        })
    }
    fn pose_tick(&self) -> Option<u32> {
        self.stamp
    }
    fn cast_counts(&self)->[u32;2]{[self.casts,self.denied]}
    fn sweep(&mut self,start:Vec3,end:Vec3,m:&plan::Module,owner:u32)->Option<Surface>{
        let displacement:Vec3=core::array::from_fn(|i|end[i]-start[i]);
        if !start.iter().chain(&end).all(|x|x.is_finite()&&x.abs()<=100000.) {return None}
        let dist2=displacement.iter().map(|x|x*x).sum::<f32>();
        if dist2>1e10 {return None}
        if dist2<=1e-16 && m.a[1]==0. {return Some(Surface::default())}
        if self.casts>=sim::MAX_CASTS {self.denied+=1;return None}
        self.casts+=1;
        let q=psy::Query{
            kind:if m.a[1]>0. {psy::SWEEP}else{psy::RAY},
            shape:psy::SPHERE,dimensions:[m.a[1],0.,0.],position:start,rotation:[0.,0.,0.,1.],
            displacement,layer:(m.b[0] as u32)|((m.b[1] as u32)<<16),
            mask:(m.b[2] as u32)|((m.b[3] as u32)<<16),
            flags:if m.mode&plan::SENSORS!=0{psy::QUERY_SENSORS}else{0},
            ignore:if m.mode&plan::IGNORE_OWNER!=0{owner}else{0},
        };
        let mut hit=[psy::Hit::default()];
        if psy::cast(&q,&mut hit)==0 {return Some(Surface::default())}
        Some(Surface{tick:0,wet:1,point:hit[0].point,normal:hit[0].normal,velocity:[0.;3]})
    }
    fn terrain(&mut self, v: Vec3) -> Option<Surface> {
        let mut row = [psy::Surface::default()];
        if psy::surface(&[[v[0], v[2]]], &mut row) != 1 || row[0].ground == 0 {
            return None;
        }
        Some(Surface {
            tick: 0,
            wet: 1,
            point: [v[0], row[0].height, v[2]],
            normal: row[0].normal,
            velocity: [0.; 3],
        })
    }
    fn wind(&mut self, v: Vec3) -> Option<Vec3> {
        let mut weather = [psy::Weather::default()];
        if psy::weather(&[v], &mut weather) != 1 {
            return None;
        }
        let w = weather[0];
        let [x, y, z] = w.volume_velocity;
        Some([x + w.wind * 0.23, y, z + w.wind * 0.054])
    }
}

#[inline]
fn arg<T: psy::Words + Default>(name: &str) -> T {
    let mut v = T::default();
    psy::param(key(name), &mut v);
    v
}
#[inline]
fn u(name: &str) -> u32 {
    arg(name)
}
#[inline]
fn send<T: psy::Words>(name: &str, value: T) {
    psy::result(key(name), &value)
}
fn status(code: u32) {
    send("status", code)
}
fn receipt(r: Reply) {
    status(r.status);
    send("handle", r.handle)
}
fn info(s: &State, h: u32) {
    // Missing particles and expired handles are observations of this tick too.
    send("tick", s.tick);
    let Some(v) = s.inspect(h) else {
        status(sim::EXPIRED);
        return;
    };
    status(sim::ACCEPTED);
    send("state", v.lifecycle());
    send("effect", v.effect);
    send("ageTicks", v.ticks);
    send("live", v.live);
    send("pending", v.pending);
    send("position", v.current.position);
    send("speed", v.speed);
    send("distance", v.distance);
    send("attachmentStatus", v.attachment_status);
    send("surfaceTick", v.surface.tick);
    send("request", v.request);
    send("attachmentTick", v.attachment_tick);
    send("ownerKey", v.owner);
    send(
        "binding",
        if v.owner == 0 {
            0u32
        } else if v.skin.attached() {
            3
        } else if v.socket.part != 0 {
            2
        } else {
            1
        },
    );
    send("tier", v.quality.tier);
    send("priority",v.quality.priority());
    send("reducedFlash",v.quality.reduced() as u32);
    send("qualityScale", v.quality.multiplier);
    send("score", v.quality.score);
    send("qualityDropped", v.quality.denied);
    send("qualityChanges", v.quality.changes)
}

fn stats(s: &State, p: &Plan) {
    send("tick", s.tick);
    let Some(e) = sim::emitter(p, u("emitter")) else {
        status(sim::REJECTED);
        return;
    };
    let a = s.stats(e);
    status(sim::ACCEPTED);
    send("requested", a.requested);
    send("admitted", a.admitted);
    send("dropped", a.dropped);
    send("queueDropped", a.queue_dropped);
    send("birthLimited", a.birth_limited);
    send("deaths", a.deaths);
    send("contacts", a.contacts);
    send("firstContacts", a.first_contacts);
    send("childBirths", a.child_births);
    send("live", a.live);
    send("peak", a.peak);
    send("boundsMin", a.bounds_min);
    send("boundsMax", a.bounds_max);
    send("minLife", a.min_life);
    send("maxLife", a.max_life);
    send("opacity", a.opacity);
    send("rise", a.rise);
    send("spread", a.spread);
    send("minWidth", a.min_width);
    send("maxWidth", a.max_width);
    send("recycled", a.recycled);
    send("queued", a.queued);
    send("delivered", a.delivered);
    send("missingAttachments", a.missing_attachments);
    send("surfaceMisses", a.surface_misses);
    send("sceneCasts", s.scene_casts[e][0]);
    send("castLimited", s.scene_casts[e][1]);
    send("qualityDropped", a.quality_dropped);
    send("fieldMisses", a.field_misses);
    send("customErrors", a.custom_errors);
    send("invalidParticles", a.invalid_particles);
    send("zeroOpacity", a.zero_opacity);
    send("lastEventTick", a.last_event_tick);
    send("lastDeliveryTick", a.last_delivery_tick);
    send("lastContactTick", a.last_contact_tick);
    send("lastChildTick", a.last_child_tick);
    send("lastParent", a.last_parent);
    send("lastContact", a.last_contact);
    send("lastNormal", a.last_normal);
    send("lastChild", a.last_child);
}
fn particle(s: &State, p: &Plan) {
    send("tick", s.tick);
    let Some(e) = sim::emitter(p, u("emitter")) else {
        status(sim::REJECTED);
        return;
    };
    let Some(a) = s.particle(p, e, u("index") as usize) else {
        status(sim::MISSING);
        return;
    };
    status(sim::ACCEPTED);
    send("id", a.id);
    send("ordinal", a.ordinal);
    send("handle", a.handle);
    send("parent", a.parent);
    send("born", a.born);
    send("position", a.body.position);
    send("previous", a.body.previous);
    send("velocity", a.body.velocity);
    send("origin", a.origin);
    send("age", a.body.age);
    send("life", a.body.life);
    send("width", a.width);
    send("stretch", a.stretch);
    send("rotation", a.body.rotation);
    send("tint", a.tint);
    send("attributes", a.body.attrs);
    send("flags", a.flags);
    if let Some(v)=s.inspect(a.handle){
        let e=&p.emitters[e];
        send("fallback",v.quality.fallback(e) as u32);
        send("renderFlags",v.quality.render(e));
        send("drawOpacity",v.quality.opacity(e,a));
        send("drawTint",v.quality.tint(e,a));
        send("rateScale",v.quality.rate(e));
    }
}
// Materialize only the selected rows. Keeping this separate also prevents
// the Wasm interpreter from charging its construction to each pool slot.
#[inline(never)]
fn lamp_row(
    prior: &[(u32, f32); plan::LAMP_CAPACITY],
    a: &sim::Particle,
    spec: plan::NativeLight,
    row: &[u32; 16],
    extra: &[u32; 4],
) -> psy::PointLight {
    let position = core::array::from_fn(|i| f32::from_bits(row[i]));
    let previous = core::array::from_fn(|i| f32::from_bits(extra[i]));
    let previous_lumens = prior.iter().find(|r| r.0 == a.id).map_or(0., |r| r.1);
    psy::PointLight {
        id: a.id,
        priority: spec.priority,
        scattering: spec.scattering,
        reserved: 0,
        position,
        radius: spec.radius,
        previous,
        previous_lumens,
        color: core::array::from_fn(|i| a.tint[i].clamp(0., 1.)),
        lumens: spec.lumens * a.tint[3],
    }
}
fn reconfigure(s: &mut State, plan: &Plan) {
    use sim::transition::{BAD_PLAN, NO_PREVIOUS_INPUT, Report};
    // Only this host transaction can supply a previous configuration. The
    // normal gameplay method therefore cannot reset a running simulation.
    let old = unsafe { &mut *(&raw mut PREVIOUS_CONFIG) };
    let bytes = unsafe { psy::previous_config(old) };
    let r = if bytes == 0 {
        Report::rejected(s.tick, NO_PREVIOUS_INPUT, 0, 0)
    } else if bytes != old.encoded_len() {
        Report::rejected(s.tick, BAD_PLAN, 0, 0)
    } else {
        s.reconfigure(old, plan)
    };
    status(r.status);
    send("reason", r.reason);
    send("tick", r.tick);
    send("failedHandle", r.failed_handle);
    send("failedKey", r.failed_key);
    send("keptInstances", r.kept_instances);
    send("pausedInstances", r.paused_instances);
    send("keptParameters", r.kept_parameters);
    send("initializedParameters", r.initialized_parameters);
    send("snappedParameters", r.snapped_parameters);
    send("clearedParticles", r.cleared_particles);
    send("clearedGroups", r.cleared_groups);
    send("clearedChildRequests", r.cleared_child_requests);
    send("cancelledBursts", r.cancelled_bursts);
    send("cancelledBirths", r.cancelled_births);
}

#[inline(never)]
fn publish_display(s: &State, plan:&Plan){
    let mut rows=[[[0.;4];17];sim::INSTANCES];
    let count=s.display(plan,&mut rows);
    psy::publish(key("display"), &rows[..count]);
}
#[inline(never)]
fn publish_sight(plan: &Plan, rows: &[[u32;16]]) {
    let mut indices = [0u32; plan::SLOTS];
    let n = sim::output::sight(plan, rows, &mut indices);
    psy::publish(key("sight"), &indices[..n]);
}
fn invoke(token: u32, p: &Plan, s: &mut State) -> i32 {
    if token == psy::POST_PHYSICS {
        // Each hook starts with a fresh guest, so reconstruct publication
        // history from the checkpoint before advancing or compacting particles.
        let mut prior = [(0u32, 0f32); plan::LAMP_CAPACITY];
        s.lamps(p, |rank, a, spec, _| {
            prior[rank] = (a.id, spec.lumens * a.tint[3]);
        });
        s.step(p, psy::frame().tick, &mut Host::default());
        if s.fault != 0 {
            return 12;
        }
        let rows = unsafe { &mut *(&raw mut PACKET) };
        let extra = unsafe { &mut *(&raw mut EXTRAS) };
        let count = s.pack(p, rows, extra);
        psy::publish(key("particles"), &rows[..count]);
        psy::publish(key("extras"), &extra[..count]);
        if (p.flags >> plan::METER_EMITTER) & 31 != 0 {
            publish_sight(p, &rows[..count]);
        } else {
            psy::publish_bytes(key("sight"), &[]);
        }
        if p.flags & plan::PRESENTATION != 0 {
            publish_display(s,p);
        } else {
            // Keep a current, empty channel even across plan replacements.
            psy::publish_bytes(key("display"), &[]);
        }
        let veils = unsafe { &mut *(&raw mut VEILS) };
        let active = s.veils(p, veils);
        psy::publish(key("veils"), &veils[..active]);
        let mut lamps = [psy::PointLight::default(); plan::LAMP_CAPACITY];
        let stats = s.lamps(p, |rank, a, spec, i| {
            lamps[rank] = lamp_row(&prior, a, spec, &rows[i], &extra[i]);
        });
        psy::publish(key("lamps"), &lamps[..stats.submitted as usize]);
    } else if token == key("reconfigure") {
        reconfigure(s, p)
    } else if token == key("startPriority") {
        let owner=u("owner");
        if owner!=0 && psy::pose(owner).is_none(){
            status(sim::MISSING)
        }else{
            receipt(s.start_priority(p,u("effect"),u("request"),u("seed"),arg("position"),owner,
                u("priority"),u("count"),arg("params"),arg("values")))
        }
    } else if token == key("play") || token == key("playSet") || token == key("start") || token == key("startSet") {
        let effect=if token==key("start")||token==key("startSet"){u("effect")}else{0};
        let owner = u("owner");
        if owner != 0 && psy::pose(owner).is_none() {
            status(sim::MISSING)
        } else if token == key("playSet") || token == key("startSet") {
            receipt(s.start_set(
                p,effect,
                u("request"),
                u("seed"),
                arg("position"),
                owner,
                u("count"),
                arg("params"),
                arg("values"),
            ))
        } else {
            receipt(s.start(p, effect, u("request"), u("seed"), arg("position"), owner))
        }
    } else if token == key("sample") {
        let Some(ei) = sim::emitter(p, u("emitter")) else {
            status(sim::MISSING);
            return 0;
        };
        match sim::sample_motion(p, ei, u("seed"), u("ordinal"), arg("position"), u("ageTicks")) {
            Ok(a) => {
                status(sim::ACCEPTED);
                send("age", a.body.age);
                send("life", a.body.life);
                send("origin", a.origin);
                send("position", a.body.position);
                send("previous", a.body.previous);
                send("velocity", a.body.velocity);
                send("width", a.width);
                send("stretch", a.stretch);
                send("rotation", a.body.rotation);
                send("tint", a.tint);
            }
            Err(sim::SampleError::Expired) => status(sim::EXPIRED),
            Err(fault) => {
                status(sim::REJECTED);
                if let sim::SampleError::Module(i) = fault { send("unsupportedAt", i as u32 + 1) }
            }
        }
    } else if token == key("queuedEvent") {
        send("tick", s.tick);
        send("version", 1u32);
        send("groups", s.queued());
        let Some(row) = s.event(p, u("index") as usize) else {
            status(sim::MISSING);
            return 0;
        };
        status(sim::ACCEPTED);
        send("kind", row.kind);
        send("name", row.name);
        send("emittedTick", row.emitted);
        send("ordinal", row.ordinal);
        send("handle", row.handle);
        send("emitter", row.source);
        send("target", row.target);
        send("count", row.count);
        send("parent", row.parent);
        send("position", row.position);
        send("normal", row.normal);
        send("velocity", row.velocity);
        send("tint", row.tint);
        send("attributes", row.attributes);
    } else if token == key("lightStats") {
        let x = s.lamps(p, |_, _, _, _| {});
        status(sim::ACCEPTED);
        send("tick", s.tick);
        send("submitted", x.submitted);
        send("suppressed", x.capacity + x.policy + x.dark + x.outside);
        send("overCapacity", x.capacity);
        send("policy", x.policy);
        send("dark", x.dark);
        send("outside", x.outside);
    } else if token == key("stats") {
        stats(s, p)
    } else if token == key("particle") {
        particle(s, p)
    } else if token == key("receipt") {
        let r = s.receipt(u("request"));
        status(r.status);
        send("tick", s.tick);
        send("handle", r.handle);
        send("kind", r.kind);
        send("emitter", r.emitter);
        send("requested", r.requested);
        send("admitted", r.admitted);
        send("dropped", r.dropped);
        send("appliedTick", r.applied_tick)
    } else {
        let h = u("handle");
        if token == key("inspect") {
            info(s, h);
            return 0;
        }
        if token == key("value") {
            send("tick", s.tick);
            let Some(v) = s.inspect(h) else {
                status(sim::EXPIRED);
                return 0;
            };
            let Some(k) = sim::param(p, u("param")) else {
                status(sim::REJECTED);
                return 0;
            };
            if p.param_members[k] != v.effect {status(sim::REJECTED); return 0;}
            status(sim::ACCEPTED);
            send("value", v.params[k]);
            send("target", v.targets[k]);
            if let Some(identity)=p.names(k).get(v.params[k][0] as usize){
                send("choice",identity[0]);
            }
            return 0;
        }
        let r = if token == key("choose") {
            s.choose(p,h,u("param"),u("choice"))
        } else if token == key("set") {
            s.set(p, h, u("param"), arg::<Vec4>("value"))
        } else if token == key("burst") {
            s.burst(p, h, u("request"), u("emitter"), u("count"))
        } else if token == key("comfort") {
            s.comfort(h,u("reducedFlash")!=0)
        } else if token == key("priority") {
            s.priority(h,u("priority"))
        } else if token == key("quality") {
            s.quality(
                h,
                sim::Policy {
                    pixels: arg("pixels"),
                    distance: arg("distance"),
                    importance: arg("importance"),
                    cost: arg("cost"),
                    reference_distance: arg("referenceDistance"),
                    thresholds: arg("thresholds"),
                    hysteresis: arg("hysteresis"),
                    rates: arg("rates"),
                },
            )
        } else if token == key("skin") {
            let owner = u("owner");
            let skin = sim::Skin {
                nodes: arg("nodes"),
                weights: arg("weights"),
                inverse_bind: arg("inverseBind"),
            };
            let socket = Socket {
                part: u("part"),
                asset: u("asset"),
                node: 0,
                mesh_id: arg("meshId"),
            };
            if owner == 0 || socket.part == 0 || !skin.valid() {
                status(sim::REJECTED);
                return 0;
            }
            if let Err(code) = sim::attachment(&mut Host::default(), owner, &socket, &skin) {
                send("attachmentStatus", code);
                status(sim::MISSING);
                send("handle", h);
                return 0;
            }
            s.skin(h, owner, socket, skin, arg("position"))
        } else if token == key("attach") || token == key("socket") {
            let owner = u("owner");
            let socket = if token == key("socket") {
                Socket {
                    part: u("part"),
                    asset: u("asset"),
                    node: u("node"),
                    mesh_id: arg("meshId"),
                }
            } else {
                Socket::default()
            };
            if owner == 0 || token == key("socket") && socket.part == 0 {
                status(sim::REJECTED);
                return 0;
            }
            if let Err(code) = Host::default().anchor(owner, &socket) {
                send("attachmentStatus", code);
                status(sim::MISSING);
                send("handle", h);
                return 0;
            }
            s.socket(h, owner, socket, arg("offset"))
        } else if token == key("detach") {
            s.detach(h)
        } else if token == key("place") {
            s.place(h, arg("position"))
        } else if token == key("pause") {
            s.pause(h)
        } else if token == key("resume") {
            s.resume(h)
        } else if token == key("stop") {
            s.stop(p, h, u("mode"), u("fadeTicks"))
        } else if token == key("surface") {
            s.surface(
                h,
                Surface {
                    tick: u("tick"),
                    wet: u("wet"),
                    point: arg("point"),
                    normal: arg("normal"),
                    velocity: arg("velocity"),
                },
            )
        } else {
            return 4;
        };
        receipt(r)
    }
    0
}
#[unsafe(no_mangle)]
pub extern "C" fn step(token: u32) -> i32 {
    // The host creates a fresh, non-reentrant instance per invocation.
    // CONFIG contains no pointer, bool, enum or other invalid bit pattern.
    let cfg = unsafe { &mut *(&raw mut CONFIG) };
    let n = unsafe { psy::config(cfg) };
    if n == 0 {
        if token == psy::POST_PHYSICS {
            psy::publish::<psy::PointLight>(key("lamps"), &[]);
        } else {
            status(sim::MISSING)
        }
        return 0;
    }
    if n != cfg.encoded_len() || !sim::valid(cfg) {
        return 11;
    }
    let state = unsafe { &mut *(&raw mut CHECKPOINT) };
    invoke(token, cfg, state)
}
