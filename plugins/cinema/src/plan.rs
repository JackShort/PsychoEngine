use super::*;
use std::collections::BTreeSet;

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct Settings {
    pub preset: String,
    pub width: u32,
    pub height: u32,
    pub temporal: u32,
    pub spatial: u32,
    pub warmup: u32,
    pub rays: u32,
    pub shadows: u32,
    pub tile_size: u32,
    pub range: [u32; 2],
    pub frames: Vec<u32>,
    pub outputs: Vec<String>,
    pub passes: Vec<String>,
    // Omitted in historical schedules that suppressed held/reverse motion.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub motion_pairs: Option<u8>,
    // Omitted in schedules whose spatial samples share the time of their temporal sample.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub own_times: Option<u8>,
    // Preserve the serialization and identity of plans using take-based jitter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sampling_seed: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path_trace: Option<engine::path_trace::Options>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interface: Option<engine::interface_layer::Interface>,
    pub stems: Vec<String>,
    // Pin the exclusive end of the mix context for new extracts while
    // retaining the original behavior of older plans without this field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mix_through: Option<u32>,
    pub preview: bool,
    pub selection: Vec<u32>,
    pub sheet: sheet::Options,
    #[serde(default)]
    pub review: inspection::Review,
}
impl Settings {
    /// When each sample is taken, as a part of the open shutter around its middle. A film
    /// shows one copy of a fast object for every distinct time, so each sample has its own.
    /// One temporal sample freezes the picture. `spatial` is 1 for a path-traced frame,
    /// whose paths choose their own places in the pixel.
    pub fn phases(&self, spatial: u32) -> impl Iterator<Item = f64> + use<> {
        let own = self.own_times == Some(1) && self.temporal > 1;
        let shared = if own { 1 } else { spatial };
        let count = f64::from(self.temporal * spatial / shared);
        (0..self.temporal * spatial).map(move |n| (f64::from(n / shared) + 0.5) / count - 0.5)
    }
    pub fn new(a: &Value, seq: &Sequence, preview: bool) -> Result<Self> {
        let preset = a
            .opt("preset")
            .unwrap_or(if preview { "preview" } else { "review" });
        let [w, h, t, s, bounces, r, sh] = match preset {
            "preview" => [640, 360, 1, 1, 2, 16, 2048],
            "review" => [1280, 720, 3, 2, 4, 32, 2048],
            "master" => [3840, 2160, 8, 4, 8, 96, 4096],
            _ => bail!("preset must be preview, review or master"),
        };
        let width = a.int("width", w)?;
        let height = a.int("height", h)?;
        let path_trace = engine::path_trace::Options::parse(a)?;
        ensure!(
            path_trace.as_ref().is_none_or(|o| o.points.is_empty()),
            "pathTrace points belong to a still from render.capture"
        );
        // Every path of a traced frame has its own place in the pixel and in
        // the lens. Only movement needs separate moments, and enough of them.
        let moments = match &path_trace {
            Some(_) if seq.shutter == 0. => 1,
            Some(_) => 8,
            None => t,
        };
        let temporal = a.int("temporal", moments)?;
        let spatial = a.int("spatial", s)?;
        let warmup = a.int("warmup", bounces)?;
        let rays = a.int("rays", r)?;
        let shadows = a.int("shadows", sh)?;
        let tile_size = a.int("tileSize", 128)?;
        ensure!(
            width >= 64 && height >= 64 && width % 2 == 0 && height % 2 == 0,
            "use even dimensions at least 64×64"
        );
        ensure!(
            temporal >= 1 && spatial >= 1 && temporal.checked_mul(spatial).is_some(),
            "temporal and spatial samples must each be at least 1"
        );
        ensure!(
            rays >= 1 && shadows >= 512 && shadows.is_power_of_two() && shadows <= 16384,
            "rays must be >= 1 and shadows must be a power of two in 512..=16384"
        );
        ensure!(
            tile_size >= 1,
            "tileSize is the GPU readback stripe height and must be at least 1 row"
        );
        inspection::viewport(seq, width, height)?;
        let (range, selection) = select(seq, a, true)?;
        let review = inspection::Review::new(a)?;
        let frames = selection
            .iter()
            .copied()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>();
        let sheet: sheet::Options = a
            .get("contactSheet")
            .cloned()
            .map(serde_json::from_value)
            .transpose()?
            .unwrap_or_default();
        sheet.check()?;
        let outputs: Vec<String> = a
            .get("outputs")
            .cloned()
            .map(serde_json::from_value)
            .transpose()?
            .unwrap_or_else(|| {
                if preview {
                    vec!["png".into()]
                } else if preset == "master" {
                    vec!["png".into(), "exr".into(), "wav".into()]
                } else {
                    vec!["png".into(), "wav".into()]
                }
            });
        let mut passes: Vec<String> = a
            .get("passes")
            .cloned()
            .map(serde_json::from_value)
            .transpose()?
            .unwrap_or_default();
        let mut unique = BTreeSet::new();
        for output in &outputs {
            ensure!(
                matches!(output.as_str(), "png" | "exr" | "wav") && unique.insert(output),
                "invalid or repeated output {output}"
            );
        }
        ensure!(
            outputs.iter().any(|v| v == "png" || v == "exr"),
            "choose PNG or OpenEXR beauty"
        );
        let range = if outputs.iter().any(|v| v == "wav")
            && (a.get("frame").is_some() || a.get("frames").is_some())
        {
            [frames[0], frames[frames.len() - 1] + 1]
        } else {
            range
        };
        ensure!(
            !outputs.iter().any(|v| v == "wav") || frames.len() == (range[1] - range[0]) as usize,
            "WAV requires a contiguous range, use image outputs for selected frames"
        );
        if preview {
            ensure!(
                outputs.iter().any(|v| v == "png") && !outputs.iter().any(|v| v == "wav"),
                "preview requires PNG without WAV"
            );
        }
        for pass in &mut passes {
            // A still calls these by other names.
            let known = match pass.as_str() {
                "normals" => "normal",
                "ids" | "objectIds" => "objectId",
                "materialIds" => "materialId",
                _ => continue,
            };
            *pass = known.into();
        }
        for pass in &passes {
            let (code, integrated) = clock::pass(pass)?;
            if path_trace.is_some() {
                ensure!(
                    !matches!(pass.as_str(), "specular" | "atmosphere"),
                    "a path-traced film has no pass {pass}. Its light is direct, indirect and emission, which add up to the picture"
                );
            } else {
                ensure!(code != 0 || integrated || pass == "motion", "the film pass {pass} needs pathTrace. A still has it from render.capture passes");
            }
            ensure!(
                pass != "beauty" && unique.insert(pass),
                "invalid or repeated pass {pass}"
            );
        }
        let graph = &a["graph"];
        if let Some(g) = graph.as_object() {
            ensure!(
                g.keys().all(|k| matches!(k.as_str(), "id" | "stems"))
                    && graph.opt("id").unwrap_or("film-v1") == "film-v1",
                "unsupported film graph"
            );
        } else {
            ensure!(
                graph.is_null() || graph == "film-v1",
                "expected film-v1 graph"
            );
        }
        let stems: Vec<String> = graph
            .get("stems")
            .cloned()
            .map(serde_json::from_value)
            .transpose()?
            .unwrap_or_default();
        for stem in &stems {
            ensure!(
                outputs.iter().any(|v| v == "wav")
                    && timeline::BUSES[1..].contains(&stem.as_str())
                    && unique.insert(stem),
                "stems require WAV and distinct buses"
            );
        }
        let mix_through = if outputs.iter().any(|o| o == "wav") && range[1] < seq.end() {
            // A gain ramp uses the next key.
            Some(range[1] + 1)
        } else {
            None
        };
        let result = Self {
            motion_pairs: None,
            own_times: None,
            sampling_seed: sampling::parse(a)?,
            path_trace,
            interface: engine::interface_layer::parse(a.get("interface"), [width, height])?,
            mix_through,
            preset: preset.into(),
            width,
            height,
            temporal,
            spatial,
            warmup,
            rays,
            shadows,
            tile_size,
            range,
            frames,
            outputs,
            passes,
            stems,
            preview,
            selection,
            sheet,
            review,
        };
        sheet::tiles(seq, &result)?;
        Ok(result)
    }
    pub fn has(&self, name: &str) -> bool {
        self.outputs.iter().any(|s| s == name)
    }
    pub fn planes(&self) -> impl Iterator<Item = &str> {
        // The interface comes first, since a composite beauty takes it in.
        self.interface.iter().map(|_| "interface")
            .chain(std::iter::once("beauty"))
            .chain(self.passes.iter().map(String::as_str))
    }
    pub fn images(&self, frame: u32, plane: &str) -> Vec<String> {
        if plane == "beauty" {
            self.outputs
                .iter()
                .filter(|k| k.as_str() != "wav")
                .map(|k| format!("{k}/{frame:06}.{k}"))
                .collect()
        } else if plane == "interface" {
            vec![format!("interface/{frame:06}.png")]
        } else {
            vec![format!("passes/{plane}/{frame:06}.exr")]
        }
    }
    pub fn sound(&self) -> Vec<String> {
        if !self.has("wav") {
            return vec![];
        }
        std::iter::once("mix.wav".into())
            .chain(self.stems.iter().map(|k| format!("stems/{k}.wav")))
            .collect()
    }
    pub fn estimate(&self, seq: &Sequence) -> Value {
        let pixels = self.width as u64 * self.height as u64;
        let count = self.frames.len() as u64;
        let per_pixel =
            self.has("png") as u64 * 3 + self.has("exr") as u64 * 8 + 8 * self.passes.len() as u64
                + self.interface.is_some() as u64 * 8;
        let masks = self
            .frames
            .iter()
            .map(|&i| self.review.masks(seq, i).len() as u64)
            .sum::<u64>();
        let audio =
            (seq.sample(self.range[1]) - seq.sample(self.range[0])) * 4 * self.sound().len() as u64;
        let rendered = self
            .frames
            .iter()
            .map(|&i| {
                let views = seq.views(i).len() as u64;
                self.planes()
                    .map(|p| {
                        if self.path_trace.is_some() && clock::light(p) {
                            // Kept from the picture.
                            0
                        } else if p == "beauty" && self.path_trace.is_some() {
                            views * (self.warmup + 2 * self.temporal) as u64
                        } else if clock::pass(p).is_ok_and(|v| v.1) {
                            views * (self.warmup + self.temporal * self.spatial) as u64
                        } else if p == "motion" {
                            2
                        } else {
                            1
                        }
                    })
                    .sum::<u64>()
            })
            .sum::<u64>();
        json!({"uncompressedBytes":pixels*(count*per_pixel+3*masks)+audio,"gpuTargetBytes":pixels*62+self.shadows as u64*self.shadows as u64*8,
            "readbackStripeBytes":self.tile_size*self.width*16,"maxGpuDraws":rendered+if masks==0{0}else{count*130},"masks":masks,"frames":count,"audioBytes":audio})
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct Plan {
    pub version: u32,
    pub revision: String,
    pub build_revision: String,
    pub build: String,
    pub seal: String,
    pub engine: String,
    pub renderer: Value,
    pub recording: Recording,
    pub state_hash: String,
    pub event_hash: String,
    pub sequence: Sequence,
    pub settings: Settings,
    pub counts: Value,
}

fn source_revision(db: &Db, s: &Session, a: &Value) -> Result<(String, Project)> {
    let revision = a.opt("revision").unwrap_or(&s.head).to_owned();
    Ok((revision.clone(), store::read(&db.sql, &revision)?))
}
pub(super) fn app(db: &Db, build: &str) -> Result<(PathBuf, Project, Vec<u8>, String)> {
    let dir = jobs::locate(db, build)?;
    let proof = pack::verify_originals(&dir)?;
    let files = project::local(&dir, &format!("app-{build}"))?;
    let p = project::cooked_world(&files)?;
    let bytes = fs::read(project::local(&files, "orders.psbc")?)?;
    Ok((dir, p, bytes, proof.text("manifestSha256")?.to_owned()))
}
/// The programs that draw a film, and what pins them to its plan.
pub(super) struct Runners {
    /// The folder of the web player.
    pub client: PathBuf,
    /// The native player, for a path-traced film.
    pub tracer: Option<PathBuf>,
    pub renderer: Value,
}
pub(super) fn runners(dir: &Path, build: &str, traced: bool) -> Result<Runners> {
    let (client, mut renderer) = client(dir, build)?;
    let mut tracer = None;
    if traced {
        let (path, sha) = engine::desktop::tracer()?;
        renderer["sha256"]["psychoengine-player"] = json!(sha);
        tracer = Some(path);
    }
    Ok(Runners { client, tracer, renderer })
}
/// An older web release can be read by a separately installed film renderer
/// with byte-for-byte compatible world inputs. Pin whichever runner is chosen.
fn client(dir: &Path, build: &str) -> Result<(PathBuf, Value)> {
    let app = project::local(dir, &format!("app-{build}"))?;
    let home = engine::project::canonical(pack::root())?;
    let streamed = app.join("levels.json").is_file()
        && !serde_json::from_slice::<Value>(&fs::read(project::local(&app, "levels.json")?)?)?["stream"].is_null();
    // Virtual textures are packed as pages named after their slot and level.
    let tiled = serde_json::from_slice::<Value>(&fs::read(project::local(dir, "manifest.json")?)?)?["files"]
        .as_object()
        .is_some_and(|files| files.keys().any(|name| name.contains("materials/") && name.contains("-v")));
    let has_api = |folder: &Path| -> bool {
        fs::read_to_string(folder.join("player.js")).is_ok_and(|s| {
            s.contains("filmStart(") && (!streamed || s.contains("cellWantsAt("))
                && (!tiled || s.contains("filmTilesOpen("))
        })
    };
    let path = if let Some(manual) = std::env::var_os("ENGINE_CINEMA_CLIENT") {
        engine::project::canonical(manual)?
    } else if has_api(&app) {
        app.clone()
    } else {
        home.join("target/client")
    };
    ensure!(
        has_api(&path),
        "offline player unavailable, build scripts/wasm.sh web"
    );
    let mut hashes = json!({});
    for file in ["player.js", "player_bg.wasm"] {
        hashes[file] = json!(pack::sha(&fs::read(project::local(&path, file)?)?));
    }
    for file in [
        "web/audio.mjs",
        "web/audio-graphs.mjs",
        "web/materials.mjs",
        "web/pipelines.mjs",
        "tests/runtime/harness.mjs",
        "tests/runtime/cinema-runtime.mjs",
        "tests/runtime/cinema-worker.mjs",
        "tests/runtime/cinema-mix.mjs",
    ] {
        hashes[file] = json!(pack::sha(&fs::read(project::local(&home, file)?)?));
    }
    if streamed {
        let file = "web/levels.mjs";
        hashes[file] = json!(pack::sha(&fs::read(project::local(&home, file)?)?));
    }
    let source = if path == app { "embedded" } else { "engine" };
    Ok((
        path,
        json!({"source":source,"sha256":hashes,"profile":"standard",
        "comparison":{"profile":"same-renderer-device","camera":"exact","schedule":"exact",
          "linearRgbRmse":0.0025,"displayRgbMeanAbsolute8":0.75,"displayRgbP99Absolute8":3}}),
    ))
}
pub(super) fn inspect(db: &Db, s: &Session, op: &str, a: &Value) -> Result<Value> {
    let (revision, source) = source_revision(db, s, a)?;
    let seq = timeline::parse(&source, a)?;
    let build = match a.opt("build") {
        Some(id) => Some(id.to_owned()),
        None if acting::needed(&seq) || inspection::Review::new(a)?.has("meshClearance") => Some(matching_build(db, &source)?),
        None => None,
    };
    let (p, code, meta) = if let Some(build) = build.as_deref() {
        let (dir, p, code, _) = app(db, build)?;
        (
            p,
            code,
            Some(project::local(&dir, &format!("app-{build}/scenery.json"))?),
        )
    } else {
        (source.clone(), project::compile(&source)?, None)
    };
    seq.validate(&p)?;
    let authored = if acting::needed(&seq) {
        let id = engine::runner::resolve(db, s, &json!({"build":build}))?;
        Some(store::read(&db.sql, &id)?)
    } else { None };
    let models = meta.as_deref().zip(authored.as_ref())
        .map(|(meta, authored)| acting::Source {meta, authored});
    let take = Take::record(&p, &code, &seq, &source, a, models, Some(&takes(db)?))?;
    let [w, h] = seq.aspect.unwrap_or([16, 9]);
    let factor = (1920 / w).min(1080 / h).max(1);
    let width = a.int("width", w * factor)?;
    let height = a.int("height", h * factor)?;
    ensure!(
        (1..=16384).contains(&width) && (1..=16384).contains(&height),
        "viewport must be 1–16384 pixels on each axis"
    );
    let director = Director {
        p: &p,
        seq: &seq,
        take: &take,
        width,
        height,
    };
    if op == "sequence.sample" {
        let (range, frames) = if ["frame", "frames", "shot", "range", "stride"]
            .iter()
            .all(|k| a.get(k).is_none())
        {
            ([0, seq.end()], vec![0])
        } else {
            select(&seq, a, true)?
        };
        let review = inspection::Review::new(a)?;
        let inspector = inspection::Inspector::new(&director, &review, meta.as_deref())?;
        let mut result = inspection::report(db, &revision, &seq, &review, range, &frames, |i| {
            inspector.sample(&director, i)
        })?;
        result["take"] = json!(take.recording.integrity);
        result["stateHash"] = json!(world::fingerprint(&take.hashes));
        result["eventHash"] = json!(take.event_hash);
        result["build"] = json!(build);
        result["viewport"] = inspection::viewport(&seq, width, height)?;
        return Ok(result);
    }
    director.check()?;
    Ok(
        json!({"valid":true,"revision":revision,"version":seq.version,"fps":seq.fps,"duration":seq.ticks(seq.end()as f64)/60.,
        "frames":seq.end(),"cuts":seq.shots.iter().map(|s|s.range[0]).collect::<Vec<_>>(),"samples":seq.sample(seq.end()),
        "take":take.recording.integrity,"ticks":take.recording.ticks,"state":take.recording.digest,"events":take.event_hash}),
    )
}
pub(super) fn folder(db: &Db, id: &str) -> Result<PathBuf> {
    ensure!(
        id.strip_prefix("film_")
            .is_some_and(|v| v.len() == 64 && v.bytes().all(|b| b.is_ascii_hexdigit())),
        "invalid film plan ID"
    );
    project::local(&db.root, &format!(".engine/films/{id}"))
}
/// Checkpoints of the takes that the films of this project show.
pub(super) fn takes(db: &Db) -> Result<PathBuf> {
    project::local(&db.root, ".engine/takes")
}
pub(super) fn root(id: &str) -> String {
    format!(".engine/films/{id}")
}
pub(super) fn read(db: &Db, id: &str) -> Result<Plan> {
    let dir = folder(db, id)?;
    let file = project::local(&dir, "plan.json")?;
    ensure!(
        fs::metadata(&file)?.len() <= 32 * 1024 * 1024,
        "oversized film plan"
    );
    let bytes = fs::read(file)?;
    ensure!(
        format!("film_{}", world::digest(&bytes)) == id,
        "film plan checksum mismatch"
    );
    let data: Plan = serde_json::from_slice(&bytes)?;
    ensure!(data.version == 1, "unknown film plan version");
    Ok(data)
}
pub(super) fn summary(id: &str, plan: &Plan) -> Value {
    let s = &plan.settings;
    let mut result = json!({"ready":true,"id":id,"plan":id,"fingerprint":&id[5..],"revision":plan.revision,"build":plan.build,
        "buildRevision":plan.build_revision,"manifest":format!("{}/manifest.json",root(id)),"root":root(id),"preset":s.preset,
        "fps":plan.sequence.fps,"range":s.range,"frames":s.frames.len(),"width":s.width,"height":s.height,
        "temporal":s.temporal,"spatial":s.spatial,"shadows":s.shadows,"warmup":s.warmup,"rays":s.rays,
        "outputs":s.outputs,"passes":s.passes,"estimate":s.estimate(&plan.sequence),"renderer":plan.renderer["source"],
        "take":plan.recording.integrity,"stateHash":plan.state_hash,"eventHash":plan.event_hash,"counts":plan.counts,
        "comparison":plan.renderer["comparison"],"mode":if s.preview{"preview"}else{"offline"},"graph":"film-v1","crop":plan.sequence.crop,"unavailablePasses":[],
        "settingsBelowMaster":{"resolution":s.width<3840||s.height<2160,"temporal":s.temporal<8,"spatial":s.spatial<4,
          "shadows":s.shadows<4096,"rays":s.rays<96,"warmup":s.warmup<8}});
    result["samplingSeed"] = json!(s.sampling_seed);
    if let Some(v)=&s.interface { result["interface"]=json!(v); }
    if let Some(options) = &s.path_trace {
        result["pathTrace"] = json!({"settings":options});
    }
    result["sampling"] = sampling::source(s.sampling_seed);
    if s.review.has("depthOfField") {
        result["apertureSampling"] = depth_of_field::sampling(s, true);
    }
    result
}
fn matching_build(db: &Db, source: &Project) -> Result<String> {
    // Camera-only revisions can reuse a build. An edit to any world,
    // script or asset requires a fresh build or an explicit older pin.
    let mut rows = db
        .sql
        .prepare("select id,revision from builds order by created desc,id desc limit 256")?;
    let mut seen = BTreeSet::new();
    for row in rows.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))? {
        let (build, rev) = row?;
        if !seen.insert(rev.clone()) {
            continue;
        }
        let p = store::read(&db.sql, &rev)?;
        if p.game == source.game
            && p.scene == source.scene
            && p.scripts == source.scripts
            && p.assets == source.assets
            && p.kits == source.kits
        {
            return Ok(build);
        }
    }
    bail!("no compatible build found, pass build or create one for the authored world")
}
pub(super) fn create(db: &Db, s: &Session, a: &Value, preview: bool) -> Result<(String, Plan)> {
    let (revision, source) = source_revision(db, s, a)?;
    let build = match a.opt("build") {
        Some(v) => v.to_owned(),
        None => matching_build(db, &source)?,
    };
    let build_revision = engine::runner::resolve(db, s, &json!({"build":build}))?;
    let authored = store::read(&db.sql, &build_revision)?;
    engine::assets::check_rights(&authored)?;
    let (dir, p, code, seal) = app(db, &build)?;
    let sequence = timeline::parse(&source, a)?;
    sequence.validate(&p)?;
    let mut settings = Settings::new(a, &sequence, preview)?;
    let Runners { client: player, renderer, .. } = runners(&dir, &build, settings.path_trace.is_some())?;
    if settings.passes.iter().any(|p|p=="motion")
        && fs::read_to_string(player.join("player.js"))?.contains("filmMotionVersion(") {
        settings.motion_pairs = Some(1);
    }
    // With one spatial sample the times are the same, and so is the plan's identity.
    if settings.temporal > 1 && settings.spatial > 1 {
        settings.own_times = Some(1);
    }
    if sequence.shots.iter().any(clip::authored) {
        ensure!(fs::read_to_string(player.join("player.js"))?.contains("filmClipVersion("),
            "clip tracks require filmClipVersion 1. Rebuild the game with the current player or set ENGINE_CINEMA_CLIENT");
    }
    if sequence.shots.iter().any(|s|s.stabilization.is_some()) {
        ensure!(fs::read_to_string(player.join("player.js"))?.contains("filmStabilizationVersion("),
            "stabilization requires filmStabilizationVersion 1. Rebuild the game with the current player or set ENGINE_CINEMA_CLIENT");
    }
    if sequence.shots.iter().any(|s|!s.lights.is_empty()) {
        ensure!(fs::read_to_string(player.join("player.js"))?.contains("filmLightVersion("),
            "shot lights require filmLightVersion 1. Rebuild the game with the current player or set ENGINE_CINEMA_CLIENT");
    }
    if world::levels::config(&p).is_some() {
        ensure!(fs::read_to_string(player.join("player.js"))?.contains("filmLevelVersion("),
            "a level film requires filmLevelVersion 1. Rebuild the game with the current player or set ENGINE_CINEMA_CLIENT");
    }
    if sequence.shots.iter().any(|s|s.actors.values().any(|a|a.pose.is_some())) {
        ensure!(fs::read_to_string(player.join("player.js"))?.contains("filmPoseVersion("),
            "actor poses require a player with filmPoseVersion 1. Rebuild the project with the current player");
    }
    let meta = project::local(&dir, &format!("app-{build}/scenery.json"))?;
    let take = Take::record(&p, &code, &sequence, &source, a,
        Some(acting::Source {meta:&meta, authored:&authored}), Some(&takes(db)?))?;
    let director = Director {
        p: &p,
        seq: &sequence,
        take: &take,
        width: settings.width,
        height: settings.height,
    };
    director.check()?;
    // Reject any overshoot between keys, including a cubic curve whose
    // integer keys pass validation but whose shutter samples are invalid.
    for &index in &settings.frames {
        for (shot, _) in sequence.views(index) {
            let width = director.camera(shot, index as f64)?.shutter / 360.;
            // A traced frame has its own moments beside those of the other passes.
            let traced = settings.path_trace.iter().flat_map(|_| settings.phases(1));
            for phase in settings.phases(settings.spatial).chain(traced) {
                director.shutter_camera(shot, index, index as f64 + phase * width)?;
            }
        }
    }
    if settings.has("wav") {
        director.audio(&settings)?;
    }
    let plan = Plan {
        version: 1,
        revision,
        build_revision,
        build,
        seal,
        renderer,
        engine: version(),
        recording: take.recording,
        state_hash: world::fingerprint(&take.hashes),
        event_hash: take.event_hash,
        sequence,
        settings,
        counts: json!({"entities": p.scene.entities.len()}),
    };
    let bytes = serde_json::to_vec(&plan)?;
    ensure!(bytes.len() <= 32 * 1024 * 1024, "oversized film plan");
    let id = format!("film_{}", world::digest(&bytes));
    let path = folder(db, &id)?;
    store::private_dir(&path)?;
    project::atomic(project::local(&path, "plan.json")?, bytes)?;
    Ok((id, plan))
}

/// Preserve explicit order and repeats. Frame production is deduplicated by
/// the plan, while inspection and sheets use the original selection.
pub(super) fn select(seq: &Sequence, a: &Value, flexible: bool) -> Result<([u32; 2], Vec<u32>)> {
    let mut chosen = 0;
    for k in ["shot", "range", "frames", "frame"] {
        chosen += usize::from(a.get(k).is_some());
    }
    ensure!(chosen <= 1, "choose one of frame, frames, range or shot");
    let range: [u32; 2] = if let Some(id) = a.opt("shot") {
        seq.shots
            .iter()
            .find(|s| s.id == id)
            .with_context(|| format!("unknown shot {id}"))?
            .range
    } else {
        a.get("range")
            .cloned()
            .map(serde_json::from_value)
            .transpose()?
            .unwrap_or([0, seq.end()])
    };
    let [start, end] = range;
    ensure!(
        start < end && end <= seq.end(),
        "range [start,end) must fall inside the cut"
    );
    let stride = a.int("stride", 1)?;
    ensure!(stride > 0 && stride <= 72000, "stride must be 1–72000");
    if a.get("stride").is_some() {
        ensure!(
            a.get("frames").is_none() && a.get("frame").is_none() && flexible,
            "stride requires a range or shot"
        );
    }
    let selection = if a.get("frame").is_some() {
        vec![a.int("frame", 0)?]
    } else if let Some(frames) = a.get("frames") {
        serde_json::from_value(frames.clone())?
    } else {
        (start..end).step_by(stride as usize).collect()
    };
    ensure!(
        !selection.is_empty()
            && selection.len() <= 72000
            && selection.iter().all(|i| (start..end).contains(i)),
        "selected frames must be inside the cut"
    );
    Ok((range, selection))
}

/// Preserve requested ordering and repeats but disallow images outside the plan.
pub(super) fn requested(plan: &Plan, a: &Value) -> Result<Vec<u32>> {
    let selected = if ["frame", "frames", "shot", "range", "stride"]
        .iter()
        .any(|k| a.get(k).is_some())
    {
        select(&plan.sequence, a, true)?.1
    } else {
        plan.settings.frames.clone()
    };
    let unique = selected.iter().copied().collect::<BTreeSet<_>>();
    ensure!(
        unique
            .iter()
            .all(|f| plan.settings.frames.binary_search(f).is_ok()),
        "frame outside pinned selection"
    );
    Ok(selected)
}
