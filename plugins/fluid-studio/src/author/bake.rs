//! `fluid.bake`: a simulated run as a film that particles play in a game, and
//! `fluid.export`: that film as a picture with a description beside it. The
//! game gets a surface and an emitter and nothing of the simulator.
use super::{
    explain,
    film::{self, Fire, Plane, Scene, Sheet},
    keep_picture,
    lens::{self, Film, Plan},
    round,
    sheet::{Tile, sheet},
    stored, tool, views, wait_for,
};
use crate::{
    doc::Doc,
    fault::Fault,
    order::{Camera, Channel, Shot},
};
use anyhow::{Result, bail, ensure};
use art::material;
use engine::{
    assets,
    error::{self, Args, fault},
    jobs::{self, NewJob},
    project,
    store::{self, Db, Session},
    surfaces::{self, Maps},
};
use serde_json::{Value, json};
use std::io::Cursor;
use world::{Asset, Project};

pub const OP: &str = "fluid.bake";
/// Edges that a transparent surface may have.
pub const EDGES: [u32; 3] = [2048, 1024, 512];
/// Bytes that the sheet may add to a game unless the request says otherwise.
pub const BYTES: u32 = 3 << 20;
/// Seconds that a looped particle lives, about. The emitter then has a new one
/// at the same place.
const LONG: f32 = 3600.;

pub fn bake(db: &Db, s: &Session, a: &Value) -> Result<Value> {
    s.require("stage")?;
    let done = match jobs::queued(db, s, OP, a)? {
        Some(job) => job,
        None => {
            // Say what is wrong with the request now, not in the job.
            let base = a.text("base")?;
            let p = store::read(&db.sql, base)?;
            let made = stored(&p, error::id(a.text("id")?)?)?.run()?;
            tool::place(db, &made.doc)?;
            Wish::new(&p, a)?;
            jobs::submit(db, s, a, NewJob { operation: OP, revision: base, args: json!({"request":a}), answer: json!({}), check: &|_| Ok(()) })?
        }
    };
    wait_for(db, s, a, &done, json!({"asset":target(a)?}))
}
fn target(a: &Value) -> Result<String> {
    Ok(error::id(&a.opt("as").map_or_else(|| format!("{}-film", a.text("id").unwrap_or_default()), str::to_owned))?.to_owned())
}

/// What a request asks for, checked.
struct Wish {
    asset: String,
    azimuth: f32,
    elevation: f32,
    frames: Option<u32>,
    ease: f32,
    edge: u32,
    bytes: u32,
    entity: Option<String>,
    position: Option<[f32; 3]>,
}
impl Wish {
    fn new(p: &Project, a: &Value) -> Result<Self> {
        let asset = target(a)?;
        if p.assets.get(&asset).is_some_and(|x| x.format != "surface") {
            return fault("id_taken", &format!("`{asset}` is another asset of this project."), json!({"fix":format!("as: \"{asset}-sheet\"")}));
        }
        let (azimuth, elevation) = match a.get("view") {
            None => (0., 0.),
            Some(v) => views::direction(v).map_err(explain)?,
        };
        let edge = a.int("size", EDGES[0])?;
        ensure!(EDGES.contains(&edge), "size must be 512, 1024 or 2048, the edge of the whole sheet in pixels");
        let frames = a.get("frames").map(|_| a.int("frames", 0)).transpose()?;
        ensure!(frames.is_none_or(|n| (4..=256).contains(&n)), "frames must be 4 to 256");
        let ease = a.get("ease").map_or(Some(1.), Value::as_f64).filter(|e| (1. ..=8.).contains(e));
        let Some(ease) = ease else { return fault("bad_ease", "`ease` is a number from 1 to 8, as an emitter has it.", json!({"fix":"ease: 1.5"})) };
        let bytes = a.int("maxBytes", BYTES)?;
        ensure!(bytes >= 16 << 10, "maxBytes must be at least 16384");
        let entity = a.opt("entity").map(|e| error::id(e).map(str::to_owned)).transpose()?;
        let position = a.get("position").map(|v| serde_json::from_value::<[f32; 3]>(v.clone())).transpose()?;
        ensure!(position.is_none() || entity.is_some(), "position needs an entity to put there");
        Ok(Self { asset, azimuth, elevation, frames, ease: ease as f32, edge, bytes, entity, position })
    }
}

fn empty<T>() -> Result<T> {
    fault("nothing_to_see", "Nothing in this simulation is thick enough to be seen.", json!({"fix":"Give the source more smoke, or look({ density: … }) a higher value. fluid.build shows it"}))
}
/// The job: simulate if needed, film, fit the sheet into its bytes, save.
pub fn job(db: &Db, s: &Session, a: &Value, watch: tool::Watch) -> Result<Value> {
    let base = a.text("base")?;
    let p = store::read(&db.sql, base)?;
    let id = a.text("id")?;
    let record = stored(&p, id)?;
    let doc = record.run()?.doc;
    let wish = Wish::new(&p, a)?;
    let place = tool::place(db, &doc)?;
    let run = tool::run(db, &place, &doc, watch)?;
    let Some(plan) = lens::plan(&doc, &run, wish.azimuth, wish.elevation, wish.frames, wish.ease) else { return empty() };
    // Kept beside the run, so that another size or name simulates nothing.
    let key = blake3::hash(&serde_json::to_vec(&json!([plan, wish.azimuth, wish.elevation]))?).to_hex()[..16].to_owned();
    let kept = place.beside(&format!("{key}.film"), || {
        let wide = draw(db, &place, &doc, &plan, &wish, watch)?;
        ensure!(wide.iter().all(Plane::sound), "a drawn picture holds something that is not a number");
        let Some((film, planes)) = trim(&plan, &wide) else { return empty() };
        let mut out = serde_json::to_vec(&film)?;
        out.push(b'\n');
        planes.iter().for_each(|p| out.extend(p.bytes()));
        Ok(out)
    })?;
    let head = kept.iter().position(|b| *b == b'\n').ok_or_else(|| anyhow::anyhow!("a kept film cannot be read"))?;
    let film: Film = serde_json::from_slice(&kept[..head])?;
    let (w, h) = (EDGES[0] / film.columns, EDGES[0] / film.rows);
    let planes: Vec<Plane> = kept[head + 1..].chunks_exact((w * h * 12) as usize).map(|b| Plane::read(w, h, b)).collect();
    ensure!(planes.len() == film.frames.len(), "a kept film cannot be read");
    let baked = Baked::new(&film, &planes, &wish)?;
    let mut told = notices(&doc, &run, &film, &wish);
    if baked.edge < wish.edge {
        told.push(format!("The sheet is {} pixels wide, as a larger one takes more than maxBytes: {}.", baked.edge, wish.bytes));
    }
    let emitter = emitter(&doc, &film, &baked.fire, &wish.asset);
    let mut out = report(&doc, &film, &baked, &wish);
    out["id"] = json!(id);
    out["asset"] = json!(wish.asset);
    out["emitter"] = emitter.clone();
    if let Some(light) = lamp(&film, &baked) {
        out["light"] = light;
    }
    let about = json!({"fluid":id,"digest":run.digest,"recipe":world::fingerprint(&serde_json::to_value(&record)?),"sheet":out["sheet"],"place":out["place"],"emitter":emitter});
    // Others may have worked on the branch meanwhile, so the film goes on top.
    for _ in 0..8 {
        let head = store::head(&db.sql, &s.branch)?;
        let request = json!({"base":head,"requestKey":format!("{}:{head}", world::fingerprint(a))});
        match db.edit(s, OP, &request, |p| save(db, p, &wish, &baked, &film, &about)) {
            Ok(edit) => {
                out["revision"] = edit["revision"].clone();
                out["bytes"] = edit["details"]["bytes"].clone();
                if !told.is_empty() {
                    out["notices"] = json!(told);
                }
                keep_picture(db, s, strip(&film, &planes, &baked, &doc)?, json!({"fluid":id,"asset":wish.asset}), &mut out)?;
                return Ok(out);
            }
            Err(_) if store::head(&db.sql, &s.branch)? != head => {}
            Err(e) => return Err(e),
        }
    }
    bail!("the branch changes too fast to add the film. Send the same request again")
}

/// Pixels along the picture of a plan for one of the finished film. The lens
/// is wider, and a pixel should be the mean of more than one.
const FINER: f32 = 2.;
/// Every moment of the plan, with room around it.
fn draw(db: &Db, place: &tool::Place, doc: &Doc, plan: &Plan, wish: &Wish, watch: tool::Watch) -> Result<Vec<Plane>> {
    let lens = &plan.lens;
    let count = plan.frames.len();
    // As many pixels as a square sheet has for each, in the shape of the lens.
    let edge = EDGES[0] as f32 * FINER / (count as f32).sqrt();
    let size = |x: f32| (x as u32).next_multiple_of(8);
    let (w, h) = (size(edge / lens.aspect.sqrt()), size(edge * lens.aspect.sqrt()));
    let [_, up, _] = lens::axes(wish.azimuth, wish.elevation);
    let burns = doc.burns();
    let mut shots = vec![];
    for (i, frame) in plan.frames.iter().enumerate() {
        let [wide, tall] = lens.size(i, count);
        let middle = glam::Vec3::from(lens.at) + up * (0.5 - lens.foot) * tall;
        let camera = Camera { azimuth: wish.azimuth, elevation: wish.elevation, zoom: 1., at: Some(middle.to_array()), span: Some([wide, tall]), width: w, height: h };
        shots.push(Shot { frame: *frame, channel: Channel::Light, camera: camera.clone() });
        if burns {
            shots.push(Shot { frame: *frame, channel: Channel::Glow, camera });
        }
    }
    let pictures = tool::film(db, place, doc, shots, watch)?;
    Ok(pictures.chunks(1 + usize::from(burns)).map(|p| Plane::new(w, h, &p[0], p.get(1).map(Vec::as_slice))).collect())
}
/// The film with a lens that fits what was drawn, and its pictures.
fn trim(plan: &Plan, wide: &[Plane]) -> Option<(Film, Vec<Plane>)> {
    let old = &plan.lens;
    let size = |lens: &lens::Lens, i: usize| lens.size(i, wide.len());
    let reach: Vec<_> = wide.iter().enumerate().map(|(i, p)| { let [w, h] = size(old, i); p.reach(old.foot).map(|[side, down, up]| [side * w, down * h, up * h]) }).collect();
    let film = lens::film(plan, &reach)?;
    let planes = wide.iter().enumerate().map(|(i, p)| {
        let ([w, h], [to_w, to_h]) = (size(old, i), size(&film.lens, i));
        let (half, top) = (to_w / w * 0.5, 1. - old.foot - (1. - film.lens.foot) * to_h / h);
        let mut out = p.cut([0.5 - half, top, 0.5 + half, top + to_h / h], EDGES[0] / film.columns, EDGES[0] / film.rows);
        out.fade(film.lens.foot < 0.01);
        out
    });
    let planes = planes.collect();
    Some((film, planes))
}

/// The finished sheet.
struct Baked {
    edge: u32,
    fire: Fire,
    maps: Maps,
    bytes: usize,
    /// Mean light of the fire, in all directions, and its height, for a lamp.
    shine: ([f32; 3], f32),
}
const FLAGS: u32 = material::ALPHA | material::MODEL;
impl Baked {
    fn new(film: &Film, planes: &[Plane], wish: &Wish) -> Result<Self> {
        let fire = Fire::fit(planes);
        let lens = &film.lens;
        let shine = film::shine(planes, lens.foot, |i| lens.size(i, planes.len()));
        let mut smaller: Vec<Plane>;
        let mut now = planes;
        for edge in EDGES {
            if edge < EDGES[0] {
                smaller = now.iter().map(Plane::half).collect();
                now = &smaller;
            }
            if edge > wish.edge {
                continue;
            }
            let mut out = Self { edge, fire, shine, bytes: 0, maps: maps(&Sheet::new(now, film.columns, &fire))? };
            out.bytes = out.encode(0)?.len();
            if out.bytes <= wish.bytes as usize {
                return Ok(out);
            }
            if edge == EDGES[2] {
                return fault("too_large", &format!("The smallest sheet of {} frames takes {} bytes.", film.frames.len(), out.bytes), json!({"fix":format!("maxBytes: {}, or fewer frames", out.bytes.next_multiple_of(1 << 16))}));
            }
        }
        bail!("no size fits")
    }
    fn encode(&self, slot: u32) -> Result<Vec<u8>> {
        self.maps.encode(slot, FLAGS, &json!({"textureEdge":self.edge}))
    }
    /// The sheet as a game reads it.
    fn read(&self) -> Result<Sheet> {
        largest(&self.encode(0)?)
    }
}
fn maps(sheet: &Sheet) -> Result<Maps> {
    let edge = sheet.edge;
    let image = |data: Vec<u8>| image::RgbaImage::from_raw(edge, edge, data).ok_or_else(|| anyhow::anyhow!("a sheet has the wrong size"));
    Ok(Maps { color: Some(image(sheet.rgba.clone())?), metallic: Some(image(sheet.heat.iter().flat_map(|h| [*h, *h, *h, 255]).collect())?), ..Maps::default() })
}
/// The finest level of a surface, as a sheet.
fn largest(content: &[u8]) -> Result<Sheet> {
    let levels = material::parse(content).map_err(anyhow::Error::msg)?;
    let best = levels.iter().max_by_key(|l| l.edge).ok_or_else(|| anyhow::anyhow!("the surface is empty"))?;
    let tile = best.decode().map_err(anyhow::Error::msg)?;
    Ok(Sheet { edge: tile.edge, heat: tile.response.chunks_exact(4).map(|p| p[3]).collect(), rgba: tile.color })
}

fn save(db: &Db, p: &mut Project, wish: &Wish, baked: &Baked, film: &Film, about: &Value) -> Result<Value> {
    // Another asset may have the name by now.
    ensure!(p.assets.get(&wish.asset).is_none_or(|a| a.format == "surface"), "`{}` is another asset by now", wish.asset);
    let wanted = json!({"flags":material::ALPHA});
    let (slot, flags) = surfaces::binding(p, &wish.asset, &json!({}), &wanted, material::ALPHA)?;
    ensure!(flags == FLAGS, "`{}` is a surface with another use. Give the film a name of its own with `as`", wish.asset);
    let content = baked.encode(slot)?;
    let levels: Vec<u32> = material::parse(&content).map_err(anyhow::Error::msg)?.iter().map(|t| t.edge).collect();
    let mut settings = json!({"slot":slot,"flags":flags,"importer":1,"levels":levels,"visualOnly":true});
    settings["film"] = about.clone();
    let source = json!({"uid":format!("{OP}:{}", about["fluid"].as_str().unwrap_or_default()),"license":"MIT","seller":"this project"});
    surfaces::stage(&db.root, p, &wish.asset, &source, "surface", &content, &settings, &json!({}))?;
    if let Some(entity) = &wish.entity {
        let at = wish.position.map(|at| std::array::from_fn::<f32, 3, _>(|k| at[k] + film.lens.at[k]));
        let emitter = serde_json::from_value(about["emitter"].clone())?;
        if let Some(e) = p.scene.entities.iter_mut().find(|e| e.id == *entity) {
            e.components.emitter = Some(emitter);
            if let Some(at) = at {
                e.components.transform.translation = at;
            }
        } else {
            let at = at.unwrap_or(film.lens.at);
            p.scene.entities.push(serde_json::from_value(json!({"id":entity,"name":entity,"components":{"Transform":{"translation":at},"Emitter":about["emitter"]}}))?);
        }
    }
    Ok(json!({"bytes":content.len()}))
}

/// The component that plays the film.
fn emitter(doc: &Doc, film: &Film, fire: &Fire, asset: &str) -> Value {
    let lens = &film.lens;
    let short = |x: f32| round(f64::from(x));
    let mut sheet = json!({"surface":asset,"columns":film.columns,"rows":film.rows,"gas":true,"seconds":short(film.seconds),"foot":short(lens.foot),"soft":short((lens.radius * 0.1).clamp(0.01, 100.))});
    if film.frames.len() as u32 != film.columns * film.rows {
        sheet["frames"] = json!(film.frames.len());
    }
    if film.ease > 1. {
        sheet["ease"] = json!(short(film.ease));
    }
    if lens.zoom[0] < 1. {
        sheet["zoom"] = json!(lens.zoom.map(short));
    }
    if fire.strength > 0. {
        sheet["fire"] = json!(short(fire.strength));
        sheet["fireColor"] = json!(film::hex(fire.color));
    } else {
        sheet["fire"] = json!(0);
    }
    let (life, rate) = if film.looped {
        (sheet["loop"], sheet["randomStart"], sheet["fade"]) = (json!(true), json!(true), json!([0, 0]));
        let life = (LONG / film.seconds).floor().max(1.) * film.seconds;
        (life, (1e8 / f64::from(life)).round() / 1e8)
    } else {
        // The last picture stays while it fades, the shorter the better.
        sheet["fade"] = json!([0, 0.35]);
        let count = film.frames.len();
        (film.seconds.min(film.time(count - 1) * count as f32 / (count - 1).max(1) as f32) * 1.15, 1e-4f64)
    };
    json!({
        "kind": "smoke",
        "rate": rate,
        "color": film::hex(film::color(doc.look.smoke)),
        "simulation": {
            "space": "world", "capacity": 2, "burst": 1, "lifetime": short(life),
            "velocity": [0, 0, 0], "spread": [0, 0, 0], "wind": 0, "spin": 0, "opacity": 1,
            "radius": [short(lens.radius), short(lens.radius)], "aspect": short(lens.aspect),
            "sheet": sheet,
        },
    })
}
/// A lamp with the fire's own light, for a fire that stays.
fn lamp(film: &Film, baked: &Baked) -> Option<Value> {
    let (light, high) = baked.shine;
    let most = light[0].max(light[1]).max(light[2]);
    if !film.looped || most <= 0. {
        return None;
    }
    // The engine's lamps light a surface at 1 m with 0.0159 for each lumen.
    let lumens = f64::from(most) / 0.0159;
    let reach = (f64::from(most) * 40.).sqrt().clamp(2., 200.);
    let at = film.lens.at;
    let place = [at[0], at[1] + high, at[2]].map(|x| round(f64::from(x)));
    Some(json!({"Light":{"color":film::hex(film::color(light.map(|x| x / most))),"lumens":round(lumens),"radius":round(reach)},"place":place}))
}
fn report(doc: &Doc, film: &Film, baked: &Baked, wish: &Wish) -> Value {
    let lens = &film.lens;
    let short = |x: f32| round(f64::from(x));
    let tall = 2. * lens.radius * lens.aspect;
    let pixels = [baked.edge / film.columns, baked.edge / film.rows];
    json!({
        "view": [wish.azimuth, wish.elevation],
        "place": lens.at.map(short),
        "size": [short(2. * lens.radius), short(tall)],
        "sheet": {
            "edge": baked.edge, "columns": film.columns, "rows": film.rows, "frames": film.frames.len(), "pixels": pixels,
            "from": round(f64::from(film.frames[0]) / f64::from(doc.fps)), "seconds": short(film.seconds), "loop": film.looped, "zoom": lens.zoom.map(short),
        },
        "maxBytes": wish.bytes,
        "graphicsBytes": if baked.edge > 512 { material::detail::paired_bc7_bytes(baked.edge) + material::detail::paired_bc7_bytes(512) } else { material::detail::paired_bc7_bytes(512) },
        // Where a pixel of the sheet is a pixel of a screen with 1080 lines
        // and a view of 60 degrees.
        "sharpFrom": round(f64::from(tall / pixels[1] as f32) * 1080. / (2. * 30f64.to_radians().tan())),
    })
}
/// What a film of this run cannot show.
fn notices(doc: &Doc, run: &crate::order::Run, film: &Film, wish: &Wish) -> Vec<String> {
    let mut told = vec![];
    if wish.elevation.abs() < 50. {
        told.push("The film is a picture from the side that turns with the camera. It looks wrong from straight above or below, when the camera flies through it, and nearer than sharpFrom it is soft.".to_owned());
    } else {
        told.push("The film is taken from above or below and turns with the camera, so it looks wrong from the side.".to_owned());
    }
    if let Some(l) = &run.limited {
        told.push(format!("The memory was full at {:.2} s, so the film ends there. See fluid.build.", l.frame as f32 / doc.fps));
    }
    let (same, fps) = film.twice();
    if !film.looped && same > 2 {
        told.push(format!("{same} pictures show the same moment as the one before. fluid({{ fps: {fps} }}) in the recipe gives each its own, or take fewer frames."));
    }
    // How far it is seen to either side of the particle.
    let [right, ..] = lens::axes(wish.azimuth, wish.elevation);
    let middle = right.dot(film.lens.at.into());
    let sides = run.moments.iter().filter_map(|m| m.visible).map(|b| lens::along(b, right)).fold([0f32; 2], |[l, r], (a, b)| [l.max(middle - a), r.max(b - middle)]);
    if sides[0].max(sides[1]) > 2. * sides[0].min(sides[1]) {
        told.push(format!("The gas leans {:.1} m to one side, so much of every picture is empty. The film is mirrored to agree with the sun, so it can lean either way in a game. Less wind in the recipe suits a film better.", sides[0].max(sides[1])));
    }
    if !film.looped && run.moments.first().is_some_and(|m| m.visible.is_some()) {
        told.push("The recipe does not loop, so the emitter plays it once. repeat({ seconds, blend }) makes a fire or a plume that stays.".to_owned());
    }
    if film.looped && doc.frames() > film.frames.len() as u32 && !doc.frames().is_multiple_of(film.frames.len() as u32) {
        told.push(format!("{} moments go into {} pictures unevenly. repeat({{ seconds: {} }}) makes them fit.", doc.frames(), film.frames.len(), views::short(film.frames.len() as f32 * (doc.frames() as f32 / film.frames.len() as f32).round() / doc.fps)));
    }
    told
}
/// Eight moments of the film as a particle shows them by day, beside what was
/// drawn. Read from the stored bytes, so it has the faults of the sheet too.
fn strip(film: &Film, planes: &[Plane], baked: &Baked, doc: &Doc) -> Result<image::RgbaImage> {
    let smoke = doc.look.smoke;
    let mut tiles = vec![];
    let count = film.frames.len();
    let stored = baked.read()?;
    let picture = |w: u32, h: u32, colors: Vec<[f32; 3]>| {
        let bytes = colors.into_iter().flat_map(|c| { let [r, g, b] = film::screen(c); [r, g, b, 255] }).collect();
        image::RgbaImage::from_raw(w, h, bytes).unwrap_or_default()
    };
    for i in 0..8.min(count) {
        let n = (i * (count - 1) / 7.min(count - 1).max(1)).min(count - 1);
        let label = format!("{} s", views::short(film.time(n)));
        let (w, h) = (baked.edge / film.columns, baked.edge / film.rows);
        let played = picture(w, h, stored.play(film.columns, film.rows, n as u32, &baked.fire, smoke, &Scene::DAY));
        let drawn = picture(planes[n].width, planes[n].height, Scene::DAY.studio(&planes[n], smoke));
        // Pixels of a sheet need not be square, those of a picture are.
        let (wide, tall) = if film.lens.aspect > 1. { ((256. / film.lens.aspect) as u32, 256) } else { (256, (256. * film.lens.aspect) as u32) };
        let fit = |im: &image::RgbaImage| image::imageops::resize(im, wide.max(8), tall.max(8), image::imageops::FilterType::Triangle);
        tiles.push((Tile { image: fit(&played), label: label.clone(), top: None }, Tile { image: fit(&drawn), label: "drawn".into(), top: None }));
    }
    let columns = tiles.len();
    let (played, drawn): (Vec<Tile>, Vec<Tile>) = tiles.into_iter().unzip();
    Ok(sheet(&played.into_iter().chain(drawn).collect::<Vec<_>>(), columns))
}

/// The film as a picture for other programs, with its description beside it.
pub fn export(db: &Db, s: &Session, a: &Value) -> Result<Value> {
    const OP: &str = "fluid.export";
    if let Some(old) = store::receipt(&db.sql, &s.actor, OP, store::request(a)?, a)? {
        return Ok(old);
    }
    let id = error::id(a.text("asset")?)?;
    let revision = engine::runner::resolve(db, s, a)?;
    let p = store::read(&db.sql, &revision)?;
    let film = |x: &&Asset| x.format == "surface" && x.settings["film"].is_object();
    let Some(asset) = p.assets.get(id).filter(film) else {
        let known: Vec<&str> = p.assets.iter().filter(|(_, x)| film(x)).map(|(k, _)| k.as_str()).collect();
        return fault("unknown_film", &format!("`{id}` is not a film that fluid.bake made."), json!({"known":known,"fix":known.first().map_or("Bake one with fluid.bake".to_owned(), |k| format!("asset: \"{k}\""))}));
    };
    let path = a.text("path")?;
    let Some(stem) = path.strip_suffix(".png").filter(|p| p.starts_with("dist/")) else {
        return Err(explain(Fault::new("bad_path", "`path` names a picture beneath dist.").fix(format!("path: \"dist/{id}.png\""))));
    };
    let mut sheet = largest(&assets::bytes(&db.root, asset)?)?;
    // One picture holds all: heat goes to green, which says nothing in a game.
    for (p, h) in sheet.rgba.chunks_exact_mut(4).zip(&sheet.heat) {
        p[1] = *h;
    }
    let image = image::RgbaImage::from_raw(sheet.edge, sheet.edge, sheet.rgba).ok_or_else(|| anyhow::anyhow!("a sheet has the wrong size"))?;
    let mut png = vec![];
    image.write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)?;
    let mut about = asset.settings["film"].clone();
    about["channels"] = json!({
        "red": "sunlight from the left that reaches white smoke, as its square root",
        "green": "heat, 0 to 1, which the emitter shows by fire and fireColor",
        "blue": "light of the sky, as its square root",
        "alpha": "how much it hides, not multiplied into the others",
    });
    let mut files = vec![];
    for (name, data) in [(path.to_owned(), png), (format!("{stem}.json"), serde_json::to_vec_pretty(&about)?)] {
        let to = project::local(&db.root, &name)?;
        if std::fs::read(&to).is_ok_and(|old| old != data) && !a.flag("replace") {
            return fault("export_exists", &format!("{name} holds another file."), json!({"fix":"Choose another path, or add replace: true."}));
        }
        files.push((name, to, data));
    }
    store::once(&db.sql, &s.actor, OP, a, |sql| {
        store::check_active(sql, s)?;
        for (_, to, data) in &files {
            project::atomic(to, data)?;
        }
        store::event(sql, OP, &s.actor, &json!({"asset":id,"revision":revision}))?;
        Ok(json!({"asset":id,"revision":revision,"files":files.iter().map(|(name, _, data)| json!({"path":name,"bytes":data.len()})).collect::<Vec<_>>()}))
    })
}
