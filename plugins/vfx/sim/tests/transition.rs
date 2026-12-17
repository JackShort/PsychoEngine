#![allow(dead_code)]
#[path = "../../modules/runtime.rs"]
mod ir;
#[path = "../../plan.rs"]
mod plan;
#[path = "../mod.rs"]
mod sim;
use plan::*;
use sim::transition::*;
use sim::*;

fn number(key: u32, x: f32) -> Param {
    Param {
        key,
        default: [x, 0., 0., 0.],
        min: [0.; 4],
        max: [1.; 4],
        ..Param::default()
    }
}

fn original() -> Plan {
    let mut p = Plan {
        magic: MAGIC,
        seed: 41,
        key: 17,
        emitter_count: 2,
        param_count: 3,
        ..Plan::default()
    };
    p.params[0] = Param {
        smooth: 0.5,
        ..number(101, 0.2)
    };
    p.params[1] = Param {
        kind: 5,
        default: [1.; 4],
        ..number(202, 1.)
    };
    p.params[2] = Param {
        binding: 1,
        ..number(303, 0.)
    };
    for j in 0..2 {
        p.emitters[j] = Emitter {
            key: 10 + j as u32,
            first: 16 * j as u32,
            capacity: 16,
            life: 2.,
            tint: [1.; 4],
            width: 0.1,
            stretch: 1.,
            render: 1,
            ..Emitter::default()
        };
    }
    p.emitters[0].event_count = 1;
    p.emitters[0].events[0] = Event {
        on: 3,
        target: 1,
        count: 3,
        ..Event::default()
    };
    assert!(valid(&p));
    p
}
fn replacement(p: &Plan) -> Plan {
    let mut next = *p;
    next.seed = 86;
    next.param_count = 4;
    next.params[0] = number(404, 0.7);
    next.params[1] = p.params[2];
    next.params[2] = p.params[1];
    next.params[3] = p.params[0];
    next.emitters[0].key = 123;
    next.emitters[0].capacity = 4;
    next.emitters[0].event_count = 0;
    next.emitters[0].rate = 60.;
    next.emitters[1].first = 4;
    assert!(valid(&next));
    next
}

struct Moving;
impl Environment for Moving {
    fn anchor(&mut self, owner: u32, socket: &Socket) -> Result<Anchor, u32> {
        assert_eq!((owner, socket.part, socket.node), (7, 88, 12));
        Ok(Anchor {
            position: [3., 0., 0.],
            ..Anchor::WORLD
        })
    }
}

fn snapshot(state: &State) -> Vec<u8> {
    // The guest checkpoint has an explicitly numeric layout.
    unsafe { std::slice::from_raw_parts((state as *const State).cast(), STATE_BYTES).to_vec() }
}

fn pool(replace:bool,child:bool)->Plan{
    let mut p=original();
    p.emitters[0].capacity=4;
    p.emitters[0].rate=0.01;
    p.emitters[0].flags=u32::from(replace)<<1; // replaceOldest
    p.emitters[0].event_count=u32::from(child);
    p.emitters[1].first=4;
    p.emitters[1].capacity=4;
    assert!(valid(&p));
    p
}
fn ranked(s:&mut State,p:&Plan,request:u32,priority:u32)->Reply{
    s.start_priority(p,0,request,5,[0.;3],0,priority,0,[0;4],[[0.;4];4])
}
fn owners(s:&State,p:&Plan,e:usize)->Vec<u32>{
    (0..s.stats(e).live).map(|i|s.particle(p,e,i as usize).unwrap().handle).collect()
}
#[test]
fn stable_ties_and_protected_fifo(){
    for replace in [false,true]{
        let p=pool(replace,false);
        for (low,high) in [(0,0),(128,128),(0,1),(99,255)]{
            let mut s=Box::new(State::EMPTY);
            let a=ranked(&mut s,&p,1,low).handle;
            let b=ranked(&mut s,&p,2,high).handle;
            assert_eq!(s.burst(&p,a,3,10,3).status,QUEUED);
            assert_eq!(s.burst(&p,b,4,10,3).status,QUEUED);
            s.step(&p,1,&mut Empty);
            if low!=high{
                assert_eq!(owners(&s,&p,0),[b,b,b,a]);
                assert_eq!(s.receipt(3).admitted,1);
                assert_eq!(s.receipt(4).admitted,3);
                assert_eq!(s.stats(0).dropped,2);
                assert_eq!(s.stats(0).recycled,0);
            }else if replace{
                assert_eq!(owners(&s,&p,0),[a,b,b,b]);
                assert_eq!(s.stats(0).recycled,2);
            }else{assert_eq!(owners(&s,&p,0),[a,a,a,b]);}
        }
    }
}

#[test]
fn changing_rank_reorders_next_step_delivery_and_respects_pause(){
    for pause in [false,true]{
        let p=pool(false,true);
        let mut s=Box::new(State::EMPTY);
        let a=s.play(&p,1,4,[0.;3],0).handle;
        let b=s.play(&p,2,5,[0.;3],0).handle;
        s.burst(&p,a,3,10,1);
        s.burst(&p,b,4,10,1);
        s.step(&p,1,&mut Empty);
        assert_eq!(s.queued(),2);
        s.priority(b,20);
        if pause{s.pause(b);}
        s.step(&p,2,&mut Empty);
        if pause{
            assert_eq!(owners(&s,&p,1),[a,a,a]);
            assert_eq!(s.queued(),1);
            s.resume(b);
            s.step(&p,3,&mut Empty);
            assert_eq!(owners(&s,&p,1),[a,a,a,b]);
        }else{assert_eq!(owners(&s,&p,1),[b,b,b,a]);}
        assert_eq!(s.stats(1).dropped,2);
    }
}

#[test]
fn default_compatibility_invalid_retry_and_reconfigure(){
    let p=pool(true,false);
    let mut old=Box::new(State::EMPTY);
    let mut s=Box::new(State::EMPTY);
    assert_eq!(ranked(&mut s,&p,1,256).status,REJECTED);
    let h=ranked(&mut s,&p,1,0).handle;
    assert_eq!(old.play(&p,1,5,[0.;3],0).handle,h);
    assert_eq!(s.priority(h+1,42).status,EXPIRED);
    assert_eq!(s.priority(h,256).status,REJECTED);
    for t in 1..=6{
        for state in [&mut s,&mut old]{
            state.burst(&p,h,t+1,10,3);
            state.step(&p,t,&mut Empty);
        }
        assert_eq!(snapshot(&s),snapshot(&old));
    }
    assert_eq!(s.priority(h,245).status,ACCEPTED);
    s.comfort(h,true);
    assert_eq!(ranked(&mut s,&p,1,10).status,DUPLICATE);
    assert_eq!(s.inspect(h).unwrap().quality.priority(),245);
    let mut fixed=p;
    for e in &mut fixed.emitters[..2]{e.flags|=FIXED_QUALITY;}
    assert_eq!(s.reconfigure(&p,&fixed).status,ACCEPTED);
    assert_eq!(s.inspect(h).unwrap().quality.priority(),245);
    assert!(s.inspect(h).unwrap().quality.reduced());
    assert_eq!(s.reconfigure(&fixed,&p).status,ACCEPTED);
    assert_eq!(s.inspect(h).unwrap().quality.priority(),245);
    assert_eq!(STATE_BYTES,403752);
}

#[test]
fn topology_restarts_with_same_instance_controls_and_attachment() {
    assert_eq!(STATE_BYTES, 403752);
    let old = original();
    let next = replacement(&old);
    let mut s = Box::new(State::EMPTY);
    let h = s.play(&old, 1, 71, [0.; 3], 0).handle;
    let socket = Socket {
        part: 88,
        node: 12,
        ..Socket::default()
    };
    assert_eq!(s.socket(h, 7, socket, [0., 1., 0.]).status, ACCEPTED);
    s.set(&old, h, 101, [0.9, 0., 0., 0.]);
    s.set(&old, h, 202, [0.1, 0.2, 0.3, 0.4]);
    s.comfort(h, true);
    assert_eq!(s.burst(&old, h, 2, 10, 2).status, QUEUED);
    s.step(&old, 1, &mut Moving);
    s.pause(h);
    assert_eq!(s.burst(&old, h, 3, 10, 4).status, QUEUED);
    let before = *s.inspect(h).unwrap();
    let report = s.reconfigure(&old, &next);
    assert_eq!(
        (
            report.status,
            report.tick,
            report.kept_instances,
            report.paused_instances
        ),
        (ACCEPTED, 1, 1, 1)
    );
    assert_eq!(
        (report.kept_parameters, report.initialized_parameters),
        (2, 2)
    );
    assert_eq!(
        (
            report.cleared_particles,
            report.cleared_groups,
            report.cleared_child_requests
        ),
        (2, 2, 6)
    );
    assert_eq!((report.cancelled_bursts, report.cancelled_births), (1, 4));
    assert_eq!(s.queued(), 0);
    assert_eq!(s.receipt(2).admitted, 2);
    let cancelled = s.receipt(3);
    assert_eq!(
        (cancelled.status, cancelled.dropped, cancelled.applied_tick),
        (REJECTED, 4, 1)
    );
    assert_eq!(s.burst(&next, h, 3, 123, 4).status, DUPLICATE);
    assert_eq!(s.play(&next, 1, 71, [0.; 3], 0).status, DUPLICATE);
    let v = s.inspect(h).unwrap();
    assert_eq!(
        (v.seed, v.lifecycle(), v.owner, v.socket.node),
        (before.seed, PAUSED, 7, 12)
    );
    assert_eq!(v.position(), [3., 1., 0.]);
    assert!(v.quality.reduced());
    assert_eq!((v.ticks, v.live, v.pending), (0, 0, 0));
    assert_eq!(v.params[0], next.params[0].default);
    assert_eq!(v.params[1], next.params[1].default);
    assert_eq!(v.params[2], before.params[1]);
    assert_eq!(v.params[3], before.params[0]);
    assert_eq!(v.targets[3], before.targets[0]);
    let saved = snapshot(&s);
    s.step(&next, 1, &mut Moving);
    assert_eq!(snapshot(&s), saved);
    s.step(&next, 2, &mut Moving);
    assert_eq!(s.stats(0).live, 0);
    s.resume(h);
    s.step(&next, 3, &mut Moving);
    assert_eq!((s.stats(0).live, s.stats(1).live), (1, 0));
    assert_eq!(s.particle(&next, 0, 0).unwrap().born, 3);
    assert_eq!(s.stop(&next, h, CLEAR, 0).status, ACCEPTED);
    let next_handle = s.play(&next, 4, 1, [0.; 3], 0).handle;
    assert!(next_handle > h);
    assert_eq!(s.pause(h).status, EXPIRED);
    assert_eq!(s.burst(&next, h, 3, 123, 1).status, EXPIRED);
}

#[test]
fn restarting_a_seed_does_not_reuse_the_retired_particle_or_event_id() {
    let mut p = original();
    p.emitters[0].rate = 60.;
    let mut s = Box::new(State::EMPTY);
    s.play(&p, 1, 17, [0.; 3], 0);
    s.step(&p, 1, &mut Empty);
    let old = s.event(&p, 0).unwrap();
    let mut changed = p;
    changed.emitters[0].width *= 2.;
    assert_eq!(s.reconfigure(&p, &changed).status, ACCEPTED);
    assert_eq!(s.queued(), 0);
    assert!(s.particle(&changed, 0, 0).is_none());
    s.step(&changed, 2, &mut Empty);
    let fresh = s.event(&changed, 0).unwrap();
    assert_eq!(fresh.handle, old.handle);
    assert_ne!(fresh.parent, old.parent);
    assert_eq!(fresh.ordinal, old.ordinal + 1);
    assert_eq!(s.stats(1).live, 0);
}

#[test]
fn rejects_the_entire_change_before_modifying_any_instance() {
    let p = original();
    let mut s = Box::new(State::EMPTY);
    let a = s.play(&p, 1, 2, [0.; 3], 0).handle;
    let b = s.play(&p, 2, 3, [1.; 3], 0).handle;
    s.set(&p, b, 101, [0.9, 0., 0., 0.]);
    s.burst(&p, a, 33, 10, 1);
    s.step(&p, 1, &mut Empty);
    s.burst(&p, b, 44, 10, 2);
    let before = snapshot(&s);
    for (expected, edit) in [
        (
            OUT_OF_RANGE,
            (|p: &mut Plan| p.params[3].max[0] = 0.5) as fn(&mut Plan),
        ),
        (CONTROL_CHANGED, |p| p.params[3].binding = 1),
        (CONTROL_MISSING, |p| p.params[3].key = 900),
        (CONTROL_CHANGED, |p| p.params[3].kind = 4),
        (SYSTEM_CHANGED, |p| p.key = 900),
        (BAD_PLAN, |p| p.magic = 0),
    ] {
        let mut changed = replacement(&p);
        edit(&mut changed);
        let report = s.reconfigure(&p, &changed);
        assert_eq!((report.status, report.reason), (REJECTED, expected));
        if expected == OUT_OF_RANGE {
            assert_eq!((report.failed_handle, report.failed_key), (b, 101))
        }
        assert!(snapshot(&s) == before);
    }
}

#[test]
fn linked_members_match_by_key_and_cannot_take_another_members_controls() {
    let mut p = original();
    p.emitters[0].event_count = 0;
    p.members[..2].copy_from_slice(&[51, 52]);
    p.emitter_salts[..2].copy_from_slice(&[151, 152]);
    p.param_members[..3].copy_from_slice(&[51, 52, 51]);
    assert!(valid(&p));
    let mut s = Box::new(State::EMPTY);
    let left = s.start(&p, 51, 1, 3, [0.; 3], 0).handle;
    let right = s.start(&p, 52, 2, 4, [0.; 3], 0).handle;
    assert_eq!(s.set(&p, left, 101, [0.7, 0., 0., 0.]).status, ACCEPTED);
    assert_eq!(s.set(&p, right, 202, [0.4; 4]).status, ACCEPTED);
    let mut next = p;
    next.members.swap(0, 1);
    next.params.swap(0, 1);
    next.param_members.swap(0, 1);
    next.params[1].smooth = 0.;
    next.param_members[0] = 51;
    assert_eq!(s.reconfigure(&p, &next).reason, CONTROL_CHANGED);
    next.members[0] = 51;
    assert_eq!(s.reconfigure(&p, &next).reason, EFFECT_MISSING);
    next.members[0] = 52;
    next.param_members[0] = 52;
    let report = s.reconfigure(&p, &next);
    assert_eq!(
        (
            report.status,
            report.kept_instances,
            report.snapped_parameters
        ),
        (ACCEPTED, 2, 1)
    );
    assert_eq!(s.inspect(left).unwrap().params[1][0], 0.7);
    assert_eq!(s.inspect(right).unwrap().params[0], [0.4; 4]);
    assert_eq!(s.inspect(left).unwrap().params[0], next.params[0].default);
}

#[test]
fn enum_labels_are_opaque_and_stopping_instances_never_restart() {
    let mut p = original();
    p.params[0] = Param {
        kind: 3,
        ..number(101, 0.)
    };
    let mut s = Box::new(State::EMPTY);
    s.play(&p, 1, 3, [0.; 3], 0);
    assert_eq!(s.reconfigure(&p, &p).reason, ENUM_UNVERIFIABLE);
    let p = original();
    let mut s = Box::new(State::EMPTY);
    let h = s.play(&p, 1, 3, [0.; 3], 0).handle;
    s.burst(&p, h, 2, 10, 1);
    s.step(&p, 1, &mut Empty);
    assert_eq!(s.stop(&p, h, DRAIN, 0).status, ACCEPTED);
    let next = replacement(&p);
    assert_eq!(s.reconfigure(&p, &next).status, ACCEPTED);
    assert_eq!(s.inspect(h).unwrap().phase, DRAINING);
    s.step(&next, 2, &mut Empty);
    assert!(s.inspect(h).is_none());
    assert_eq!(s.stats(0).live, 0);
}
