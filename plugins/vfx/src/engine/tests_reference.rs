use crate::plan::*;
use super::*;

fn key(s: &str) -> u32 {
    s.bytes().fold(2166136261u32, |h, b| {
        (h ^ u32::from(b)).wrapping_mul(16777619)
    })
}
fn falls(children: u32) -> Plan {
    let mut p = Plan {
        magic: MAGIC,
        seed: 41,
        key: key("falls"),
        emitter_count: 2,
        param_count: 1,
        curve_count: 1,
        ..Plan::default()
    };
    p.params[0] = Param {
        key: key("flow"),
        default: [1., 0., 0., 0.],
        max: [2.; 4],
        ..Param::default()
    };
    let mut e = Emitter {
        key: key("drops"),
        capacity: 256,
        rate: 80.,
        rate_param: 1,
        shape: 1,
        a: [-1., 3., 0.],
        b: [1., 3., 0.],
        life: 1.5,
        velocity: [0., -1., 0.],
        tint: [0.4, 0.85, 1., 1.],
        width: 0.08,
        stretch: 2.8,
        render: 257,
        module_count: 2,
        event_count: 1,
        ..Emitter::default()
    };
    e.modules[0] = Module {
        op: op::GRAVITY,
        a: [0., -9.81, 0., 0.],
        ..Module::default()
    };
    e.modules[1] = Module {
        op: op::COLLIDE,
        ..Module::default()
    };
    e.events[0] = Event {
        target: 1,
        count: 3,
        ..Event::default()
    };
    p.emitters[0] = e;
    let mut child = Emitter {
        key: key("spray"),
        first: 256,
        capacity: children,
        life: 0.6,
        velocity: [0., 1.2, 0.],
        spread: [1., 0.4, 1.],
        tint: [1.; 4],
        width: 0.09,
        stretch: 1.,
        render: 513,
        module_count: 1,
        ..Emitter::default()
    };
    child.modules[0] = Module {
        op: op::OPACITY,
        curve: 1,
        ..Module::default()
    };
    p.emitters[1] = child;
    p.curves[0].count = 2;
    p.curves[0].x[1] = 1.;
    p.curves[0].y[0] = [1.; 4];
    p
}
fn run(s: &mut State, p: &Plan) -> u32 {
    let r = s.play(p, 1, 0, [0.; 3], 0);
    assert_eq!(r.status, ACCEPTED);
    assert_eq!(
        s.set(p, r.handle, key("flow"), [2., 0., 0., 0.]).status,
        ACCEPTED
    );
    r.handle
}
#[test]
fn waterfall() {
    for cap in [384, 64] {
        let p = falls(cap);
        assert!(valid(&p));
        let mut state = State::EMPTY;
        let s = &mut state;
        save(&format!("falls-{cap}.plan"), p.encoded());
        let h = run(s, &p);
        let mut last = 0;
        let mut first = true;
        for tick in 1..=240 {
            let queued = s.stats(1).queued;
            let point = s.stats(0).last_contact;
            s.step(&p, tick, &mut Empty);
            let a = s.stats(0);
            let b = s.stats(1);
            if matches!(tick, 1 | 42 | 60 | 80 | 90 | 120 | 180 | 240) {
                let mut out = [[0u32; 16]; SLOTS];
                let n = s.rows(&p, &mut out);
                save(&format!("falls-{cap}-{tick}.channel"), &out[..n]);
                if tick == 240 || tick == 80 {
                    save_state(&format!("falls-{cap}-{tick}.state"), s, &p)
                }
            }
            assert_eq!(b.requested - last, queued);
            if queued > 0 {
                assert_eq!(tick, b.last_delivery_tick);
                if first {
                    assert_eq!(b.last_child, point);
                    assert!(point[1].abs() < 1e-6);
                    first = false;
                }
            }
            last = b.requested;
            assert_eq!(b.requested + b.queued, a.first_contacts * 3);
            assert_eq!(a.contacts, a.first_contacts);
            assert_eq!(s.inspect(h).unwrap().live, a.live + b.live);
        }
        let a = s.stats(0);
        let b = s.stats(1);
        assert!(!first);
        println!(
            "State {} Plan {} cap {} parent {a:?} child {b:?}",
            STATE_BYTES,
            core::mem::size_of::<Plan>(),
            cap
        );
        assert_eq!(a.requested, 640);
        assert_eq!(a.admitted, a.requested);
        assert_eq!(b.live, cap.min(288));
        assert_eq!(b.requested, b.admitted + b.dropped);
        assert_eq!(b.dropped == 0, cap == 384);
        assert_eq!(b.queue_dropped, 0);
        let mut rows = [[0; 16]; SLOTS];
        assert_eq!(s.rows(&p, &mut rows), (a.live + b.live) as usize);
        assert!(
            rows[..(a.live + b.live) as usize]
                .iter()
                .all(|r| f32::from_bits(r[15]).is_normal())
        );
    }
}
// Export only the repr(C) numeric wire records, with no implicit padding.
fn save<T: ?Sized>(name: &str, data: &T) {
    let Some(root) = std::env::var_os("VFX_SIM_TRACE") else {
        return;
    };
    let bytes = unsafe {
        std::slice::from_raw_parts((data as *const T).cast::<u8>(), std::mem::size_of_val(data))
    };
    std::fs::write(std::path::PathBuf::from(root).join(name), bytes).unwrap();
}
fn save_state(name: &str, s: &State, p: &Plan) {
    if std::env::var_os("VFX_SIM_TRACE").is_none() {
        return;
    }
    let mut bytes = Vec::new();
    s.encode_canonical(p, &mut bytes);
    save(name, bytes.as_slice());
}

fn one(capacity: u32) -> Plan {
    let mut p = Plan {
        magic: MAGIC,
        seed: 17,
        key: key("single"),
        emitter_count: 1,
        ..Plan::default()
    };
    p.emitters[0] = Emitter {
        key: key("source"),
        capacity,
        life: 2.,
        tint: [1.; 4],
        width: 0.1,
        stretch: 1.,
        render: 1,
        ..Emitter::default()
    };
    p
}
fn play_once(s: &mut State, p: &Plan) -> u32 {
    let r = s.play(p, 3, 123, [0.; 3], 0);
    assert_eq!(r.status, ACCEPTED);
    r.handle
}

#[test]
fn bounded_pool_and_queue() {
    let mut p = one(SLOTS as u32);
    let mut s = State::EMPTY;
    let h = play_once(&mut s, &p);
    assert_eq!(s.burst(&p, h, 22, key("source"), 2048).status, QUEUED);
    save("full.plan", p.encoded());
    save_state("empty.state", &s, &p);
    s.step(&p, 1, &mut Empty);
    let a = s.stats(0);
    assert_eq!((a.live, a.admitted, a.dropped), (2048, 2048, 0));
    save_state("full.state", &s, &p);
    assert_eq!(s.burst(&p, h, 22, key("source"), 2048).status, DUPLICATE);
    assert_eq!(s.burst(&p, h, 23, key("source"), 1).status, QUEUED);
    s.step(&p, 2, &mut Empty);
    assert_eq!((s.stats(0).live, s.stats(0).dropped), (2048, 1));
    let mut packet = [[0; 16]; 2048];
    assert_eq!(s.rows(&p, &mut packet), 2048);
    let unique: std::collections::BTreeSet<_> = packet.iter().map(|row| row[15]).collect();
    assert_eq!(unique.len(), 2048);
    assert_eq!(s.stop(&p, h, CLEAR, 0).status, ACCEPTED);
    assert_eq!(s.stats(0).live, 0);

    p.emitters[0].capacity = 512;
    p.emitters[0].events[0] = Event {
        on: 3,
        target: 1,
        count: 8,
        ..Event::default()
    };
    p.emitters[0].event_count = 1;
    p.emitters[1] = Emitter {
        key: key("child"),
        first: 512,
        capacity: 1536,
        event_count: 0,
        ..p.emitters[0]
    };
    p.emitter_count = 2;
    let mut group = State::EMPTY;
    let h = play_once(&mut group, &p);
    assert_eq!(group.burst(&p, h, 4, key("source"), 512).status, QUEUED);
    save("events.plan", p.encoded());
    save_state("events-before.state", &group, &p);
    group.step(&p, 1, &mut Empty);
    assert_eq!(group.queued(), 512);
    assert_eq!(
        (group.stats(1).queued, group.stats(1).queue_dropped),
        (4096, 0)
    );
    assert_eq!(group.stats(1).requested, 0);
    save_state("events-after.state", &group, &p);
    group.step(&p, 2, &mut Empty);
    let q = group.stats(1);
    assert_eq!(
        (q.live, q.child_births, q.delivered, q.dropped),
        (1536, 1536, 4096, 2560)
    );
    assert_eq!(group.queued(), 0);
}

#[test]
fn invalid_config_refused_before_birth() {
    let mut p = falls(384);
    assert!(valid(&p));
    p.emitters[1].events[0] = Event {
        on: 0,
        target: 0,
        count: 1,
        ..Event::default()
    };
    p.emitters[1].event_count = 1;
    assert!(!valid(&p), "child graph cycle");
    p.emitters[1].event_count = 0;
    p.emitters[0].events[0].target = 16;
    assert!(!valid(&p), "invalid target");
    p.emitters[0].events[0].target = 1;
    p.emitters[1].first = 100;
    assert!(!valid(&p), "overlap");
    p.emitters[1].first = 256;
    p.emitters[0].a[0] = f32::NAN;
    assert!(!valid(&p), "non-finite line endpoint");
    p.emitters[0].a[0] = 0.;
    p.emitters[0].module_count = 17;
    assert!(!valid(&p), "module overrun");
    p.emitters[0].module_count = 2;
    p.emitters[1].modules[0].curve = 32;
    assert!(!valid(&p), "curve overrun");
    let mut s = State::EMPTY;
    s.step(&p, 1, &mut Empty);
    assert_ne!(s.fault, 0);
    assert_eq!(s.stats(0).live, 0);
}

#[derive(Default)]
struct Scene {
    origin: Option<Vec3>,
    ground: Option<f32>,
    wind: Option<Vec3>,
}
impl Environment for Scene {
    fn anchor(&mut self, owner: u32, socket: &Socket) -> Result<Anchor, u32> {
        if owner != 9 || socket.part != 0 && socket.node != 3 {
            return Err(7);
        }
        let position = self.origin.ok_or(3u32)?;
        Ok(Anchor {
            position,
            axes: [[0., 0., -1.], [0., 1., 0.], [1., 0., 0.]],
        })
    }
    fn terrain(&mut self, _: Vec3, v: Vec3) -> Option<Surface> {
        Some(Surface {
            point: [v[0], self.ground?, v[2]],
            normal: [0., 1., 0.],
            wet: 1,
            ..Surface::default()
        })
    }
    fn wind(&mut self, _: Vec3) -> Option<Vec3> {
        self.wind
    }
}

#[test]
fn moving_attachment_pause_teleport_and_lifecycle() {
    let mut moving = one(128);
    let ribbon = &mut moving.emitters[0];
    ribbon.per_metre = 40.;
    ribbon.teleport = 1.;
    ribbon.width = 0.08;
    ribbon.life = 0.5;
    ribbon.render = 4;
    assert!(valid(&moving));
    save("moving.plan", moving.encoded());
    let mut p = one(32);
    let e = &mut p.emitters[0];
    e.per_metre = 2.;
    e.teleport = 4.;
    e.render = 4;
    let mut s = State::EMPTY;
    let mut env = Scene::default();
    let h = play_once(&mut s, &p);
    assert_eq!(
        s.play(&p, 3, 123, [0.; 3], 0),
        Reply {
            handle: h,
            status: DUPLICATE
        }
    );
    assert_eq!(
        s.socket(
            h,
            9,
            Socket {
                part: key("Visual"),
                node: 3,
                ..Socket::default()
            },
            [1., 0., 0.]
        )
        .status,
        ACCEPTED
    );
    s.step(&p, 1, &mut env);
    assert_eq!(s.inspect(h).unwrap().attachment_status, 3);
    assert_eq!(s.stats(0).missing_attachments, 1);
    assert_eq!(s.stats(0).live, 0);
    env.origin = Some([8., 1., 2.]);
    s.step(&p, 2, &mut env);
    assert_eq!(s.inspect(h).unwrap().current.position, [8., 1., 1.]);
    assert_eq!(s.stats(0).live, 0);
    env.origin = Some([10., 1., 2.]);
    s.step(&p, 3, &mut env);
    assert_eq!(s.stats(0).live, 4);
    for i in 0..4 {
        assert_eq!(
            s.particle(&p, 0, i).unwrap().origin,
            [8.5 + i as f32 * 0.5, 1., 1.]
        );
        for _ in 0..6 {
            s.step(&p, 3, &mut env)
        }
    }
    assert_eq!(s.stats(0).requested, 4);
    assert_eq!(s.pause(h).status, ACCEPTED);
    assert_eq!(s.burst(&p, h, 24, key("source"), 1).status, QUEUED);
    env.origin = Some([12., 1., 2.]);
    s.step(&p, 4, &mut env);
    assert_eq!(s.stats(0).live, 4);
    let mut draw = [[0; 16]; 16];
    let mut extra = [[0; 4]; 16];
    assert_eq!(s.pack(&p, &mut draw, &mut extra), 4);
    for j in 0..4 {
        assert_ne!(draw[j][14] & (1 << 28), 0);
        assert_eq!(&draw[j][..3], &extra[j][..3])
    }
    s.resume(h);
    s.step(&p, 5, &mut env);
    assert_eq!(s.stats(0).live, 5);
    assert_eq!(s.detach(h).status, ACCEPTED);
    s.step(&p, 6, &mut env);
    s.place(h, [30., 1., 1.]);
    s.step(&p, 7, &mut env);
    s.place(h, [31., 1., 1.]);
    s.step(&p, 8, &mut env);
    assert_eq!(s.rows(&p, &mut draw), 7);
    assert_ne!(draw[5][14] & (1 << 11), 0);
    assert_eq!(draw[6][14] & (1 << 11), 0);
    assert_eq!(s.stats(0).requested, 7);
    s.stop(&p, h, FADE, 2);
    s.step(&p, 9, &mut env);
    assert_eq!(s.stats(0).opacity, 0.5);
    s.step(&p, 10, &mut env);
    assert!(s.inspect(h).is_none());
    assert_eq!(s.pause(h).status, EXPIRED);
    assert_eq!(s.play(&p, 3, 0, [0.; 3], 0).status, EXPIRED);
    let next = s.play(&p, 4, 0, [0.; 3], 0).handle;
    assert_ne!(h, next);
    assert_eq!(s.stop(&p, h, CLEAR, 0).status, EXPIRED);
    assert!(s.inspect(next).is_some());
}

#[test]
fn missing_dry_and_moving_water() {
    let mut p = falls(384);
    p.emitters[0].modules[1].mode = 16;
    let mut s = State::EMPTY;
    let h = run(&mut s, &p);
    for tick in 1..=65 {
        s.step(&p, tick, &mut Empty)
    }
    assert_eq!(
        s.stats(0).contacts,
        0,
        "a missing provider cannot become the zero plane"
    );
    let stale = s.stats(0).surface_misses;
    assert!(stale > 0);
    for tick in 66..=80 {
        let sample = Surface {
            tick: tick - 1,
            wet: 0,
            ..Surface::default()
        };
        assert_eq!(s.surface(h, sample).status, ACCEPTED);
        s.step(&p, tick, &mut Empty)
    }
    assert_eq!(s.stats(0).surface_misses, stale);
    assert_eq!(s.stats(0).contacts, 0);
    assert_eq!(
        s.surface(
            h,
            Surface {
                tick: 17,
                ..Surface::default()
            }
        )
        .status,
        REJECTED
    );
    for tick in 81..=240 {
        let y = 0.4 + (tick - 81) as f32 * 0.006;
        let sample = Surface {
            tick: tick - 1,
            wet: 1,
            point: [0., y, 0.],
            velocity: [0., 0.36, 0.],
            normal: [0., 1., 0.],
        };
        s.surface(h, sample);
        let last = s.stats(0).last_contact;
        let q = s.stats(1).queued;
        let n = s.stats(1).admitted;
        s.step(&p, tick, &mut Empty);
        let a = s.stats(0);
        let b = s.stats(1);
        if a.last_contact_tick == tick {
            assert!(a.last_contact[1] >= y - 0.00001 && a.last_contact[1] <= y + 0.00601);
        }
        if q > 0 && b.admitted - n == q {
            assert_eq!(b.last_child, last)
        }
    }
    assert!(s.stats(0).first_contacts > 300);
    assert_eq!(s.stats(0).surface_misses, stale);
    assert_eq!(s.stats(0).contacts, s.stats(0).first_contacts);
    let mut plane = falls(384);
    plane.emitters[0].modules[1].mode = 16;
    plane.emitters[0].render |= 0x1000;
    save("water.plan", plane.encoded());
    let mut t = State::EMPTY;
    let h = run(&mut t, &plane);
    for tick in 1..=81 {
        t.surface(
            h,
            Surface {
                tick: tick - 1,
                wet: 1,
                point: [0., (tick - 1) as f32 / 100., 0.],
                normal: [0., 1., 0.],
                velocity: [0., 0.6, 0.],
            },
        );
        t.step(&plane, tick, &mut Empty);
    }
    save_state("water.state", &t, &plane);
    let mut rows = [[0; 16]; SLOTS];
    let n = t.rows(&plane, &mut rows);
    save("water.channel", &rows[..n]);
}

#[test]
fn scheduled_release_after_children_and_drain() {
    let mut p = falls(384);
    let e = &mut p.emitters[0];
    e.rate = 0.;
    e.start = 3;
    e.burst_count = 1;
    e.bursts[0] = [0, 5];
    let mut s = State::EMPTY;
    let h = run(&mut s, &p);
    for tick in 1..=100 {
        s.step(&p, tick, &mut Empty);
        if tick < 4 {
            assert_eq!(s.stats(0).live, 0)
        }
        if tick == 4 {
            assert_eq!(s.stats(0).live, 5)
        }
        if tick == 45 {
            assert_eq!(s.inspect(h).unwrap().pending, 15)
        }
        if tick == 46 {
            assert_eq!(s.inspect(h).unwrap().live, 15)
        }
    }
    assert_eq!(s.stats(1).admitted, 15);
    assert!(s.inspect(h).is_none());
    let mut s = State::EMPTY;
    let p = falls(384);
    let h = run(&mut s, &p);
    for tick in 1..=15 {
        s.step(&p, tick, &mut Empty)
    }
    assert_eq!(s.stop(&p, h, DRAIN, 0).status, ACCEPTED);
    let count = s.stats(0).admitted;
    for tick in 16..=150 {
        s.step(&p, tick, &mut Empty)
    }
    assert_eq!(s.stats(0).admitted, count);
    assert_eq!(s.stats(1).admitted, count * 3);
    assert!(s.inspect(h).is_none());
}

#[test]
fn analytic_surface_rows_expire_and_keep_sparse_identity() {
    let mut p = falls(384);
    p.emitters[0].render |= 1 << 12;
    let mut s = State::EMPTY;
    let h = run(&mut s, &p);
    let other = s.play(&p, 2, 7, [0., 2., 0.], 0).handle;
    let mut veils = vec![[0.; 24]; EMITTERS * INSTANCES];
    s.step(&p, 1, &mut Empty);
    assert_eq!(s.veils(&p, &mut veils), 17);
    assert_eq!(&veils[0][..4], &[-1., 3., 0., 160.]);
    assert_eq!(&veils[0][8..16], &[0., -1., 0., 1.5, 0., -9.81, 0., 0.]);
    assert_eq!(veils[0][20], 2.);
    assert!(veils[1..16].iter().flatten().all(|v| *v == 0.));
    assert_eq!(&veils[16][..4], &[-1., 5., 0., 80.]);
    assert_eq!(veils[16][23], 0.08);
    s.pause(other);
    s.stop(&p, h, CLEAR, 0);
    s.step(&p, 2, &mut Empty);
    assert_eq!(s.veils(&p, &mut veils), 17);
    assert_eq!(veils[16][23], -0.08);
    assert_eq!(veils[0], [0.; 24]);
    s.stop(&p, other, CLEAR, 0);
    assert_eq!(s.veils(&p, &mut veils), 0);
    assert!(veils.iter().flatten().all(|v| *v == 0.));
}

#[test]
fn atomic_creation_and_exact_burst_receipts() {
    let mut p = falls(384);
    p.params[0].smooth = 1.;
    save("overrides.plan", p.encoded());
    let mut s = State::EMPTY;
    let set = [key("flow"), 0, 0, 0];
    let mut values = [[0.; 4]; 4];
    values[0][0] = 2.;
    assert_eq!(
        s.play_set(&p, 7, 0, [0.; 3], 0, 2, set, values).status,
        REJECTED
    );
    assert_eq!(s.receipt(7).status, MISSING);
    assert_eq!(
        s.play_set(&p, 7, 0, [0.; 3], 0, 2, [key("flow"); 4], values)
            .status,
        REJECTED
    );
    let r = s.play_set(&p, 7, 0, [0.; 3], 0, 1, set, values);
    assert_eq!((r.handle, r.status), (257, ACCEPTED));
    let h = r.handle;
    assert_eq!(s.inspect(h).unwrap().params[0], values[0]);
    assert_eq!(s.inspect(h).unwrap().targets[0], values[0]);
    assert_eq!(
        s.play_set(&p, 7, 0, [0.; 3], 0, 1, set, [[0.; 4]; 4])
            .status,
        DUPLICATE
    );
    assert_eq!(s.inspect(h).unwrap().params[0], values[0]);
    s.pause(h);
    for (id, n) in [(8, 256), (9, 200), (10, 10)] {
        assert_eq!(s.burst(&p, h, id, key("spray"), n).status, QUEUED);
    }
    s.step(&p, 1, &mut Empty);
    assert_eq!(s.receipt(8).status, QUEUED);
    s.resume(h);
    s.step(&p, 2, &mut Empty);
    assert_eq!(s.stats(0).admitted, 2, "override applies without a warmup");
    let r = s.receipt(8);
    assert_eq!(
        (r.status, r.admitted, r.dropped, r.applied_tick),
        (ACCEPTED, 256, 0, 2)
    );
    let r = s.receipt(9);
    assert_eq!(
        (r.status, r.admitted, r.dropped, r.applied_tick),
        (PARTIAL, 128, 72, 2)
    );
    let r = s.receipt(10);
    assert_eq!(
        (r.status, r.admitted, r.dropped, r.applied_tick),
        (FULL, 0, 10, 2)
    );
    assert_eq!(s.burst(&p, h, 9, key("spray"), 1).status, DUPLICATE);
    s.set(&p, h, key("flow"), [0.; 4]);
    s.step(&p, 3, &mut Empty);
    assert!(s.inspect(h).unwrap().params[0][0] > 1.9);
    s.stop(&p, h, CLEAR, 0);
    assert_eq!(s.receipt(8).status, EXPIRED);
    p.param_count = 4;
    for i in 1..4 {
        p.params[i] = Param {
            key: 10 + i as u32,
            ..p.params[0]
        }
    }
    let keys = [key("flow"), 11, 12, 13];
    values[1][0] = 1.25;
    values[2][0] = 0.25;
    values[3][0] = 1.5;
    let mut invalid = values;
    invalid[3][0] = 2.01;
    assert_eq!(
        s.play_set(&p, 20, 0, [0.; 3], 0, 5, keys, values).status,
        REJECTED
    );
    assert_eq!(
        s.play_set(&p, 20, 0, [0.; 3], 0, 4, keys, invalid).status,
        REJECTED
    );
    let ok = s.play_set(&p, 20, 0, [0.; 3], 0, 4, keys, values);
    assert_eq!((ok.handle, ok.status), (513, ACCEPTED));
    assert_eq!(s.inspect(ok.handle).unwrap().params[..4], values);
    assert_eq!(s.inspect(ok.handle).unwrap().targets[..4], values);
    let zero = s.play_set(&p, 21, 0, [0.; 3], 0, 0, keys, values);
    assert_eq!(zero.status, ACCEPTED);
    assert_eq!(
        s.inspect(zero.handle).unwrap().params[0],
        p.params[0].default
    );
}

#[test]
fn adaptive_rate_hysteresis_recovery_and_burst_priority() {
    let mut p = one(100);
    p.emitters[0].rate = 60.;
    p.emitters[0].life = 0.1;
    save("quality.plan", p.encoded());
    let mut s = State::EMPTY;
    let h = play_once(&mut s, &p);
    let mut t = 0;
    for (pixels, multiplier) in [
        (50., 1.),
        (31., 1.),
        (24., 0.5),
        (34., 0.5),
        (40., 1.),
        (0., 0.),
        (2., 0.25),
        (70., 1.),
    ] {
        let q = Policy {
            pixels,
            ..Policy::default()
        };
        assert_eq!(s.quality(h, q).status, ACCEPTED);
        let start = s.stats(0);
        assert_eq!(s.inspect(h).unwrap().quality.multiplier, multiplier);
        for _ in 0..12 {
            t += 1;
            s.step(&p, t, &mut Empty)
        }
        let end = s.stats(0);
        assert_eq!(end.requested - start.requested, 12);
        assert_eq!(end.admitted - start.admitted, (12. * multiplier) as u32);
        assert_eq!(end.admitted + end.quality_dropped, end.requested);
        if pixels == 0. {
            assert_eq!(end.live, 0);
            s.burst(&p, h, 33, key("source"), 3);
            t += 1;
            s.step(&p, t, &mut Empty);
            assert_eq!(s.stats(0).live, 3);
        }
    }
    let x = s.inspect(h).unwrap().quality;
    assert_eq!(x.tier, 3);
    assert!(x.changes >= 4);
    assert_eq!(x.denied, s.stats(0).quality_dropped);
    assert_eq!(s.stats(0).live, 6);
    save_state("quality.state", &s, &p);
    assert_eq!(
        s.quality(
            h,
            Policy {
                cost: 0.,
                ..Policy::default()
            }
        )
        .status,
        REJECTED
    );
    assert_eq!(s.inspect(h).unwrap().quality.tier, 3);
}

#[test]
fn weighted_skinning_checks_pose_ticks_and_affine_input() {
    struct Bones {
        current: u32,
        stamp: u32,
        mismatch: bool,
    }
    impl Environment for Bones {
        fn anchor(&mut self, _: u32, s: &Socket) -> Result<Anchor, u32> {
            self.stamp = self.current + u32::from(self.mismatch && s.node == 5);
            Ok(Anchor {
                position: [self.current as f32, s.node as f32, 0.],
                ..Anchor::WORLD
            })
        }
        fn pose_tick(&self) -> Option<u32> {
            Some(self.stamp)
        }
    }
    let mut source = Bones {
        current: 17,
        stamp: 0,
        mismatch: false,
    };
    let a = Socket {
        part: key("Visual"),
        asset: key("rig"),
        ..Socket::default()
    };
    let bind = [
        1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., -1., 0., 1.,
    ];
    let mut skin = Skin {
        nodes: [1, 5, 2, 4],
        weights: [0.125, 0.625, 0.125, 0.125],
        inverse_bind: [bind; 4],
    };
    let mut s = State::EMPTY;
    let mut p = one(8);
    p.emitters[0].rate = 60.;
    let h = play_once(&mut s, &p);
    assert_eq!(s.skin(h, 8, a, skin, [0., 1., 0.]).status, ACCEPTED);
    s.step(&p, 17, &mut source);
    assert_eq!(s.inspect(h).unwrap().attachment_tick, 17);
    assert_eq!(s.particle(&p, 0, 0).unwrap().origin, [17., 4., 0.]);
    source.current = 18;
    source.mismatch = true;
    s.step(&p, 18, &mut source);
    assert_eq!(s.stats(0).live, 1);
    assert_ne!(s.inspect(h).unwrap().attachment_status, 0);
    source.current = 19;
    source.mismatch = false;
    s.step(&p, 19, &mut source);
    assert_eq!(s.particle(&p, 0, 1).unwrap().origin, [19., 4., 0.]);
    skin.inverse_bind[0][15] = 0.;
    assert_eq!(s.skin(h, 8, a, skin, [0.; 3]).status, REJECTED);
    skin.inverse_bind[0][15] = 1.;
    skin.weights[1] = 0.25;
    assert_eq!(s.skin(h, 8, a, skin, [0.; 3]).status, REJECTED);
}

#[test]
fn presentation_scaling_is_anchored_and_does_not_accumulate() {
    let mut p = one(8);
    p.emitters[0].flags = 1 << 8;
    assert!(!valid(&p));
    p.param_count = 1;
    let key = key("radius");
    p.params[0] = Param {
        key,
        max: [4.; 4],
        default: [2., 0., 0., 0.],
        ..Param::default()
    };
    p.emitters[0].a = [1., 0.5, 0.];
    p.emitters[0].rate = 60.;
    assert!(valid(&p));
    let mut s = State::EMPTY;
    let h = s.play(&p, 10, 0, [3., 1., -2.], 0).handle;
    let mut packet = [[0; 16]; 8];
    let mut extra = [[0; 4]; 8];
    let xyz = |v: &[u32]| {
        [
            f32::from_bits(v[0]),
            f32::from_bits(v[1]),
            f32::from_bits(v[2]),
        ]
    };
    s.step(&p, 1, &mut Empty);
    assert_eq!(s.pack(&p, &mut packet, &mut extra), 1);
    assert_eq!(xyz(&packet[0]), [5., 2., -2.]);
    assert_eq!(xyz(&extra[0]), xyz(&packet[0]));
    assert_eq!(s.particle(&p, 0, 0).unwrap().body.position, [4., 1.5, -2.]);
    s.place(h, [4., 1., -2.]);
    s.set(&p, h, key, [3., 0., 0., 0.]);
    s.step(&p, 2, &mut Empty);
    assert_eq!(s.pack(&p, &mut packet, &mut extra), 2);
    assert_eq!(xyz(&packet[0]), [4., 2.5, -2.]);
    assert_eq!(xyz(&extra[0]), [6., 2.5, -2.]);
    assert_eq!(xyz(&packet[1]), xyz(&extra[1]));
    assert_eq!(s.particle(&p, 0, 0).unwrap().body.position, [4., 1.5, -2.]);
    s.pause(h);
    s.step(&p, 3, &mut Empty);
    s.pack(&p, &mut packet, &mut extra);
    assert_eq!(xyz(&extra[0]), xyz(&packet[0]));
}
#[test]
fn strip_keeps_fractional_spacing_when_paused_and_breaks_after_loss() {
    let mut p = one(3);
    p.emitters[0].render = 4;
    p.emitters[0].per_metre = 2.;
    p.emitters[0].teleport = 4.;
    for bridge in [false, true] {
        p.emitters[0].flags = if bridge { 4 } else { 0 };
        let mut s = State::EMPTY;
        let a = play_once(&mut s,&p);
        let b = s.play(&p,4,456,[0.;3],0).handle;
        let mut rows=[[0;16];3];
        s.step(&p,1,&mut Empty);
        s.place(a,[0.75,0.,0.]);
        s.step(&p,2,&mut Empty);
        assert_eq!(s.rows(&p,&mut rows),1);
        s.pause(a);
        s.step(&p,3,&mut Empty);
        s.resume(a);
        s.step(&p,4,&mut Empty);
        s.place(a,[1.,0.,0.]);
        s.step(&p,5,&mut Empty);
        assert_eq!(s.rows(&p,&mut rows),2);
        assert_eq!(rows[1][14] & (1<<11),0);
        // Make a one-knot hole, then release the other instance.
        s.place(b,[0.5,0.,0.]);
        s.step(&p,6,&mut Empty);
        s.place(a,[1.5,0.,0.]);
        s.step(&p,7,&mut Empty);
        assert_eq!(s.stats(0).dropped,1);
        s.stop(&p,b,CLEAR,0);
        s.place(a,[2.,0.,0.]);
        s.step(&p,8,&mut Empty);
        assert_eq!(s.rows(&p,&mut rows),3);
        assert_eq!(rows[2][14] & (1<<11) != 0,!bridge);
    }
}

#[test]
fn moving_during_pause_does_not_emit_or_join_the_skipped_path() {
    let mut p=one(16);
    p.emitters[0].render=4;
    p.emitters[0].per_metre=2.;
    let mut s=State::EMPTY;
    let a=play_once(&mut s,&p);
    let mut rows=[[0;16];16];
    s.step(&p,1,&mut Empty);
    s.place(a,[1.,0.,0.]);
    s.step(&p,2,&mut Empty);
    s.pause(a);
    s.place(a,[10.,0.,0.]);
    s.step(&p,3,&mut Empty);
    s.resume(a);
    s.step(&p,4,&mut Empty);
    assert_eq!(s.stats(0).requested,2);
    s.place(a,[11.,0.,0.]);
    s.step(&p,5,&mut Empty);
    assert_eq!(s.rows(&p,&mut rows),4);
    assert_ne!(rows[2][14] & (1<<11),0);
    assert_eq!(rows[3][14] & (1<<11),0);
}
