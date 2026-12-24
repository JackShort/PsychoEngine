//! Checked binary envelope. Fonts and rasterized images are separate from the
//! stylesheet and portable, stripped Psychoscript program. No browser fonts.
use super::*;
/// A desktop-only game (`game.budgets.target = "native"`) reads its package
/// from disk. Its images, counted unpacked, can fill the largest atlas.
pub const NATIVE_MAX_PACKAGE_BYTES: usize = 512 * 1024 * 1024;
/// Web package envelope.
pub const MAX_PACKAGE_BYTES: usize = 128 * 1024 * 1024;
pub const MAX_IMAGE_EDGE: u32 = 4096;
pub const MAX_FONTS: usize = 128;
pub const MAX_IMAGES: usize = 2048;
pub const MAX_LOCALES: usize = 256;
pub const MAX_THEMES: usize = 256;
pub const MAX_SVG_BYTES: usize = 4 * 1024 * 1024;
const MAGIC: &[u8] = b"PUI0001\n";
#[derive(Clone, Default, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Config {
    pub version: u32,
    pub initial: Value,
    pub fonts: Fields,
    pub images: Fields,
    pub strings: Map<String, Fields>,
    pub themes: Map<String, Fields>,
    pub theme: String,
    pub locale: String,
    pub entry: String,
    pub hot_keys: Fields,
    pub presentation: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plane: Option<plane::Plane>,
}
#[derive(Clone, Debug)]
pub struct Image {
    pub size: [u32; 2],
    pub pixels: Vec<u8>,
}
pub struct Package {
    pub config: Config,
    pub sheet: css::Sheet,
    pub code: Vec<u8>,
    pub fonts: text::Fonts,
    pub images: Map<String, Image>,
    pub atlas_size: [u32; 2],
    pub digest: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Header {
    config: Config,
    sheet: css::Sheet,
    fonts: Vec<String>,
    images: Vec<(String, [u32; 2])>,
}
fn take<'a>(src: &mut &'a [u8]) -> Result<&'a [u8]> {
    let size = u32::from_le_bytes(
        src.get(..4)
            .ok_or("truncated UI record")?
            .try_into()
            .unwrap(),
    ) as usize;
    let bytes = src.get(4..4 + size).ok_or("truncated UI blob")?;
    *src = &src[4 + size..];
    Ok(bytes)
}
impl Package {
    pub fn open(data: &[u8]) -> Result<Self> {
        // The build held it to the project's target.
        if data.len() > NATIVE_MAX_PACKAGE_BYTES {
            return Err(format!("UI package exceeds {} MiB", NATIVE_MAX_PACKAGE_BYTES >> 20));
        }
        let mut bytes = data
            .strip_prefix(MAGIC)
            .ok_or("invalid UI package header")?;
        let mut meta: Header = world::parse_json_slice(take(&mut bytes)?)?;
        meta.sheet.build_index();
        let code = take(&mut bytes)?.to_vec();
        let mut fonts = text::Fonts::default();
        for key in meta.fonts {
            fonts.add(&key, take(&mut bytes)?.to_vec())?;
        }
        if fonts.faces.is_empty() {
            return Err("UI package needs a font".into());
        }
        let mut images = Map::new();
        for (key, size) in meta.images {
            let pixels = take(&mut bytes)?;
            if !size.iter().all(|s| (1..=MAX_IMAGE_EDGE).contains(s))
                || pixels.len() != (4 * u64::from(size[0]) * u64::from(size[1])) as usize
            {
                return Err("invalid UI image".into());
            }
            images.insert(
                key,
                Image {
                    size,
                    pixels: pixels.to_vec(),
                },
            );
        }
        if let Some(plane) = &meta.config.plane {
            plane.check(&meta.config.images)?;
            plane.check_sizes(|id| images.get(id).map(|v| v.size))?;
        }
        if !bytes.is_empty() {
            return Err("unexpected UI data".into());
        }
        Ok(Self {
            config: meta.config,
            sheet: meta.sheet,
            code,
            fonts,
            atlas_size: draw::image_size(images.values().map(|i| i.size), draw::NATIVE_MAX_EDGE)?,
            images,
            digest: blake3::hash(data).to_hex().to_string(),
        })
    }
}
#[cfg(feature = "compiler")]
pub mod compiler {
    use super::*;
    #[derive(Deserialize)]
    pub struct Source {
        pub jsx: String,
        pub css: String,
        #[serde(flatten)]
        pub config: Config,
    }
    pub fn compile(value: &Value) -> Result<(Config, css::Sheet, Vec<u8>)> {
        let Source {
            jsx,
            css,
            mut config,
        } = serde_json::from_value(value.clone()).map_err(|e| format!("ui/config.json {e}"))?;
        if config.version == 0 {
            config.version = 1
        }
        if config.initial.is_null() {
            config.initial = json!({})
        }
        if !config.initial.is_object()
            || config.fonts.len() > MAX_FONTS
            || config.images.len() > MAX_IMAGES
            || config.strings.len() > MAX_LOCALES
            || config.themes.len() > MAX_THEMES
        {
            return Err("invalid UI config or resource budget".into());
        }
        if config
            .themes
            .values()
            .flat_map(|v| v.keys())
            .any(|k| !k.starts_with("--"))
        {
            return Err("theme entries must be CSS variables".into());
        }
        if let Some(plane) = &config.plane {
            plane.check(&config.images)?;
        }
        let sheet = css::Sheet::parse(&css)?;
        let src = jsx::transform(&jsx)?;
        let mut program = world::Program::default();
        const PRELUDE: &str = concat!(include_str!("ui.psy"), "\n");
        program.push_str(PRELUDE);
        program.append(src);
        let held = world::holdings(world::Source::text(&program), PRELUDE.len());
        program.push_str(&format!("\n{}\nreturn {{step:__frame}}", held.unwrap_or_default()));
        let code = world::cook_rules(&program).map_err(|e| match e.strip_prefix(jsx::FILE) {
            Some(_) => e,
            None => format!("{} {e}", jsx::FILE),
        })?;
        Ok((config, sheet, code))
    }
    pub fn svg(bytes: &[u8]) -> Result<Image> {
        use resvg::{tiny_skia, usvg};
        if bytes.len() > MAX_SVG_BYTES || bytes.starts_with(&[0x1f, 0x8b]) {
            return Err(format!("UI accepts uncompressed SVG up to {} MiB", MAX_SVG_BYTES >> 20));
        }
        let mut options = usvg::Options::default();
        options.image_href_resolver.resolve_string = Box::new(|_, _| None);
        options.image_href_resolver.resolve_data = Box::new(|_, _, _| None);
        let tree = usvg::Tree::from_data(bytes, &options).map_err(|e| format!("SVG {e}"))?;
        let size = tree.size();
        let edge = MAX_IMAGE_EDGE as f32;
        let scale = (edge / size.width().max(size.height())).min(2.);
        let width = (size.width() * scale).ceil().clamp(1., edge) as u32;
        let height = (size.height() * scale).ceil().clamp(1., edge) as u32;
        let mut out = tiny_skia::Pixmap::new(width, height).ok_or("SVG allocation")?;
        resvg::render(
            &tree,
            tiny_skia::Transform::from_scale(scale, scale),
            &mut out.as_mut(),
        );
        let mut pixels = out.take();
        for c in pixels.chunks_exact_mut(4) {
            let a = c[3] as u32;
            if a > 0 {
                for v in &mut c[..3] {
                    *v = ((u32::from(*v) * 255 + a / 2) / a).min(255) as u8;
                }
            }
        }
        Ok(Image {
            size: [width, height],
            pixels,
        })
    }
    fn exceeded(limit: usize, native: bool, code: usize) -> String {
        let hint = if native { "" } else { ", or set game.budgets.target to \"native\" for a desktop game" };
        let code = code as f32 / (1 << 20) as f32;
        format!("UI package exceeds {} MiB, with {code:.1} MiB of compiled code. Use smaller or fewer images{hint}", limit >> 20)
    }
    pub fn build(
        value: &Value,
        font: impl FnMut(&str) -> Result<Vec<u8>>,
        image: impl FnMut(&str) -> Result<Image>,
    ) -> Result<Vec<u8>> {
        build_for(value, false, font, image)
    }
    /// Build for a desktop-only game when `native` is set.
    pub fn build_for(
        value: &Value,
        native: bool,
        mut font: impl FnMut(&str) -> Result<Vec<u8>>,
        mut image: impl FnMut(&str) -> Result<Image>,
    ) -> Result<Vec<u8>> {
        let (limit, edge) = if native {
            (NATIVE_MAX_PACKAGE_BYTES, draw::NATIVE_MAX_EDGE)
        } else {
            (MAX_PACKAGE_BYTES, draw::MAX_EDGE)
        };
        let (config, sheet, code) = compile(value)?;
        let size = code.len();
        let mut fonts = vec!["system".to_string()];
        let primary = match config.fonts.get("system").map(String::as_str) {
            Some("builtin:mono") => epaint_default_fonts::HACK_REGULAR.to_vec(),
            Some(id) => font(id)?,
            None => epaint_default_fonts::UBUNTU_LIGHT.to_vec(),
        };
        let mut blobs = vec![code, primary];
        let mut images = vec![];
        for (name, id) in &config.fonts {
            if name=="system" {continue;}
            let bytes = if id == "builtin:mono" {
                epaint_default_fonts::HACK_REGULAR.to_vec()
            } else {
                font(id)?
            };
            fonts.push(name.clone());
            blobs.push(bytes);
        }
        let mut pixels = 0;
        for (name, id) in &config.images {
            let item = image(id)?;
            if !item.size.iter().all(|n| (1..=MAX_IMAGE_EDGE).contains(n))
                || item.pixels.len() != (4 * u64::from(item.size[0]) * u64::from(item.size[1])) as usize
            {
                return Err(format!(
                    "invalid UI image {id}, expected RGBA up to {MAX_IMAGE_EDGE} x {MAX_IMAGE_EDGE}"
                ));
            }
            pixels += item.pixels.len();
            if pixels > limit {
                return Err(exceeded(limit, native, size));
            }
            images.push((name.clone(), item.size));
            blobs.push(item.pixels);
        }
        draw::image_size(images.iter().map(|(_, size)| *size), edge)?;
        if let Some(plane) = &config.plane {
            plane.check_sizes(|id| images.iter().find(|v| v.0 == id).map(|v| v.1))?;
        }
        let header = serde_json::to_vec(&Header {
            config,
            sheet,
            fonts,
            images,
        })
        .map_err(|e| e.to_string())?;
        let mut out = MAGIC.to_vec();
        for data in std::iter::once(header).chain(blobs) {
            out.extend_from_slice(&(data.len() as u32).to_le_bytes());
            out.extend_from_slice(&data);
        }
        if out.len() > limit {
            return Err(exceeded(limit, native, size));
        }
        Ok(out)
    }
    #[test]
    fn bytecode() {
        let v = json!({"jsx":"function Price(p){return <button id={p.id}>{p.children}</button>} function view(u){return <screen id='market'><Price id='trade'>Buy {u.state.cost}</Price></screen>}","css":"button {color:#ccc}","initial":{"cost":24}});
        let packed = build(&v, |_| unreachable!(), |_| unreachable!()).unwrap();
        assert!(!packed.windows(13).any(|w| w == b"function view"));
        let p = Package::open(&packed).unwrap();
        use world::OrderPolicy;
        let mut rules = world::Rules::new(&p.code).unwrap();
        let out = rules
            .frame(&json!({"state":p.config.initial,"local":{},"events":[]}))
            .unwrap();
        assert_eq!(out["tree"][0]["children"][0]["text"], "Buy 24");
        // One whose code runs handlers and view in one go, as an older one does, still works.
        let code = world::cook_rules("return {step(u){for(const e of u.events)u.state.n+=e;return {tree:[{tag:'text',props:{},children:[],text:'n '+u.state.n}],state:u.state,local:{},commands:[],windows:{}}}}").unwrap();
        let ui = |events: Value| json!({"state":{"n":1},"local":{},"events":events}).as_object().unwrap().clone();
        let mut rules = world::Rules::new(&code).unwrap();
        for (events, n, settled) in [(json!([]), 1, true), (json!([2]), 3, false)] {
            let (reply, _) = rules.show(ui(events), Some(Default::default()), &[], true, 1_000_000).unwrap();
            assert_eq!((reply.tree.unwrap()[0].text.as_str(), &reply.state["n"], reply.settled), (&*format!("n {n}"), &json!(n), settled));
        }
    }
    #[test]
    fn forbidden_words_are_free_in_interface_text() {
        let view = |body: &str| {
            compile(&json!({"css":"","jsx":format!("function view(u){{return <screen>{body}</screen>}}")}))
        };
        let (_, _, code) = view(
            "<button id={'console-'+'tab'} onPress=\"done\" title='import'>Don't await a random Date {/* eval */}</button>",
        )
        .unwrap();
        use world::OrderPolicy;
        let out = world::Rules::new(&code)
            .unwrap()
            .frame(&json!({"state":{},"local":{},"events":[]}))
            .unwrap();
        let button = &out["tree"][0]["children"][0];
        assert_eq!(button["props"]["id"], "console-tab");
        assert_eq!(button["text"], "Don't await a random Date ");
        // Shown text may be any word. Read back as a key, it leads nowhere.
        let run = |jsx: &str| {
            let (_, _, code) = compile(&json!({"css":"","jsx":jsx})).unwrap();
            world::Rules::new(&code).unwrap().frame(&json!({"state":{},"local":{},"events":[{}]}))
        };
        let out = run("function view(u){return <screen><text>\n prototype </text><text>constructor</text></screen>}").unwrap();
        assert_eq!(out["tree"][0]["children"][0]["text"], "prototype");
        assert_eq!(out["tree"][0]["children"][1]["text"], "constructor");
        for (body, reason) in [
            ("u[c][p].n=1", "not extensible"),
            ("[][c][p].push=1", "read only"),
            ("view[c]('return 1')()", "Function constructor"),
        ] {
            let error = run(&format!(
                "function Key(k){{return k.children[0]}} function view(u){{return <screen/>}}
                function handle(e,s,u){{const c=<Key>constructor</Key>, p=<Key>prototype</Key>; {body}}}"
            ))
            .unwrap_err();
            assert!(error.contains(reason), "{body}: {error}");
        }
        // The body starts at column 33 of the first line.
        for (body, name, place) in [
            ("<text>console {Date.now()}</text>", "Date", "1:48"),
            ("\n<text id={`a${console}`}/>", "console", "2:15"),
            ("<row/>\n{/* é */}<text {...u['constructor']}/>", "constructor", "2:22"),
            ("{1 // eval\n}<text>\n  {'prototype'}</text>", "prototype", "3:4"),
            ("<text id='constructor'>a</text>", "constructor", "1:42"),
            ("<text>{u['constructor']}</text>", "constructor", "1:42"),
            ("<text random/>", "random", "1:39"),
            ("<row/>\n<Date/>", "Date", "2:2"),
        ] {
            let error = view(body).err().unwrap();
            assert!(
                error.starts_with(&format!("ui/game.jsx:{place} unsupported gameplay identifier {name}")),
                "{error}"
            );
        }
    }
}
