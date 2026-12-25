//! Crowds of characters that walk, stand, watch and hunt. They must do the same on any number of
//! threads and after a save. `cost` measures what they cost in a tick, stage by stage.
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::OnceLock;
use std::time::Instant;
use world::{Project, Run, cook_rules, fixtures, parallel::with_threads};

fn clock() -> f64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_secs_f64() * 1e3
}
struct Rng(u32);
impl Rng {
    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        (self.0 >> 8) as f32 / 16777216.
    }
}
fn walker(id: &str, at: [f32; 2], turn: [f32; 2]) -> Value {
    // Sine and cosine differ in the last digit from one platform to another. A root does not.
    let [s, c] = turn.map(|v| v / (turn[0] * turn[0] + turn[1] * turn[1]).sqrt());
    json!({"id":id,"name":"Walker","components":{
        "Transform":{"translation":[at[0],0.9,at[1]],"rotation":[0.,s,0.,c]},
        "Driver":{},"Body":{"kind":"kinematic","shape":{"type":"capsule","radius":0.3,"halfHeight":0.6}}}})
}
/// Two streams that cross.
const STREET: &str = "function step(f){const actors={},n=N,s=S,out=Math.floor(f.tick/900)%2
  for(const id in f.actors){const i=+id.slice(1);if(id[0]!=='w')continue
    const p=f.actors[id].translation,far=(i%4<2)!==(out>0)?s-1:1-s
    actors[id]={navigate:{to:i%2?[far,0,HOME[i][1]]:[HOME[i][0],0,far],speed:1.2+(i%5)*0.1,acceptance:0.4}}}
  return {actors}} return {step}";
/// Everybody stands where they are. In "door" something moves above them.
const SQUARE: &str = "function step(f){const actors={}
  if(f.actors.door)actors.door={translation:[0,6,Math.sin(f.tick/30)]}
  for(const id in f.actors){if(id[0]!=='w')continue;const i=+id.slice(1);actors[id]={navigate:{to:[HOME[i][0],0,HOME[i][1]],speed:1.2,acceptance:0.5}}}
  return {actors}} return {step}";
/// Enemies look for one player, by eye and ear, and take cover.
const HUNT: &str = "function step(f){const actors={},npc={sounds:[],write:[],claims:[]},s=S*0.6,a=f.tick/240
  const at=[Math.cos(a)*s,0.9,Math.sin(a)*s];actors.player={translation:at}
  if(f.tick%20===0)npc.sounds.push({source:'player',category:'step',intensity:1})
  const queries={},ids=Object.keys(f.npc.agents)
  for(const id of ids){const v=f.npc.agents[id],i=+id.slice(1),seen=v.visible[0]
    if(seen&&v.decide)npc.write.push({agent:id,key:'last',value:seen.position,subject:'player'})
    const last=v.facts.last,h=v.heard[0]
    const to=last?last.value:h?h.origin:HOME[(i*7+Math.floor(f.tick/600))%HOME.length]
    actors[id]={navigate:{to:last||h?[to[0],0,to[2]]:[to[0],0,to[1]],speed:2,acceptance:0.8}}
    if((i+f.tick)%120===0){const spot=f.hits&&f.hits['q'+(i%8)];if(spot&&spot.candidates&&spot.candidates[0])npc.claims.push({agent:id,spot:spot.candidates[0].id,leaseTicks:200})}}
  for(let k=0;k<4;k++){const id=ids[(f.tick*4+k)%ids.length];queries['q'+k]={type:'spots',actor:id,from:{kind:'spots',tags:['cover'],unclaimed:true},criteria:[{kind:'distance',weight:1},{kind:'coverFrom',from:'player',weight:2}]}}
  return {actors,npc,queries}} return {step}";

fn scene(kind: &str, n: usize) -> Project {
    let mut rng = Rng(7919);
    let spacing = match kind {
        "square" | "door" => 0.8f32,
        "hunt" => 3.,
        _ => 1.8,
    };
    let side = (n as f32).sqrt().ceil() as usize;
    let half = side as f32 * spacing * 0.5 + 2.;
    let mut home = vec![];
    let mut entities = vec![
        json!({"id":"camera","name":"Camera","components":{"Transform":{"translation":[0,40,40]},"Camera":{"target":[0,0,0],"fov":45}}}),
    ];
    for i in 0..n {
        let jitter = (spacing - 0.7).max(0.) * 0.8;
        let at = [0, 1].map(|k| {
            let c = if k == 0 { i % side } else { i / side };
            (c as f32 + 0.5) * spacing - half + 2. + (rng.next() - 0.5) * jitter
        });
        let turn = [rng.next() * 2. - 1., rng.next() + 0.01];
        entities.push(walker(&format!("w{i:04}"), at, turn));
        home.push(at);
    }
    let targets: Vec<_> = (0..n).map(|i| format!("w{i:04}")).collect();
    let agents = |targets: &[String], policy: bool| {
        (0..n)
            .map(|i| {
                let mut a =
                    json!({"profile":"eyes","targets":targets,"team":if i%2==0{"a"}else{"b"}});
                if policy {
                    a["policy"] = json!("guard")
                }
                (format!("w{i:04}"), a)
            })
            .collect::<serde_json::Map<_, _>>()
    };
    let mut play = json!({"navigation":{"bounds":[-half,-half,half,half],"cell":0.5}});
    let script = match kind {
        "street" => STREET,
        "square" => SQUARE,
        "door" => {
            entities.push(json!({"id":"door","name":"Door","components":{"Transform":{"translation":[0,6,0]},"Driver":{},
                "Body":{"kind":"kinematic","shape":{"type":"box","halfExtents":[1,1,0.1]}}}}));
            SQUARE
        }
        // Nobody steers around anybody.
        "ghosts" => {
            play["navigation"]["avoidance"] = json!({"enabled":false});
            STREET
        }
        // The same people, each of whom looks at all the others.
        "watch" => {
            play["npc"] = json!({"profiles":{"eyes":{"range":8,"fov":120,"eye":[0,0.7,0],"proximity":2}},"agents":agents(&targets,false)});
            "function step(f){return {}} return {step}"
        }
        "hunt" => {
            entities.push(json!({"id":"player","name":"Player","components":{"Transform":{"translation":[half*0.6,0.9,0]},"Driver":{},
                "Body":{"kind":"kinematic","shape":{"type":"capsule","radius":0.3,"halfHeight":0.6}}}}));
            let mut spots = serde_json::Map::new();
            for k in 0..n / 10 {
                let at = [0, 1]
                    .map(|_| ((rng.next() * 2. - 1.) * (half - 3.) / spacing).round() * spacing);
                entities.push(json!({"id":format!("x{k:03}"),"name":"Wall","components":{"Transform":{"translation":[at[0],1.,at[1]]},
                    "Body":{"kind":"static","shape":{"type":"box","halfExtents":[0.9,1.,0.15]}}}}));
                for (s, z) in [("a", 0.8), ("b", -0.8)] {
                    spots.insert(
                        format!("s{k:03}{s}"),
                        json!({"position":[at[0],0,at[1]+z],"facing":[0,0,-z],"tags":["cover"]}),
                    );
                }
            }
            play["npc"] = json!({"profiles":{"eyes":{"range":30,"fov":120,"eye":[0,0.7,0],"hearing":25,"proximity":3}},
                "facts":{"last":{"type":"position","ttl":300}},"spots":spots,
                "policies":{"guard":{"entry":"rest","modes":{"rest":{},"chase":{}},"transitions":[
                    {"from":"rest","to":"chase","when":[{"sensor":"hasVisible"}]},{"from":"chase","to":"rest","when":[{"sensor":"hasVisible","value":false}]}]}},
                "agents":agents(&["player".into()],true)});
            HUNT
        }
        _ => panic!("no scene {kind}"),
    };
    let mut p = fixtures::example();
    p.kits.clear();
    p.game.requirements.clear();
    p.game.terrain = Some(serde_json::from_value(json!({"form":"flat","water":"dry"})).unwrap());
    p.game.play = Some(serde_json::from_value(play).unwrap());
    p.game.budgets = serde_json::from_value(
        json!({"simulation":{"receivingActors":100000,"actorChanges":100000}}),
    )
    .unwrap();
    p.scene = serde_json::from_value(json!({"schema":1,"scene":p.game.scene,"entities":entities}))
        .unwrap();
    let script = script
        .replace("HOME", "H")
        .replace("n=N,", "")
        .replace("S*", &format!("{half}*"))
        .replace("s=S", &format!("s={half}"));
    p.scripts.insert(
        p.game.rules.clone(),
        format!("const H={};{script}", json!(home)),
    );
    p
}

fn register() {
    pe_npc::register_sim();
    pe_navigation::register_sim();
}
fn cooked(p: &Project) -> Vec<u8> {
    p.validate().unwrap();
    cook_rules(&world::sdk::link(p, &p.scripts[&p.game.rules]).unwrap()).unwrap()
}

#[test]
fn a_crowd_does_the_same_on_any_number_of_threads_and_after_a_save() {
    register();
    for kind in ["street", "square", "door", "ghosts", "watch", "hunt"] {
        let p = scene(kind, 36);
        let code = cooked(&p);
        let play = |threads: usize| {
            with_threads(threads, || {
                let mut r = Run::new(&p, &code, 345, 0).unwrap();
                r.advance(12).unwrap();
                let (middle, saved) = (r.state.digest(), r.saved().unwrap());
                let then = r.state.clone();
                r.advance(12).unwrap();
                let end = r.state.digest();
                assert_ne!(middle, end);
                assert_eq!(then.digest(), middle, "{kind}: a later tick wrote into a state before it");
                // Back and forth.
                r.seek(5).unwrap();
                r.seek(12).unwrap();
                assert_eq!(r.state.digest(), middle, "{kind}: seek on {threads}");
                r.seek(24).unwrap();
                assert_eq!(r.state.digest(), end, "{kind}: seek on {threads}");
                // A state that was written down knows nothing of what was kept beside it.
                let mut opened = Run::new(&p, &code, 345, 0).unwrap();
                opened.resume(&saved).unwrap();
                assert_eq!(opened.state.digest(), middle, "{kind}: save on {threads}");
                opened.advance(12).unwrap();
                assert_eq!(opened.state.digest(), end, "{kind}: save on {threads}");
                end
            })
        };
        let alone = play(1);
        for threads in [3, 16] {
            assert_eq!(play(threads), alone, "{kind} on {threads} threads");
        }
    }
}

/// The scripts here read the position of an actor and nothing else of it.
fn named(mut p: Project) -> Project {
    p.game.play.as_mut().unwrap().actor_view =
        serde_json::from_value(json!({"fields":["translation"]})).unwrap();
    p
}

#[test]
fn a_crowd_does_the_same_when_the_script_names_its_fields() {
    register();
    for kind in ["street", "square", "door", "ghosts", "watch", "hunt"] {
        let all = scene(kind, 36);
        let some = named(all.clone());
        let mut runs = [&all, &some].map(|p| Run::new(p, &cooked(p), 345, 0).unwrap());
        for _ in 0..4 {
            let [a, b] = runs.each_mut().map(|r| {
                r.advance(30).unwrap();
                r.state.digest()
            });
            assert_eq!(a, b, "{kind}");
        }
    }
}

/// An engine that writes another `navigationRevision` for the same obstacles does the same in every
/// other respect. Its kept states no longer fit, and its saves open by their replay.
#[test]
fn a_save_with_other_revisions_opens_by_its_replay() {
    register();
    let p = scene("square", 16);
    let code = cooked(&p);
    let mut run = Run::new(&p, &code, 345, 0).unwrap();
    run.advance(40).unwrap();
    let mut saved = String::from_utf8(run.saved().unwrap()).unwrap();
    let field = "\"navigationRevision\":\"";
    let revisions: Vec<_> = saved.match_indices(field).map(|(at, _)| at + field.len()).collect();
    assert!(revisions.len() >= 16);
    for at in revisions {
        saved.replace_range(at..at + 8, "01234567");
    }
    let mut older = Run::new(&p, &code, 345, 0).unwrap();
    older.resume(saved.as_bytes()).unwrap();
    assert_ne!(older.state.digest(), run.state.digest());
    assert_eq!(older.state.seen(), run.state.seen());

    let mut save = run.recording();
    save.digest = older.state.digest();
    save.integrity.clear();
    save.integrity = world::fingerprint(&save);
    let mut now = Run::new(&p, &code, 345, 0).unwrap();
    let stale = now.restore_from(&save, &run.saved().unwrap(), vec![], vec![]);
    assert_eq!(stale, Err("recording_mismatch".into()));
    assert_eq!(now.restore(&save), Err("recording_mismatch".into()));
    // On a thread of its own, with the state of the plugin.
    let blank = now.blank().unwrap();
    let there = std::thread::spawn({
        let save = save.clone();
        move || {
            let mut replay = blank.wake().unwrap().replay(&save, &[], "").unwrap();
            while !replay.advance(|| true).unwrap() {}
            replay.finish().unwrap().rest()
        }
    });
    let mut there = there.join().unwrap().wake().unwrap();
    now.restore_across(&save).unwrap();
    assert_eq!(now.recording(), run.recording());
    for tick in 0..100 {
        assert!(there.saved().unwrap() == now.saved().unwrap(), "{tick} ticks later");
        there.step().unwrap();
        now.step().unwrap();
    }
}

/// `N`, `SCENE`, `T` (threads) and `TICKS` choose the case. With `VIEW=named` the script gets only
/// the field that it reads. Each stage has its median and 99 % in ms.
#[test]
#[ignore = "a measurement"]
fn cost() {
    register();
    let pick = |k: &str, all: &str| {
        std::env::var(k)
            .unwrap_or(all.into())
            .split(',')
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    let ticks: usize = pick("TICKS", "120")[0].parse().unwrap();
    for kind in pick("SCENE", "street,square,watch,hunt") {
        for n in pick("N", "100,300,1000") {
            let n: usize = n.parse().unwrap();
            let mut p = scene(&kind, n);
            if pick("VIEW", "all")[0] == "named" {
                p = named(p);
            }
            let code = cooked(&p);
            for t in pick("T", "1,16") {
                with_threads(t.parse().unwrap(), || {
                    let open = Instant::now();
                    let mut r = Run::new(&p, &code, 345, 0).unwrap();
                    let open = open.elapsed().as_secs_f64() * 1e3;
                    r.capture_profiles(clock);
                    let mut rows: BTreeMap<&str, Vec<f64>> = BTreeMap::new();
                    let run = Instant::now();
                    let mut done = 0;
                    for k in 0..ticks {
                        r.advance(1).unwrap();
                        done = k + 1;
                        let (_, stages) = r.profiles().ticks().last().unwrap();
                        for (name, a, b) in stages {
                            rows.entry(name.trim_start_matches("cpu."))
                                .or_default()
                                .push(b - a);
                        }
                        if run.elapsed().as_secs_f64() > 40. && k >= 8 {
                            break;
                        }
                    }
                    let one = |f: &mut dyn FnMut()| {
                        let a = Instant::now();
                        f();
                        a.elapsed().as_secs_f64() * 1e3
                    };
                    let mut digest = String::new();
                    let hash = one(&mut || digest = r.state.digest());
                    let copy = one(&mut || drop(r.state.clone()));
                    let mut out: Vec<_> = rows
                        .into_iter()
                        .map(|(k, mut v)| {
                            v.sort_by(f64::total_cmp);
                            (k, v[v.len() / 2], v[(v.len() * 99).div_ceil(100) - 1])
                        })
                        .collect();
                    out.sort_by(|a, b| b.1.total_cmp(&a.1));
                    print!(
                        "{kind} {n} x{t} ({done} ticks, open {open:.0}, digest {hash:.1}, clone {copy:.1}) {}:",
                        &digest[..12]
                    );
                    for (k, m, q) in out.iter().filter(|r| r.1 > 0.02 || r.2 > 0.5) {
                        print!(" {k} {m:.2}/{q:.2}");
                    }
                    println!();
                });
            }
        }
    }
}
