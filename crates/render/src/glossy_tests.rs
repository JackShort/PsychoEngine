use super::*;
use crate::{Game, Level, Renderer, render::native::Image8};
use art::{Vec3, vec2, vec3};
use serde_json::{Value, json};

const SIZE: [u32; 2] = [320, 180];

/// A metal floor of the given roughness in front of a tall glowing wall, red
/// on the left and blue on the right.
fn scene(roughness: f32) -> (Game, String, Vec<u8>) {
    scene_with(roughness, false, false)
}
/// The same, with a patch of `skin` out of sight under the floor, which gives
/// the renderer its skin light, and a material that streams virtual `tiles`.
fn scene_with(roughness: f32, skin: bool, tiles: bool) -> (Game, String, Vec<u8>) {
    scene_of(roughness, skin, tiles, None)
}
/// The same, with a metal plate close to the camera that is held like a weapon
/// or stands in the room.
fn scene_of(roughness: f32, skin: bool, tiles: bool, held: Option<bool>) -> (Game, String, Vec<u8>) {
    let mut stream = art::visual::Stream::default();
    let mut quad = |corners: [Vec3; 4], normal: Vec3, finish| {
        let (v, first) = (stream.vertices.len() as u32, stream.indices.len());
        let uv = [vec2(0., 0.), vec2(1., 0.), vec2(1., 1.), vec2(0., 1.)];
        stream.vertices.extend(corners.iter().zip(uv).map(|(&p, uv)| art::visual::ModelVertex::new(p, normal, uv)));
        stream.indices.extend([v, v + 1, v + 2, v, v + 2, v + 3]);
        let mut piece = art::visual::Piece::measure(&stream, first).unwrap();
        piece.material = finish;
        piece
    };
    let floor = quad(
        [vec3(-6., 0.5, 6.), vec3(6., 0.5, 6.), vec3(6., 0.5, -4.), vec3(-6., 0.5, -4.)],
        Vec3::Y,
        art::visual::Finish { color: [0.7, 0.7, 0.7, 1.], roughness, metallic: 1., ..Default::default() },
    );
    let mut wall = |from: f32, color: [f32; 3]| {
        quad(
            [vec3(from, 0.5, -4.), vec3(from + 6., 0.5, -4.), vec3(from + 6., 20., -4.), vec3(from, 20., -4.)],
            Vec3::Z,
            art::visual::Finish { color: [color[0], color[1], color[2], 1.], roughness: 0.9, glow: color, ..Default::default() },
        )
    };
    let walls = [wall(-6., [0.8, 0.02, 0.02]), wall(0., [0.02, 0.02, 0.8])];
    let hidden = skin.then(|| {
        let shading = world::shading::Shading { family: world::shading::Family::Skin, ..Default::default() };
        quad(
            [vec3(-1., 0.1, 1.), vec3(1., 0.1, 1.), vec3(1., 0.1, -1.), vec3(-1., 0.1, -1.)],
            Vec3::Y,
            art::visual::Finish { color: [0.8, 0.6, 0.5, 1.], roughness: 0.5, shading: Some(shading), ..Default::default() },
        )
    });
    let plate = held.map(|_| {
        quad(
            [vec3(-1.2, 1.4, 4.9), vec3(1.2, 1.4, 4.9), vec3(1.2, 1.4, 3.), vec3(-1.2, 1.4, 3.)],
            Vec3::Y,
            art::visual::Finish { color: [0.7, 0.7, 0.7, 1.], roughness, metallic: 1., ..Default::default() },
        )
    });
    let geometry = art::scene::Geometry { visuals: stream, ..Default::default() };
    let (page, base) = geometry.encode(0, "base.bin", 0);
    let mut manifest = art::scene::Manifest { version: 1, ..Default::default() };
    manifest.pages.push(page);
    if tiles {
        manifest.materials.push(art::material::Layer { slot: 0, id: "stone".into(), virtual_edge: Some(4096), ..Default::default() });
    }
    manifest.visuals.models.push(art::visual::Model { source: "room".into(), pieces: std::iter::once(floor).chain(walls).chain(hidden).collect(), ..Default::default() });
    manifest.visuals.slots.push(0);
    manifest.labels.insert(2000, "camera".into());
    manifest.labels.insert(2001, "room".into());
    if let Some(plate) = plate {
        manifest.visuals.models.push(art::visual::Model { source: "plate".into(), pieces: vec![plate], ..Default::default() });
        manifest.visuals.slots.push(1);
        manifest.labels.insert(2002, "plate".into());
    }
    let mut project = world::fixtures::example();
    project.game.requirements.clear();
    project.kits.clear();
    project.game.terrain = Some(world::Terrain::default());
    project.game.play = Some(world::Play::default());
    let asset = json!({"format":"model","digest":"abc","source":"room.glb","license":"fixture"});
    project.assets.insert("room".into(), serde_json::from_value(asset).unwrap());
    project.scene = serde_json::from_value(json!({"schema":1,"scene":project.game.scene,"entities":[
        {"id":"camera","name":"Camera","components":{"Transform":{"translation":[0,2,5]},"Camera":{"target":[0,1,0],"fov":50}}},
        {"id":"room","name":"Room","components":{"Transform":{"translation":[0,0,0]},"Visual":{"kind":"model","asset":"room"}}}
    ]}))
    .unwrap();
    if let Some(held) = held {
        let asset = json!({"format":"model","digest":"abd","source":"plate.glb","license":"fixture"});
        project.assets.insert("plate".into(), serde_json::from_value(asset).unwrap());
        let plate = json!({"id":"plate","name":"Plate","components":{"Transform":{"translation":[0,0,0]},"Visual":{"kind":"model","asset":"plate","viewmodel":held}}});
        project.scene.entities.push(serde_json::from_value(plate).unwrap());
    }
    let rules = "return {step(f){return {state:{t:f.tick}}}}";
    project.scripts.insert(project.game.rules.clone(), rules.into());
    let game = Game::new(&serde_json::to_string(&project).unwrap(), &world::cook_rules(rules).unwrap()).unwrap();
    (game, serde_json::to_string(&manifest).unwrap(), base)
}
struct Shot {
    picture: Image8,
    report: Value,
}
/// The picture after `frames` still ones, with `more` options.
fn shoot(roughness: f32, eye: [f32; 3], target: [f32; 3], frames: u32, more: Value) -> Shot {
    shoot_in(scene(roughness), eye, target, frames, more)
}
fn shoot_in((game, manifest, base): (Game, String, Vec<u8>), eye: [f32; 3], target: [f32; 3], frames: u32, more: Value) -> Shot {
    let level = Level { base, coarse: None };
    let mut r = Renderer::open_headless(&game, &manifest, false, SIZE[0], SIZE[1], 1., false, None, None, None, level).expect("open_headless");
    let mut options = json!({"eye":eye,"target":target,"fov":50});
    options.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
    let options = options.to_string();
    for _ in 1..frames {
        assert!(r.draw(&game, &options).unwrap());
    }
    r.request_capture();
    assert!(r.draw(&game, &options).unwrap());
    let picture = r.take_capture().unwrap().unwrap();
    Shot { picture, report: serde_json::from_str(&r.report()).unwrap() }
}
/// Red less blue on the floor just left of the middle and just right of it.
/// Only a reflection that still shows where the wall changes tells them apart.
fn sides(shot: &Shot) -> [f32; 2] {
    [40, 52].map(|percent| {
        let mut sum = 0.;
        let mut n = 0.;
        for y in SIZE[1] * 6 / 10..SIZE[1] * 8 / 10 {
            for x in SIZE[0] * percent / 100..SIZE[0] * (percent + 8) / 100 {
                let at = ((y * SIZE[0] + x) * 4) as usize;
                sum += shot.picture.rgba[at] as f32 - shot.picture.rgba[at + 2] as f32;
                n += 1.;
            }
        }
        sum / n
    })
}
fn contrast(shot: &Shot) -> f32 {
    let [left, right] = sides(shot);
    left - right
}
/// Identical draws can differ by the smallest step where a card's screen
/// derivatives do, so a few pixels may be one level apart.
fn same(a: &Shot, b: &Shot) -> bool {
    let apart = |(a, b): (&u8, &u8)| a.abs_diff(*b);
    let off = a.picture.rgba.iter().zip(&b.picture.rgba).map(apart);
    off.clone().max() <= Some(1) && off.filter(|&d| d > 0).count() <= a.picture.rgba.len() / 10_000
}
fn without(more: Value) -> Value {
    let mut out = json!({"shading":{"glossyPass":false}});
    out.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
    out
}
const EYE: [f32; 3] = [0., 2., 5.];
const AHEAD: [f32; 3] = [0., 1., 0.];
/// Down at the floor, so that the wall it reflects is out of the picture.
const DOWN: [f32; 3] = [0., 0.5, 3.2];

/// Red left of where the wall changes and blue right of it, in linear light,
/// over a tenth of the floor's width each.
fn beside_the_seam(pixels: &[f32]) -> [f32; 2] {
    [(4, 0), (5, 2)].map(|(tenth, channel)| {
        let [w, h] = SIZE.map(|n| n as usize);
        let mut sum = 0.;
        for y in h * 6 / 10..h * 8 / 10 {
            sum += (w * tenth / 10..w * (tenth + 1) / 10).map(|x| pixels[(y * w + x) * 4 + channel]).sum::<f32>();
        }
        sum / ((h * 8 / 10 - h * 6 / 10) * (w / 10)) as f32
    })
}
#[test]
fn a_glossy_floor_matches_the_path_traced_reference() {
    for roughness in [0.1, 0.2, 0.3] {
        let (game, manifest, base) = scene(roughness);
        let level = Level { base, coarse: None };
        let mut r = Renderer::open_headless(&game, &manifest, false, SIZE[0], SIZE[1], 1., false, None, None, None, level).expect("open_headless");
        let options = json!({"eye":EYE,"target":DOWN,"fov":50}).to_string();
        for _ in 0..40 {
            assert!(r.draw(&game, &options).unwrap());
        }
        let drawn = beside_the_seam(&r.resolved_now());
        let mut truth = [0.; 2];
        for _ in 0..4 {
            truth = beside_the_seam(&r.reference_frame_now(&game, r#"{"samples":64,"bounces":2}"#).unwrap().color);
        }
        println!("{roughness}: drawn {drawn:?}, reference {truth:?}");
        for k in 0..2 {
            assert!((drawn[k] / truth[k] - 1.).abs() < 0.06, "{roughness}: drawn {drawn:?}, reference {truth:?}");
        }
    }
}
/// Whether the wall is in the picture or only a traced ray can find it.
#[test]
fn a_reflection_does_not_need_the_wall_on_screen() {
    for (target, seen) in [(AHEAD, true), (DOWN, false)] {
        let pass = shoot(0.2, EYE, target, 24, json!({}));
        let bare = shoot(0.2, EYE, target, 24, json!({"shading":{"meshTracing":false,"glossyPass":false}}));
        let bytes = |s: &Shot| s.report["shading"]["meshTracing"]["glossyPass"]["targetBytes"].as_u64().unwrap();
        assert_eq!((bytes(&pass), bytes(&bare)), (Targets::bytes(SIZE) as u64, 0));
        println!("{target:?}: pass {:?}, no traced scene {:?}", sides(&pass), sides(&bare));
        assert!(contrast(&pass) > 100., "{target:?}: {}", contrast(&pass));
        assert!(seen || contrast(&bare) < 20., "{target:?}: {}", contrast(&bare));
    }
}
#[test]
fn held_metal_reflects_the_room_as_metal_in_the_room_does() {
    let look = |held: bool, more: Value| {
        let (game, manifest, base) = scene_of(0.2, false, false, Some(held));
        shoot_in((game, manifest, base), EYE, [0., 1.4, 4.1], 24, more)
    };
    let (held, placed) = (look(true, json!({})), look(false, json!({})));
    let blind = look(true, json!({"shading":{"meshTracing":false,"glossyPass":false}}));
    println!("{}: held {:?}, in the room {:?}, held without the traced scene {:?}", held.report["device"]["backend"], sides(&held), sides(&placed), sides(&blind));
    assert!(contrast(&placed) > 100. && contrast(&blind) < 20., "{} {}", contrast(&placed), contrast(&blind));
    for (a, b) in sides(&held).into_iter().zip(sides(&placed)) {
        assert!((a - b).abs() < 8., "{a} {b}");
    }
}
#[test]
fn a_mirror_keeps_its_ray_per_pixel() {
    let pass = shoot(0.03, EYE, AHEAD, 12, json!({}));
    let rays = shoot(0.03, EYE, AHEAD, 12, without(json!({})));
    assert!(contrast(&rays) > 40.);
    assert!(same(&pass, &rays), "the pass changed a smooth floor");
}
/// Skin light and tile requests leave no room for the notes or for the light
/// that the pass replaces. Whatever a world holds, and whether it opens with
/// it or takes it on later, the floor looks the same.
#[test]
fn skin_and_virtual_tiles_change_nothing_about_a_reflection() {
    let options = json!({"eye":EYE,"target":DOWN,"fov":50}).to_string();
    let open = |(game, manifest, base): &(Game, String, Vec<u8>)| {
        let level = Level { base: base.clone(), coarse: None };
        Renderer::open_headless(game, manifest, false, SIZE[0], SIZE[1], 1., false, None, None, None, level).expect("open_headless")
    };
    let look = |r: &mut Renderer, game: &Game| {
        for _ in 0..23 {
            assert!(r.draw(game, &options).unwrap());
        }
        r.request_capture();
        assert!(r.draw(game, &options).unwrap());
        let picture = r.take_capture().unwrap().unwrap();
        let shot = Shot { picture, report: serde_json::from_str(&r.report()).unwrap() };
        assert_eq!(shot.report["shading"]["meshTracing"]["glossyPass"]["drawn"], true);
        (contrast(&shot), shot.report["shading"]["subsurface"]["lightBytes"] != 0)
    };
    let worlds = [(false, false), (true, false), (true, true)].map(|(skin, tiles)| scene_with(0.2, skin, tiles));
    let mut taking = open(&worlds[0]);
    let (plain, _) = look(&mut taking, &worlds[0].0);
    for (i, world) in worlds.iter().enumerate().skip(1) {
        let opened = look(&mut open(world), &world.0);
        taking.replace_scene_now(&world.0, &world.1, &world.2, None, None).expect("replace_scene_now");
        let taken = look(&mut taking, &world.0);
        println!("world {i}: opened {opened:?}, taken on {taken:?}, plain {plain}");
        for (contrast, skin) in [opened, taken] {
            assert!(skin && (contrast / plain - 1.).abs() < 0.03, "world {i}: {contrast} {plain}");
        }
    }
}
/// All cards share the look. One that traces the forward pass in hardware does so here too.
#[test]
fn every_card_has_the_pass() {
    let shot = shoot(0.2, EYE, DOWN, 1, json!({}));
    let traced = shot.report["device"]["rayQueryPath"]["stages"].as_array().is_some_and(|s| s.contains(&json!("reflections")));
    let pass = &shot.report["shading"]["meshTracing"]["glossyPass"];
    println!("forward rays in hardware: {traced}, {pass}");
    assert_eq!((&pass["drawn"], &pass["rayQueries"], pass["targetBytes"] != 0), (&json!(true), &json!(traced), true));
}
#[test]
fn the_same_frames_give_the_same_picture() {
    let [a, b] = std::array::from_fn(|_| shoot(0.25, EYE, AHEAD, 10, json!({})));
    assert!(same(&a, &b));
}
#[test]
fn a_budget_without_room_keeps_a_ray_per_pixel() {
    let tight = shoot(0.2, EYE, AHEAD, 8, json!({"gpuBudgetMiB":1}));
    let rays = shoot(0.2, EYE, AHEAD, 8, without(json!({"gpuBudgetMiB":1})));
    assert_eq!(tight.report["shading"]["meshTracing"]["glossyPass"]["targetBytes"], 0);
    assert!(same(&tight, &rays));
}
#[test]
fn films_and_the_compact_profile_keep_a_ray_per_pixel() {
    use crate::quality::Quality;
    let start = |compact, film, asked: Value| Quality::new(compact, film, &serde_json::from_value(asked).unwrap(), 1080.).occlusion_range[3];
    assert_eq!(start(false, false, json!({})), SMOOTH);
    assert_eq!(start(false, true, json!({})), 0.);
    assert_eq!(start(true, false, json!({})), 0.);
    assert_eq!(start(true, false, json!({"glossyPass":true})), 0.);
    assert_eq!(start(false, false, json!({"glossyPass":false})), 0.);
    assert_eq!(start(false, false, json!({"meshTracing":false})), 0.);
}

/// Runs `entry` of a test shader on `groups` and reads its `rows` results.
fn run(name: &str, code: &str, entry: &str, groups: [u32; 2], rows: usize) -> Option<Vec<[f32; 4]>> {
    let (d, q) = crate::test_card::open(|a| a.limits())?;
    let pipeline = crate::gpu::cs(&d, &crate::gpu::shader(&d, name, &[&source(Keep::Apart), code].join("\n"), true), entry);
    let out = crate::gpu::empty(&d, "rows", w::BufferUsages::STORAGE | w::BufferUsages::COPY_SRC, rows * 16);
    let back = crate::gpu::empty(&d, "rows back", w::BufferUsages::MAP_READ | w::BufferUsages::COPY_DST, rows * 16);
    let layout = pipeline.get_bind_group_layout(2);
    let bind = d.create_bind_group(&w::BindGroupDescriptor { label: None, layout: &layout, entries: &[crate::gpu::buf(0, &out)] });
    let mut e = d.create_command_encoder(&Default::default());
    {
        let mut pass = e.begin_compute_pass(&Default::default());
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(2, &bind, &[]);
        pass.dispatch_workgroups(groups[0], groups[1], 1);
    }
    e.copy_buffer_to_buffer(&out, 0, &back, 0, rows as u64 * 16);
    q.submit([e.finish()]);
    back.map_async(w::MapMode::Read, .., |r| r.unwrap());
    d.poll(w::PollType::wait_indefinitely()).unwrap();
    Some(bytemuck::cast_slice(&back.get_mapped_range(..).unwrap()).to_vec())
}
/// Averages of what the trace and the filter divide, against sums over the
/// whole hemisphere: the lobe's directions must match their stated density.
#[test]
fn lobe_directions_match_their_density() {
    let code = "@group(2) @binding(0) var<storage,read_write> sums:array<vec4f>;
        @compute @workgroup_size(1) fn weigh_lobe(@builtin(global_invocation_id) id:vec3u){
            let a=array<f32,4>(.01,.04,.09,.17)[id.x];
            let c=array<f32,3>(.15,.5,.95)[id.y];
            let v=vec3f(sqrt(1.-c*c),0.,c);
            var got=0.;var sunk=0.;var facing=0.;
            for(var i=0u;i<16384u;i++){
                let u=fract((f32(i)+.5)*vec2f(.754877669,.569840296));
                let h=lobe_half(v,a,u);
                let l=reflect(-v,h.xyz);
                if l.z<=0.{sunk+=1.;continue;}
                got+=lobe_response(v,l,a)/h.w;
                facing+=l.z*lobe_response(v,l,a)/h.w;
            }
            // Half vectors on rings that close in on the lobe's middle.
            var whole=0.;var leaning=0.;
            for(var i=0u;i<256u;i++){for(var j=0u;j<128u;j++){
                let x=(f32(i)+.5)/256.;
                let k=a*x/(1.-x);
                let z=1./sqrt(1.+k*k);
                let phi=TAU*(f32(j)+.5)/128.;
                let h=vec3f(k*z*cos(phi),k*z*sin(phi),z);
                let l=reflect(-v,h);
                let vh=dot(v,h);
                if l.z<=0.||vh<=0.{continue;}
                let cell=TAU/128./256.*(a/((1.-x)*(1.-x)))*k*z*z*z*4.*vh;
                whole+=lobe_response(v,l,a)*cell;
                leaning+=l.z*lobe_response(v,l,a)*cell;
            }}
            sums[id.x+id.y*4u]=vec4f(got/16384.,whole,facing/16384.,leaning);
            sums[12u+id.x+id.y*4u]=vec4f(sunk/16384.,0.,0.,0.);
        }";
    let Some(sums) = run("lobe test", code, "weigh_lobe", [4, 3], 24) else { return };
    for (i, [got, whole, facing, leaning]) in sums[..12].iter().enumerate() {
        println!("{i}: {got:.4} {whole:.4}  {facing:.4} {leaning:.4}  sunk {:.4}", sums[12 + i][0]);
        assert!((got - whole).abs() < 0.02 && (facing - leaning).abs() < 0.02, "{i}: {:?}", sums[i]);
        assert!((0.6..1.01).contains(whole) && sums[12 + i][0] < 0.05, "{i}");
    }
}
/// The narrowest lobe here is 6 thousandths wide: normals must be kept much
/// finer than that, or the reflection moves in steps.
#[test]
fn a_note_keeps_normals_finer_than_the_narrowest_lobe() {
    let code = "@group(2) @binding(0) var<storage,read_write> kept:array<vec4f>;
        @compute @workgroup_size(64) fn keep_notes(@builtin(global_invocation_id) id:vec3u){
            let i=f32(id.x);
            let z=1.-(i+.5)/1024.;
            let n=vec3f(sqrt(1.-z*z)*vec2f(cos(i*2.399963),sin(i*2.399963)),z);
            let r=mix(.08,.42,f32(id.x%97u)/96.);
            let note=note_surface(n,r);
            kept[id.x]=vec4f(length(cross(n,noted_normal(note))),dot(n,noted_normal(note)),abs(r-noted_roughness(note)),f32(note!=0u&&note_from_light(note_in_light(note))==note));
        }";
    let Some(kept) = run("note test", code, "keep_notes", [32, 1], 2048) else { return };
    for (i, [away, along, rough, noted]) in kept.into_iter().enumerate() {
        assert!(away < SMOOTH * SMOOTH / 10. && along > 0., "{i}: {away} {along}");
        assert!(rough < 0.0041 && noted == 1., "{i}: {rough}");
    }
}
