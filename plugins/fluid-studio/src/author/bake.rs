//! `fluid.bake`: a simulated run as a film that particles play in a game, and
//! `fluid.export`: that film as a picture with a description beside it. The
//! game gets a surface and an emitter and nothing of the simulator.
use super::{
    explain,
    film::{self, Fire, Plane, Scene, Sheet},
    keep_picture,
    lens::{self, Film, Plan},
    motion::{self, Blend},
    round,
    sheet::{Tile, sheet},
    stored, tool, views, wait_for,
};
use crate::{
    doc::{Doc, Look, Shape},
    fault::Fault,
    order::{Camera, Channel, RINGS, Shot},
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

#[path="volume_bake.rs"]
mod volume;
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
            let made = stored(&p, error::id(a.text("id")?)?)?.run(db, &p)?;
            tool::place(db, &made.doc)?;
            Wish::new(&p, a)?;
            jobs::submit(db, s, a, NewJob { operation: OP, revision: base, args: json!({"request":a}), answer: json!({}), check: &|_| Ok(()) })?
        }
    };
    wait_for(db, s, a, &done, json!({"asset":target(a)?}))
}
fn target(a: &Value) -> Result<String> {
    let suffix=if volume::edge(a)?.is_some(){"volume"}else{"film"};
    Ok(error::id(&a.opt("as").map_or_else(|| format!("{}-{suffix}", a.text("id").unwrap_or_default()), str::to_owned))?.to_owned())
}

/// Preserve unspecified fields from the current asset at commit time. Credits
/// are metadata only and do not change the cached simulation or film.
#[derive(Default)]
struct BakeCredit {
    license: Option<String>,
    author: Option<String>,
}
impl BakeCredit {
    fn read(a: &Value) -> Result<Self> {
        let field = |name: &str, limit: usize| -> Result<Option<String>> {
            let Some(value) = a.get(name) else { return Ok(None) };
            let text = value.as_str().unwrap_or_default();
            if text.trim().is_empty() || text.len() > limit || text.bytes().any(|b| b.is_ascii_control()) {
                return fault("invalid_request", &format!("{name} must be nonblank text without control characters, up to {limit} UTF-8 bytes"), json!({}));
            }
            Ok(Some(text.to_owned()))
        };
        Ok(Self { license: field("license", 4096)?, author: field("author", 256)? })
    }
    fn source(&self, id: &str, old: Option<&Asset>) -> Value {
        let license = self.license.as_deref().or_else(|| old.map(|a| a.license.as_str())).unwrap_or("MIT");
        let seller = self.author.as_deref().or_else(|| old.map(|a| a.author.as_str())).unwrap_or("this project");
        json!({"uid":format!("{OP}:{id}"),"license":license,"seller":seller})
    }
}

/// What a request asks for, checked.
struct Wish {
    asset: String,
    credit: BakeCredit,
    azimuth: f32,
    elevation: f32,
    frames: Option<u32>,
    ease: f32,
    edge: u32,
    bytes: u32,
    entity: Option<String>,
    position: Option<[f32; 3]>,
    light: bool,
    hide: bool,
    /// The sun of the film is to the right. A film that is never mirrored has
    /// it where the game has its own.
    right: bool,
}
impl Wish {
    fn new(p: &Project, a: &Value) -> Result<Self> {
        let asset = target(a)?;
        let volume=volume::edge(a)?;
        let format=if volume.is_some(){"volume"}else{"surface"};
        if p.assets.get(&asset).is_some_and(|x| x.format != format) {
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
        let bytes = a.int("maxBytes", if volume.is_some(){world::gas::MAX_PACKED as u32}else{BYTES})?;
        if let Some(n)=volume {
            ensure!(frames.is_none_or(|k| k as usize * 4 * (n as usize).pow(3) <= world::gas::MAX_RAW), "reduce frames or volumeEdge to stay within 32 MiB");
        }
        ensure!(bytes >= 16 << 10, "maxBytes must be at least 16384");
        let entity = a.opt("entity").map(|e| error::id(e).map(str::to_owned)).transpose()?;
        let position = a.get("position").map(|v| serde_json::from_value::<[f32; 3]>(v.clone())).transpose()?;
        ensure!(position.is_none() || entity.is_some(), "position needs an entity to put there");
        let [right, ..] = lens::axes(azimuth, elevation);
        let right = a.flag("hide") && right.dot(p.game.environment.sun.into()) > 0.;
        Ok(Self { asset, credit: BakeCredit::read(a)?, azimuth, elevation, frames, ease: ease as f32, edge, bytes, entity, position, light: a.get("light").is_none_or(|v| v != &json!(false)), hide: a.flag("hide"), right })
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
    let doc = record.run(db, &p)?.doc;
    let wish = Wish::new(&p, a)?;
    let place = tool::place(db, &doc)?;
    let run = tool::run(db, &place, &doc, watch)?;
    let Some(plan) = lens::plan(&doc, &run, wish.azimuth, wish.elevation, wish.frames.or(volume::edge(a)?.map(|_|64)), wish.ease) else { return empty() };
    if let Some(edge)=volume::edge(a)? {
        return volume::job(db,s,a,&place,&doc,&run,&plan,&wish,edge,watch)
    }
    // Kept beside the run, so that another size or name simulates nothing.
    let key = key(&doc, &plan, &wish)?;
    let kept = place.beside(&format!("{key}.film"), || {
        let (wide, ground) = draw(db, &place, &doc, &plan, &wish, watch)?;
        ensure!(wide.iter().all(Plane::sound), "a drawn picture holds something that is not a number");
        let Some((film, planes)) = trim(&plan, &wide) else { return empty() };
        let mut out = serde_json::to_vec(&(film, ground))?;
        out.push(b'\n');
        planes.iter().for_each(|p| out.extend(p.bytes()));
        Ok(out)
    })?;
    // Fitting the flames, the motion and the size of the file takes a while too.
    watch(&json!({"say":"packing"}))?;
    let head = kept.iter().position(|b| *b == b'\n').ok_or_else(|| anyhow::anyhow!("a kept film cannot be read"))?;
    let (film, ground): (Film, Ground) = serde_json::from_slice(&kept[..head])?;
    let (w, h) = (EDGES[0] / film.columns, EDGES[0] / film.rows);
    let planes: Vec<Plane> = kept[head + 1..].chunks_exact((w * h * 12) as usize).map(|b| Plane::read(w, h, b)).collect();
    ensure!(planes.len() == film.frames.len(), "a kept film cannot be read");
    let mut baked = Baked::new(&film, &planes, &wish, doc.look.smoke, doc.look.glow)?;
    baked.up = above(&doc, film.lens.at, ground.height(film.lens.at[1], baked.shine.1));
    let mut told = notices(&doc, &run, &film, &wish);
    if baked.edge < wish.edge {
        told.push(format!("The sheet is {} pixels wide, as a larger one takes more than maxBytes: {}.", baked.edge, wish.bytes));
    }
    let mut emitter = emitter(&doc, &film, &baked, &wish.asset);
    if wish.hide {
        emitter["simulation"]["sheet"]["oneSided"] = json!(true);
        // It has no room to fade before a wall that stands right behind it.
        emitter["simulation"]["sheet"]["soft"] = json!(0.05);
        if wish.right {
            emitter["simulation"]["sheet"]["sunRight"] = json!(true);
        }
    }
    let mut out = report(&doc, &film, &baked, &wish);
    let stand = stand(&doc, &film, &wish);
    out["place"] = json!(stand.map(|x| round(f64::from(x))));
    out["id"] = json!(id);
    out["asset"] = json!(wish.asset);
    out["emitter"] = emitter.clone();
    let light = lamp(&film, &baked, &ground);
    if let Some(light) = &light {
        out["light"] = light.clone();
    }
    let about = json!({"fluid":id,"digest":run.digest,"recipe":world::fingerprint(&serde_json::to_value(&record)?),"sheet":out["sheet"],"place":out["place"],"emitter":emitter});
    // Others may have worked on the branch meanwhile, so the film goes on top.
    for _ in 0..8 {
        let head = store::head(&db.sql, &s.branch)?;
        let request = json!({"base":head,"requestKey":format!("{}:{head}", world::fingerprint(a))});
        match db.edit(s, OP, &request, |p| save(db, p, &wish, &baked, &film, stand, &about, light.as_ref())) {
            Ok(edit) => {
                out["revision"] = edit["revision"].clone();
                out["bytes"] = edit["details"]["bytes"].clone();
                match (edit["details"]["lit"].as_bool(), &wish.entity) {
                    (Some(true), Some(entity)) => out["light"]["entity"] = json!(lamp_of(entity)),
                    (Some(false), _) => told.push("The effect has no lamp in the scene. One that follows an explosion needs a behavior, and this game has no play.sdk. `light.keys` in the answer say how strong it is when, for a script of your own.".to_owned()),
                    _ => {}
                }
                if let Some(other) = edit["details"]["other"].as_str() {
                    out["light"]["stands"] = json!(other);
                    let own = out["light"]["entity"].as_str();
                    told.push(match own {
                        None => format!("The lamp `{other}` stands where the fire is, so none was added. Delete it and bake again to get one that follows the fire, or keep it: `light` in the answer says how strong this fire is."),
                        Some(own) => format!("Two lamps stand where the fire is: `{own}` of the bake and `{other}`. Delete one of them. With light: false the bake leaves its own as it is."),
                    });
                }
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

/// The name of a film beside its run. It depends on everything that the pictures of a
/// film do and the simulation does not. Neither stage nor exposure is in them.
fn key(doc: &Doc, plan: &Plan, wish: &Wish) -> Result<String> {
    let look = Look { stage: None, exposure: 1., ..doc.look.clone() };
    let shown = json!([KEPT, plan, wish.azimuth, wish.elevation, wish.hide, wish.hide && wish.right, look, doc.detail]);
    Ok(blake3::hash(&serde_json::to_vec(&shown)?).to_hex()[..16].to_owned())
}
/// Goes up when a film keeps something else beside its run than before.
const KEPT: u32 = 3;
/// Pixels along the picture of a plan for one of the finished film. The lens
/// is wider, and a pixel should be the mean of more than one.
const FINER: f32 = 2.;
/// Every moment of the plan, with room around it.
fn draw(db: &Db, place: &tool::Place, doc: &Doc, plan: &Plan, wish: &Wish, watch: tool::Watch) -> Result<(Vec<Plane>, Ground)> {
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
        let camera = Camera { azimuth: wish.azimuth, elevation: wish.elevation, zoom: 1., at: Some(middle.to_array()), span: Some([wide, tall]), hide: wish.hide, right: wish.right, width: w, height: h };
        shots.push(Shot { frame: *frame, channel: Channel::Light, camera: camera.clone() });
        if burns {
            shots.push(Shot { frame: *frame, channel: Channel::Glow, camera: camera.clone() });
            shots.push(Shot { frame: *frame, channel: Channel::Ground, camera: Camera { at: Some(lens.at), span: Some([lens.radius; 2]), width: RINGS.len() as u32 + 1, height: 1, ..camera } });
        }
    }
    let pictures = tool::film(db, place, doc, shots, watch)?;
    let mut ground = Ground { rings: RINGS.map(|r| r * lens.radius), floor: doc.ground.unwrap_or(lens.at[1]), moments: vec![] };
    let planes = pictures.chunks(if burns { 3 } else { 1 }).map(|p| {
        let rows: Vec<[f32; 4]> = p.get(2).into_iter().flat_map(|b| b.as_chunks::<8>().0).map(|b| std::array::from_fn(|k| half::f16::from_le_bytes([b[2 * k], b[2 * k + 1]]).to_f32())).collect();
        ground.moments.push(rows);
        Plane::new(w, h, &p[0], p.get(1).map(Vec::as_slice))
    });
    Ok((planes.collect(), ground))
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

/// The light of the fire on the ground around it at each moment.
#[derive(serde::Serialize, serde::Deserialize)]
struct Ground {
    /// Distances from the film's place, and the height of the ground, in metres.
    rings: [f32; RINGS.len()],
    floor: f32,
    /// See [`Channel::Ground`]. Empty where nothing burns.
    moments: Vec<Vec<[f32; 4]>>,
}
impl Ground {
    /// How high over the film's place a lamp must stand for its light to grow weaker with
    /// the distance as that of the fire does. Soot and logs hide the lower flames from the
    /// ground, so that is above the `middle` of what one sees.
    fn height(&self, at: f32, middle: f32) -> f32 {
        let lum = |c: &[f32; 4]| 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
        let rings: Vec<(f32, f32)> = self.rings.iter().enumerate().filter_map(|(i, far)| {
            let open = self.moments.iter().filter_map(|m| m.get(i)).filter(|r| r[3] > 0.);
            Some((*far, open.map(lum).sum::<f32>())).filter(|r| r.1 > 0.)
        }).collect();
        if rings.len() < self.rings.len() {
            return middle;
        }
        // How much the strengths differ that each ring asks for.
        let off = |up: f32| {
            let high = at + up - self.floor;
            let asks: Vec<f32> = rings.iter().map(|(far, light)| (light * high.hypot(*far).powi(3) / high).ln()).collect();
            let mean = asks.iter().sum::<f32>() / asks.len() as f32;
            asks.iter().map(|a| (a - mean).powi(2)).sum::<f32>()
        };
        let tries = (0..=100).map(|n| middle * 0.5 * 8f32.powf(n as f32 / 100.)).filter(|up| at + up > self.floor);
        tries.min_by(|a, b| off(*a).total_cmp(&off(*b))).unwrap_or(middle)
    }
    /// The part of the light one sees at a moment that a lamp at the height `up`
    /// needs, to give the ground what the fire gives it. Soot, smoke and logs take the rest.
    /// A lamp above its fire lights the ground less from the side, and more from above.
    fn share(&self, moment: usize, up: f32) -> f32 {
        let lum = |c: &[f32; 4]| 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
        let Some((sent, rings)) = self.moments.get(moment).and_then(|m| m.split_last()).filter(|(sent, _)| lum(sent) > 0.) else { return 1. };
        let high = (up - self.floor).max(0.02);
        // Rings that lie behind walls all around say nothing.
        let seen = rings.iter().any(|r| r[3] > 0.);
        let shares: Vec<f32> = rings.iter().zip(self.rings).filter(|(r, _)| !seen || r[3] > 0.).map(|(r, far)| lum(r) / (high / high.hypot(far).powi(3)) / lum(sent)).collect();
        shares.iter().sum::<f32>() / shares.len().max(1) as f32
    }
}
/// The finished sheet.
struct Baked {
    edge: u32,
    fire: Fire,
    maps: Maps,
    bytes: usize,
    /// Light of the fire at each moment, in all directions, and its height.
    shine: (Vec<[f32; 3]>, f32),
    /// How high above the film's place the lamp goes.
    up: f32,
    /// How far pictures blended from their neighbors are off, in steps of 255:
    /// faded only, and moved too.
    errors: [f32; 2],
    /// The way that a full texel of the motion stands for, if it has any.
    motion: Option<f32>,
}
/// Motion goes into a sheet if blended pictures are off by more than so many
/// steps of 255, and if it takes away a fifth at least.
const SHOWS: f32 = 0.5;
const FLAGS: u32 = material::ALPHA | material::MODEL;
impl Baked {
    fn new(film: &Film, planes: &[Plane], wish: &Wish, smoke: film::Rgb, glow: f32) -> Result<Self> {
        let fire = Fire::fit_glow(planes, glow);
        let lens = &film.lens;
        let shine = film::shine(planes, lens.foot, |i| lens.size(i, planes.len()));
        let count = planes.len();
        let share = |i: usize| lens.share(i, count);
        let halves: Vec<Plane> = planes.iter().map(Plane::half).collect();
        let blend = Blend { sheet: &Sheet::new(&halves, film.columns, &fire), grid: [film.columns, film.rows], fire: &fire, smoke, foot: lens.foot };
        let errors = if count > 2 { blend.errors(&halves, &film.frames, film.looped, share) } else { [0.; 2] };
        drop(halves);
        let fields = if errors[0] > SHOWS && errors[1] < 0.8 * errors[0] {
            // The last picture leads to the first one, or stays.
            let after = |i: usize| if i + 1 < count { i + 1 } else if film.looped { 0 } else { i };
            motion::between(planes, &(0..count).map(|i| (i, after(i))).collect::<Vec<_>>(), lens.foot, share)
        } else {
            vec![]
        };
        ensure!(fields.iter().all(motion::Field::sound), "the motion of a picture holds something that is not a number");
        let motion = (!fields.is_empty()).then(|| motion::farthest(&fields));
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
            let mut maps = maps(&Sheet::new(now, film.columns, &fire))?;
            if let Some(far) = motion {
                maps.normal = image::RgbaImage::from_raw(edge, edge, motion::texels(&fields, film.columns, [edge / film.columns, edge / film.rows], edge, far));
            }
            let mut out = Self { edge, fire, up: shine.1, shine: shine.clone(), errors, motion, bytes: 0, maps };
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
        Ok(largest(&self.encode(0)?)?.0)
    }
}
fn maps(sheet: &Sheet) -> Result<Maps> {
    let edge = sheet.edge;
    let image = |data: Vec<u8>| image::RgbaImage::from_raw(edge, edge, data).ok_or_else(|| anyhow::anyhow!("a sheet has the wrong size"));
    let gray = |data: &[u8]| image(data.iter().flat_map(|h| [*h, *h, *h, 255]).collect());
    Ok(Maps { color: Some(image(sheet.rgba.clone())?), metallic: Some(gray(&sheet.heat)?), roughness: Some(gray(&sheet.bright)?), ..Maps::default() })
}
/// The finest level of a surface, as a sheet, and its motion as a picture's texels.
fn largest(content: &[u8]) -> Result<(Sheet, Vec<u8>)> {
    let levels = material::parse(content).map_err(anyhow::Error::msg)?;
    let best = levels.iter().max_by_key(|l| l.edge).ok_or_else(|| anyhow::anyhow!("the surface is empty"))?;
    let tile = best.decode().map_err(anyhow::Error::msg)?;
    let motion = tile.response.chunks_exact(4).flat_map(|p| [p[0], p[1], 0, 255]).collect();
    let of = |k: usize| tile.response.chunks_exact(4).map(|p| p[k]).collect();
    Ok((Sheet { edge: tile.edge, heat: of(3), bright: of(2), rgba: tile.color }, motion))
}

fn save(db: &Db, p: &mut Project, wish: &Wish, baked: &Baked, film: &Film, stand: [f32; 3], about: &Value, lamp: Option<&Value>) -> Result<Value> {
    // Another asset may have the name by now.
    ensure!(p.assets.get(&wish.asset).is_none_or(|a| a.format == "surface"), "`{}` is another asset by now", wish.asset);
    let wanted = json!({"flags":material::ALPHA});
    let (slot, flags) = surfaces::binding(p, &wish.asset, &json!({}), &wanted, material::ALPHA)?;
    ensure!(flags == FLAGS, "`{}` is a surface with another use. Give the film a name of its own with `as`", wish.asset);
    let content = baked.encode(slot)?;
    let levels: Vec<u32> = material::parse(&content).map_err(anyhow::Error::msg)?.iter().map(|t| t.edge).collect();
    let mut settings = json!({"slot":slot,"flags":flags,"importer":1,"levels":levels,"visualOnly":true});
    settings["film"] = about.clone();
    let source = wish.credit.source(about["fluid"].as_str().unwrap_or_default(), p.assets.get(&wish.asset));
    surfaces::stage_authored(&db.root, p, &wish.asset, &source, "surface", &content, &settings, &json!({}))?;
    let (mut lit, mut other) = (None, None);
    if let Some(entity) = &wish.entity {
        let at = wish.position.map(|at| std::array::from_fn::<f32, 3, _>(|k| at[k] + stand[k]));
        let emitter = serde_json::from_value(about["emitter"].clone())?;
        if let Some(e) = p.scene.entities.iter_mut().find(|e| e.id == *entity) {
            e.components.emitter = Some(emitter);
            if let Some(at) = at {
                e.components.transform.translation = at;
            }
        } else {
            let at = at.unwrap_or(stand);
            p.scene.entities.push(serde_json::from_value(json!({"id":entity,"name":entity,"components":{"Transform":{"translation":at},"Emitter":about["emitter"]}}))?);
        }
        if let Some(lamp) = lamp.filter(|_| wish.light) {
            // As high above the emitter as the fire is above the film's place.
            let from = p.scene.entities.iter().find(|e| e.id == *entity).map_or(stand, |e| e.components.transform.translation);
            // The film may stand before what hides a part of the gas.
            let at = std::array::from_fn(|k| from[k] + film.lens.at[k] - stand[k] + if k == 1 { baked.up } else { 0. });
            other = standing(p, entity, at, baked.up - baked.shine.1, film.lens.radius);
            // A lamp of an earlier bake follows the new one all the same.
            if other.is_none() || p.scene.entities.iter().any(|e| e.id == lamp_of(entity)) {
                lit = Some(light(p, entity, lamp, at)?);
            }
        }
    }
    Ok(json!({"bytes":content.len(),"lit":lit,"other":other}))
}

/// Where the emitter goes. A film that leaves out what colliders hide stands
/// before them, or the ones in the game would hide the rest too.
fn stand(doc: &Doc, film: &Film, wish: &Wish) -> [f32; 3] {
    let at = glam::Vec3::from(film.lens.at);
    if !wish.hide {
        return film.lens.at;
    }
    let [_, _, ahead] = lens::axes(wish.azimuth, wish.elevation);
    let toward = (-ahead).reject_from(glam::Vec3::Y).normalize_or_zero();
    let near = doc.colliders.iter().map(|c| c.body.along(toward).1).fold(at.dot(toward), f32::max);
    // A camera that looks down sees the top of a wall nearer than the film.
    let top = doc.colliders.iter().map(|c| c.body.along(glam::Vec3::Y).1).fold(at.y, f32::max);
    (at + toward * (near - at.dot(toward) + 0.02 + 0.1 * (top - at.y))).to_array()
}

/// The component that plays the film.
fn emitter(doc: &Doc, film: &Film, baked: &Baked, asset: &str) -> Value {
    let fire = &baked.fire;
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
    if let Some(far) = baked.motion {
        sheet["motion"] = json!(round(f64::from(far)));
    }
    if fire.strength > 0. {
        sheet["fire"] = json!(short(fire.strength));
        sheet["fireColor"] = json!(film::hex(fire.color));
        sheet["fireMap"] = json!(true);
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
/// Entity, behavior and script that light the surroundings of a film.
const LIGHT: &str = "film-light";
const LIGHT_SCRIPT: &str = include_str!("film-light.psy");
/// A lamp with the fire's own light: the mean of a fire that stays, or the
/// course of one that burns once.
fn lamp(film: &Film, baked: &Baked, ground: &Ground) -> Option<Value> {
    // The engine's lamps light a surface at 1 m with 0.0159 for each lumen.
    let of = |light: [f32; 3]| {
        let most = light[0].max(light[1]).max(light[2]);
        (f64::from(most) / 0.0159, film::hex(film::color(light.map(|x| x / most.max(1e-9)))))
    };
    let up = film.lens.at[1] + baked.up;
    let lights: Vec<[f32; 3]> = baked.shine.0.iter().enumerate().map(|(i, l)| { let share = ground.share(i, up); l.map(|x| x * share) }).collect();
    let mean: [f32; 3] = std::array::from_fn(|k| lights.iter().map(|l| l[k]).sum::<f32>() / lights.len() as f32);
    let course: Vec<(f32, f64, String)> = lights.iter().enumerate().map(|(i, l)| { let (lumens, color) = of(*l); (film.time(i), lumens, color) }).collect();
    let peak = course.iter().map(|c| c.1).fold(0., f64::max);
    if peak <= 0. {
        return None;
    }
    let (lumens, color) = if film.looped { of(mean) } else { course.iter().find(|c| c.1 >= peak).map(|c| (c.1, c.2.clone()))? };
    // A lamp fades out toward its reach, by an eighth already at a quarter of it. So the
    // reach is where a surface would get 1/600 of white, which nobody sees.
    let reach = (lumens * 0.0159 * 600.).sqrt().clamp(2., 200.);
    let at = film.lens.at;
    let place = [at[0], at[1] + baked.up, at[2]].map(|x| round(f64::from(x)));
    let mut out = json!({"Light":{"color":color,"lumens":round(lumens),"radius":round(reach)},"place":place});
    if !film.looped {
        out["keys"] = keys(&course, peak, film.seconds).into_iter().map(|(at, lumens, color)| json!({"at":round(f64::from(at)),"lumens":round(lumens),"color":color})).collect();
    }
    Some(out)
}
/// The moments that a line between their neighbors would miss by more than a
/// fiftieth of the peak, up to the one where nothing glows any more.
fn keys(course: &[(f32, f64, String)], peak: f64, seconds: f32) -> Vec<(f32, f64, String)> {
    let ends = course.iter().rposition(|c| c.1 > peak * 0.005).map_or(0, |i| i + 1);
    let mut all = course[..ends].to_vec();
    all.push(course.get(ends).map_or((seconds, 0., "#000000".to_owned()), |c| (c.0, 0., c.2.clone())));
    let mut out = vec![all[0].clone()];
    let mut from = 0;
    for to in 2..all.len() {
        let (a, b) = (&all[from], &all[to]);
        let misses = |i: usize| (a.1 + (b.1 - a.1) * f64::from((all[i].0 - a.0) / (b.0 - a.0)) - all[i].1).abs() > peak * 0.02;
        if (from + 1..to).any(misses) {
            from = to - 1;
            out.push(all[from].clone());
        }
    }
    out.push(all[all.len() - 1].clone());
    out
}
fn lamp_of(effect: &str) -> String {
    format!("{effect}-light")
}
/// How high above the film's place its lamp goes: where the light comes from on
/// average. Right above burning logs these would shade everything around, so
/// there it goes as far above them as they reach to a side. In a room, or under
/// anything else that is higher than the fire, it stays.
fn above(doc: &Doc, at: [f32; 3], high: f32) -> f32 {
    use glam::Vec3;
    let lamp = Vec3::from(at) + Vec3::Y * high;
    let lift = doc.colliders.iter().filter_map(|c| {
        let sides = [Vec3::X, Vec3::Z].map(|d| (c.body.along(d), lamp.dot(d)));
        let side = sides.iter().map(|((a, b), _)| (b - a) * 0.5).fold(f32::MAX, f32::min);
        let top = c.body.along(Vec3::Y).1;
        (top <= lamp.y && sides.iter().all(|((a, b), x)| (a..=b).contains(&x))).then_some(top + side - lamp.y)
    });
    // Not above the flames of a fire on something wide.
    high + lift.fold(0., f32::max).min(high)
}
/// A lamp that somebody else put where the fire of an effect is, or `lift`
/// lower, where earlier bakes said that it is.
fn standing(p: &Project, effect: &str, at: [f32; 3], lift: f32, radius: f32) -> Option<String> {
    let own = lamp_of(effect);
    let beside = p.scene.entities.iter().find(|e| e.id == effect).and_then(|e| e.parent.clone());
    let near = |e: &world::Entity| {
        let from = glam::Vec3::from(e.components.transform.translation) - glam::Vec3::from(at);
        from.length().min((from + glam::Vec3::Y * lift).length()) <= (radius * 0.25).max(0.1)
    };
    p.scene.entities.iter().find(|e| e.components.light.is_some() && e.id != own && e.parent == beside && near(e)).map(|e| e.id.clone())
}
/// Put the lamp beside its effect. One that changes needs a behavior, which the
/// project gets once. A game without `play.sdk` has none and gets no lamp.
fn light(p: &mut Project, effect: &str, light: &Value, at: [f32; 3]) -> Result<bool> {
    let mut components = json!({"Transform":{"translation":at},"Light":light["Light"]});
    if let Some(keys) = light.get("keys") {
        let Some(sdk) = p.game.play.as_mut().and_then(|play| play.sdk.as_mut()) else { return Ok(false) };
        if !sdk.behaviors.contains_key(LIGHT) {
            let number = json!({"type":"number"});
            sdk.behaviors.insert(LIGHT.to_owned(), serde_json::from_value(json!({
                "script": LIGHT, "read": ["Emitter"], "write": ["Light"],
                "params": {"type":"object","properties":{
                    "effect": {"type":"string","default":""},
                    "keys": {"type":"array","items":{"type":"object","properties":{"at":number,"lumens":number,"color":{"type":"string"}}}},
                }},
                "state": {"type":"object","properties":{"from":{"type":"integer","default":-1},"on":{"type":"boolean","default":false}}},
            }))?);
        }
        p.scripts.entry(LIGHT.to_owned()).or_insert_with(|| LIGHT_SCRIPT.to_owned());
        components["Light"]["lumens"] = json!(0);
        components["Driver"] = json!({"bindings":{"light":{"module":LIGHT,"params":{"effect":effect,"keys":keys}}}});
        // Behaviors can read the emitter of an actor only.
        if let Some(e) = p.scene.entities.iter_mut().find(|e| e.id == effect) {
            e.components.driver.get_or_insert_with(Default::default);
        }
    }
    let id = lamp_of(effect);
    let mut new: world::Entity = serde_json::from_value(json!({"id":id,"name":id,"components":components}))?;
    new.parent = p.scene.entities.iter().find(|e| e.id == effect).and_then(|e| e.parent.clone());
    match p.scene.entities.iter_mut().find(|e| e.id == id) {
        Some(old) => {
            old.components.transform.translation = at;
            (old.components.light, old.components.driver) = (new.components.light, new.components.driver);
        }
        None => p.scene.entities.push(new),
    }
    Ok(true)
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
        "blending": {"faded": short(baked.errors[0]), "moved": short(baked.errors[1]), "motion": baked.motion.is_some()},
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
        let mirrored = if wish.hide { "" } else { " The film is mirrored to agree with the sun, so it can lean either way in a game." };
        told.push(format!("The gas leans {:.1} m to one side, so much of every picture is empty.{mirrored} Less wind in the recipe suits a film better.", sides[0].max(sides[1])));
    }
    let within = |s: &crate::doc::Source, c: &crate::doc::Collider| {
        let at = glam::Vec3::from(s.body.at);
        matches!(c.body.shape, Shape::Model(_)) && !matches!(s.body.shape, Shape::Model(_)) && [glam::Vec3::X, glam::Vec3::Y, glam::Vec3::Z].iter().all(|d| { let (a, b) = c.body.along(*d); (a..=b).contains(&at.dot(*d)) })
    };
    if wish.hide {
        told.push(format!("The film leaves out what the colliders hide from its side and stands before them, so it fits views from about there and no others. It is lit from the {}, where the sun of this game stands. Bake again if you move that to the other side.", if wish.right { "right" } else { "left" }));
    } else if let Some((s, c)) = doc.sources.iter().flat_map(|s| doc.colliders.iter().map(move |c| (s, c))).find(|(s, c)| within(s, c)) {
        told.push(format!("The source `{}` is inside the model `{}`, and the film shows the gas in there too. If walls hide it, hide: true films only what can be seen from `view`.", s.name, c.name));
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

/// Credits belong to the saved asset, even when a later bake reused the
/// cached film with a different author or license.
fn film_description(asset: &Asset) -> Value {
    let mut about = asset.settings["film"].clone();
    about["author"] = json!(asset.author);
    about["license"] = json!(asset.license);
    about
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
    let (mut sheet, motion) = largest(&assets::bytes(&db.root, asset)?)?;
    let mut about = film_description(asset);
    let played = about["emitter"]["simulation"]["sheet"].clone();
    let number = |key: &str| played[key].as_f64().unwrap_or_default() as f32;
    let fire = Fire { strength: number("fire"), color: played.opt("fireColor").and_then(film::bytes).unwrap_or(Fire::NONE.color) };
    // One picture holds all: heat goes to green, which says nothing in a game.
    // Where a film has its brightness apart, that is the heat which is as bright.
    let split = played.flag("fireMap") && fire.strength > 0.;
    let flames: Vec<film::Rgb> = if split { sheet.heat.iter().zip(&sheet.bright).map(|(h, b)| fire.shown(*h, *b)).collect() } else { vec![] };
    let green = if split { fire.heats(&flames) } else { sheet.heat };
    for (p, h) in sheet.rgba.chunks_exact_mut(4).zip(green) {
        p[1] = h;
    }
    let edge = sheet.edge;
    let png = |texels: Vec<u8>| -> Result<Vec<u8>> {
        let image = image::RgbaImage::from_raw(edge, edge, texels).ok_or_else(|| anyhow::anyhow!("a sheet has the wrong size"))?;
        let mut png = vec![];
        image.write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)?;
        Ok(png)
    };
    about["channels"] = json!({
        "red": format!("sunlight from the {} that reaches the smoke, as its square root", if played.flag("sunRight") { "right" } else { "left" }),
        "green": "heat, 0 to 1, which the emitter shows by fire and fireColor",
        "blue": "light of the sky, as its square root",
        "alpha": "how much it hides, not multiplied into the others",
    });
    let mut all = vec![(path.to_owned(), png(sheet.rgba)?), (format!("{stem}.json"), vec![])];
    if let Some(reach) = played["motion"].as_f64() {
        all.push((format!("{stem}-motion.png"), png(motion)?));
        about["motion"] = json!({
            "red": "motion to the right on the way to the next frame, 128 for none",
            "green": "motion down, 128 for none",
            "reach": reach,
            "unit": "share of a frame that 127 steps stand for",
        });
    }
    if split {
        let most = flames.iter().flatten().copied().fold(1e-6f32, f32::max);
        all.push((format!("{stem}-fire.png"), png(flames.iter().flat_map(|c| { let [r, g, b] = film::color(c.map(|x| x / most)); [r, g, b, 255] }).collect())?));
        about["fire"] = json!({
            "red, green, blue": "light of the fire in its own color, as its square root",
            "full": round(f64::from(most)),
            "unit": "brightness that 255 stands for, in the light of the engine",
        });
    }
    all[1].1 = serde_json::to_vec_pretty(&about)?;
    let mut files = vec![];
    for (name, data) in all {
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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn film_and_volume_preserve_authored_credits_and_the_existing_marketplace_policy() -> Result<()> {
        let mut p = project::template("blank")?;
        let root = std::path::Path::new(".");
        let dry = json!({"dryRun":true});
        for (format, mut a) in [("surface", json!({"id":"smoke"})), ("volume", json!({"id":"smoke","volumeEdge":32}))] {
            let defaults = Wish::new(&p, &a)?;
            let source = defaults.credit.source("smoke", None);
            assert_eq!(source, json!({"uid":"fluid.bake:smoke","license":"MIT","seller":"this project"}));
            a["license"] = json!("LicenseRef-Studio-Only");
            a["author"] = json!("J. Peña & Co.");
            let wish = Wish::new(&p, &a)?;
            let source = wish.credit.source("smoke", None);
            let settings = if format == "surface" { json!({"slot":1,"film":{"fluid":"smoke"}}) } else { json!({}) };
            let out = surfaces::stage_authored(root, &mut p, &wish.asset, &source, format, b"test", &settings, &dry)?;
            let saved = &p.assets[&wish.asset];
            assert_eq!(saved.license, a["license"]);
            assert_eq!(saved.author, a["author"]);
            if format == "surface" {
                let about = film_description(saved);
                assert_eq!(about, json!({"fluid":"smoke","author":saved.author,"license":saved.license}));
                assert_eq!(saved.settings["film"], json!({"fluid":"smoke"}));
            }
            assert_eq!(out["asset"]["settings"]["provenance"], source);
            assert_eq!(source["license"], a["license"]);
            assert_eq!(source["seller"], a["author"]);
            assert_eq!(defaults.credit.source("smoke", Some(saved)), source);
            let changed = BakeCredit::read(&json!({"license":"CC-BY"}))?.source("smoke", Some(saved));
            assert_eq!(changed["license"], "CC-BY");
            assert_eq!(changed["seller"], a["author"]);
            let changed = BakeCredit::read(&json!({"author":"B"}))?.source("smoke", Some(saved));
            assert_eq!(changed["license"], a["license"]);
            assert_eq!(changed["seller"], "B");
            let imported = surfaces::stage(root, &mut p, &wish.asset, &source, format, b"test", &settings, &dry)?;
            assert_eq!(imported["asset"]["license"], "Fab Standard");
        }
        Ok(())
    }
    #[test]
    fn bad_credits_are_rejected_before_simulation() -> Result<()> {
        let p = project::template("blank")?;
        for (name, limit) in [("license", 4096), ("author", 256)] {
            for mut a in [json!({"id":"smoke"}), json!({"id":"smoke","volumeEdge":32})] {
                a[name] = json!("é".repeat(limit / 2));
                assert!(Wish::new(&p, &a).is_ok());
                for invalid in [Value::Null, json!(7), json!(""), json!("  "), json!("x\ny"), json!("é".repeat(limit / 2 + 1))] {
                    a[name] = invalid;
                    assert!(Wish::new(&p, &a).is_err(), "{name}");
                }
            }
        }
        Ok(())
    }
    #[test]
    fn a_film_is_drawn_again_when_it_would_look_different() {
        let wish = Wish { asset: "film".into(), credit: BakeCredit::default(), azimuth: 0., elevation: 0., frames: None, ease: 1., edge: 512, bytes: 0, entity: None, position: None, light: true, hide: false, right: false };
        let lens = lens::Lens { at: [0.; 3], radius: 1., aspect: 1., foot: 0., zoom: [1.; 2] };
        let plan = Plan { frames: vec![0, 1], seconds: 1., ease: 1., looped: false, lens };
        let of = |look: &str| {
            let source = format!("fluid({{ cell: 0.05 }})\nsource(\"fire\", sphere(0.2), {{ fuel: 1, heat: 1300 }})\n{look}");
            key(&crate::recipe::run(&source, &Default::default()).unwrap().doc, &plan, &wish).unwrap()
        };
        let plain = of("");
        for look in ["look({ glow: 2 })", "look({ density: 6 })", "look({ warmer: 100 })", "look({ smoke: \"#404040\" })", "detail({ size: 0.2 })"] {
            assert_ne!(of(look), plain, "{look}");
        }
        assert_ne!(of("detail({ size: 0.2 })"), of("detail({ size: 0.3 })"));
        assert_eq!(of("look({ stage: \"night\", exposure: 3 })"), plain);
    }
    #[test]
    fn a_lamp_gives_the_ground_what_the_fire_gives_it() {
        let rings = [0.7, 1., 1.5, 2.5];
        let gets = |up: f32, far: f32| up / up.hypot(far).powi(3);
        // Half of what one sees of a fire at 0.3 m gets to the ground.
        let ground = |behind: usize| Ground { rings, floor: 1., moments: vec![rings.iter().enumerate().map(|(i, far)| [3. * gets(0.3, *far), 0., 0., if i < behind { 1. } else { 0. }]).chain([[6., 0., 0., 0.]]).collect()] };
        for (up, off) in [(0.3, 0.001), (0.4, 0.2), (0.5, 0.25)] {
            let share = ground(4).share(0, 1. + up);
            for far in rings {
                let by = share * 2. * gets(up, far) / gets(0.3, far);
                assert!((by - 1.).abs() < off, "{by} at {far} m from a lamp at {up} m");
            }
        }
        // Rings behind a wall do not count, unless all are.
        for behind in [4, 2, 0] {
            assert!((ground(behind).share(0, 1.3) - 0.5).abs() < 1e-3);
        }
        let none = Ground { rings, floor: 0., moments: vec![vec![]] };
        assert_eq!((none.share(0, 0.3), none.height(0., 0.3)), (1., 0.3));
        // Its flames are thickest at 0.2 m, and their light comes from 0.3 m.
        assert!((ground(4).height(1., 0.2) - 0.3).abs() < 0.01);
    }
    #[test]
    fn a_lamp_stands_clear_of_what_burns_but_stays_in_its_room() {
        let up = |collider: &str, high: f32| {
            let source = format!("fluid({{ cell: 0.05 }})\nsource(\"fire\", sphere(0.2), {{ fuel: 1, heat: 1300 }})\n{collider}");
            above(&crate::recipe::run(&source, &Default::default()).unwrap().doc, [0.; 3], high)
        };
        let near = |a: f32, b: f32| assert!((a - b).abs() < 1e-3, "{a} and not {b}");
        near(up("", 0.25), 0.25);
        // Logs 0.2 m high and 0.6 by 0.8 m wide.
        near(up("collider(\"logs\", box(0.6, 0.2, 0.8).at(0, 0.1, 0))", 0.25), 0.2 + 0.3);
        // Beside them, below a roof, and on a floor.
        near(up("collider(\"logs\", box(0.6, 0.2, 0.8).at(2, 0.1, 0))", 0.25), 0.25);
        near(up("collider(\"roof\", box(3, 0.2, 3).at(0, 2, 0))", 0.25), 0.25);
        near(up("collider(\"floor\", box(50, 0.2, 50).at(0, -0.1, 0))", 0.25), 0.5);
    }
}
