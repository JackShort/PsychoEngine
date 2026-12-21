//! Naming conventions of a MetaHuman export. Mesh names come from the DNA
//! (`head_lod0_mesh`), material names from Unreal Engine's baked instances
//! (`MI_Face_Skin_Baked_LOD0`), and textures from either UE5 Content Browser
//! (`T_Head_Basecolor.png`, `T_Head_SRMF.png`) or MetaHuman Creator DCC Export
//! (`head_color_map.png`, `Maps/Head/normal_map.png`, `head_wm1_normal_map.png`).
use super::textures::PackedLayout;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Part {
    Head,
    Body,
    Teeth,
    Eye,
    Eyelashes,
    EyeShell,
    EyeEdge,
    Saliva,
    Cartilage,
    HairCards,
    HairMesh,
    Clothing,
    Other,
}
impl Part {
    pub fn label(self) -> &'static str {
        match self {
            Part::Head => "head",
            Part::Body => "body",
            Part::Teeth => "teeth",
            Part::Eye => "eye",
            Part::Eyelashes => "eyelashes",
            Part::EyeShell => "eyeshell",
            Part::EyeEdge => "eyeEdge",
            Part::Saliva => "saliva",
            Part::Cartilage => "cartilage",
            Part::HairCards => "hairCards",
            Part::HairMesh => "hairMesh",
            Part::Clothing => "clothing",
            Part::Other => "other",
        }
    }
    /// Face parts share one authored level of detail.
    pub fn component(self) -> Component {
        match self {
            Part::Body => Component::Body,
            Part::HairCards | Part::HairMesh => Component::Hair,
            Part::Clothing | Part::Other => Component::Other,
            _ => Component::Face,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Component {
    Face,
    Body,
    Hair,
    Other,
}
impl Component {
    pub fn label(self) -> &'static str {
        match self {
            Component::Face => "face",
            Component::Body => "body",
            Component::Hair => "hair",
            Component::Other => "other",
        }
    }
}

/// Lower-case words. A change from lower to upper case and every character
/// outside letters and digits starts a new word, so `MI_EyeL_Baked` gives
/// `mi`, `eye`, `l`, `baked` and `eyeLeft_lod0_mesh` gives `eye`, `left`,
/// `lod0`, `mesh`.
pub(super) fn words(name: &str) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut previous = ' ';
    for c in name.chars() {
        if !c.is_ascii_alphanumeric() {
            out.push(String::new());
        } else {
            if c.is_ascii_uppercase() && previous.is_ascii_lowercase() {
                out.push(String::new());
            }
            out.last_mut().unwrap().push(c.to_ascii_lowercase());
        }
        previous = c;
    }
    out.retain(|w| !w.is_empty());
    out
}
fn has(list: &[String], options: &[&str]) -> bool {
    list.iter().any(|w| options.contains(&w.as_str()))
}
fn starts(list: &[String], options: &[&str]) -> bool {
    list.iter()
        .any(|w| options.iter().any(|o| w.starts_with(o)))
}

/// The level in `head_lod3_mesh`, `SKM_Face_LOD2` or `Body_LOD_1`.
pub(super) fn lod(name: &str) -> Option<usize> {
    let lower = name.to_ascii_lowercase();
    let mut rest = lower.as_str();
    while let Some(at) = rest.find("lod") {
        let tail = rest[at + 3..].trim_start_matches('_');
        let digits = tail
            .chars()
            .take_while(char::is_ascii_digit)
            .collect::<String>();
        if let Ok(n) = digits.parse::<usize>() {
            if n < 16 {
                return Some(n);
            }
        }
        rest = &rest[at + 3..];
    }
    None
}

fn classify(list: &[String]) -> Option<Part> {
    let joined = list.concat();
    Some(if joined.contains("eyelash") || has(list, &["lashes", "lash"]) {
        Part::Eyelashes
    } else if joined.contains("eyeshell") || joined.contains("eyeocclusion") || has(list, &["occlusion"]) {
        Part::EyeShell
    } else if joined.contains("eyeedge") || has(list, &["lacrimal", "tearline"]) {
        Part::EyeEdge
    } else if has(list, &["saliva"]) {
        Part::Saliva
    } else if has(list, &["cartilage"]) {
        Part::Cartilage
    } else if has(list, &["teeth", "tooth", "tongue", "gums"]) {
        Part::Teeth
    } else if has(list, &["cards", "card"]) {
        Part::HairCards
    } else if has(list, &["hair", "groom", "beard", "mustache", "moustache", "eyebrows", "eyebrow", "fuzz", "peachfuzz", "helmet"]) {
        Part::HairMesh
    } else if starts(list, &["eye"]) || has(list, &["iris", "sclera"]) {
        Part::Eye
    } else if has(list, &["head", "face"]) {
        Part::Head
    } else if has(list, &["body", "torso", "legs", "arms"]) {
        Part::Body
    } else if has(list, &[
        "top", "bottom", "shirt", "jacket", "hoodie", "pants", "jeans", "skirt", "dress",
        "cloth", "clothing", "outfit", "fabric", "shoe", "shoes", "boots", "sneakers",
    ]) {
        Part::Clothing
    } else {
        return None;
    })
}
/// Classify one material section of a mesh node.
///
/// Multi-section meshes (UE5 Content Browser exports, Geometry Export combined
/// full-body FBX, or DNA-named containers with multiple material slots like
/// `head_lod0_mesh` carrying both skin and teeth materials) let the section's
/// material name decide first so sub-parts like teeth or eyes are never folded
/// into the container part. Single-section DNA sub-meshes (`eyeLeft_lod0_mesh`)
/// still let the DNA mesh name win over generic shaders.
pub(super) fn part_for_section(mesh: &str, material: &str, section_count: usize) -> Part {
    let node = words(mesh);
    let mat = words(material);
    let mat_part = classify(&mat);
    let node_part = classify(&node);
    if section_count > 1 {
        return mat_part.or(node_part).unwrap_or(Part::Other);
    }
    let is_dna_mesh =
        node.last().is_some_and(|w| w == "mesh") && node.iter().any(|w| w.starts_with("lod"));
    if is_dna_mesh {
        if let Some(p) = node_part {
            // If a container DNA mesh (`head_lod0_mesh` / `body_lod0_mesh`) carries
            // a more specific sub-part material (e.g. `MI_Teeth_Baked`), honor the material.
            if matches!(p, Part::Head | Part::Body) {
                if let Some(mp) = mat_part {
                    if mp != p {
                        return mp;
                    }
                }
            }
            return p;
        }
    }
    mat_part.or(node_part).unwrap_or(Part::Other)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Role {
    Color,
    Normal,
    Roughness,
    Metallic,
    Cavity,
    Occlusion,
    Alpha,
}
impl Role {
    pub fn key(self) -> &'static str {
        match self {
            Role::Color => "color",
            Role::Normal => "normal",
            Role::Roughness => "roughness",
            Role::Metallic => "metallic",
            Role::Cavity => "cavity",
            Role::Occlusion => "occlusion",
            Role::Alpha => "alpha",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum WrinkleRole {
    Wm1,
    Wm2,
    Wm3,
    Stretched,
    Compressed,
    Regions,
}
impl WrinkleRole {
    pub fn key(self) -> &'static str {
        match self {
            Self::Wm1 => "wm1",
            Self::Wm2 => "wm2",
            Self::Wm3 => "wm3",
            Self::Stretched => "stretched",
            Self::Compressed => "compressed",
            Self::Regions => "regions",
        }
    }
}

pub(super) enum Texture {
    Map(Part, Role),
    /// A UE5 packed channel texture (`SRMF`, `SRM`, `ORM`/`ARM`) to be unpacked.
    Packed(Part, PackedLayout),
    /// An animated wrinkle normal or region-mask map paired with `.dna` `AnimatedMaps`.
    Wrinkle(Part, WrinkleRole),
    /// A recognised MetaHuman map that this renderer cannot use.
    Unused(&'static str),
    Unknown,
}

fn part_from_words(list: &[String]) -> Option<Part> {
    match classify(list) {
        Some(Part::HairMesh) => Some(Part::HairCards),
        Some(p) => Some(p),
        None if has(list, &["chest", "torso"]) => Some(Part::Body),
        None if has(list, &["skin"]) => Some(Part::Head),
        None => None,
    }
}

/// Resolve part from filename tokens first, falling back to immediate parent
/// directory names (for DCC Export layouts like `Maps/Head/color_map.png`).
fn texture_part(path: &str, stem_words: &[String]) -> Option<Part> {
    if let Some(p) = part_from_words(stem_words) {
        return Some(p);
    }
    let mut dirs = path.rsplit('/').skip(1);
    for dir in dirs.by_ref().take(2) {
        let dir_words = words(dir);
        if let Some(p) = part_from_words(&dir_words) {
            return Some(p);
        }
    }
    None
}

/// Last meaningful token before optional trailing DCC/UDIM suffixes (`map`, `1001`, `4k`).
fn trailing_channel_token<'a>(list: &'a [String]) -> Option<&'a str> {
    let mut iter = list.iter().rev().peekable();
    while let Some(w) = iter.peek() {
        let s = w.as_str();
        if matches!(s, "map" | "tex" | "texture" | "1001" | "1002" | "1k" | "2k" | "4k" | "8k" | "baked") {
            iter.next();
        } else {
            break;
        }
    }
    let tok = iter.next()?.as_str();
    // Guard against lateral suffixes like `Eye_R` or `Eye_L` being misread as roughness.
    if tok == "r" && iter.peek().is_some_and(|prev| prev.starts_with("eye")) {
        return None;
    }
    Some(tok)
}

pub(super) fn texture(path: &str) -> Texture {
    let stem = path.rsplit('/').next().unwrap_or(path);
    let stem = stem.rsplit_once('.').map_or(stem, |x| x.0);
    let list = words(stem);
    let joined = list.concat();

    if has(&list, &["underwear"]) {
        return Texture::Unused("underwear variants are not selected automatically");
    }
    if has(&list, &["scatter", "sss", "subsurface", "thickness"]) {
        return Texture::Unused("scatter maps have no slot. The skin family uses a fixed profile");
    }
    if has(&list, &["depth", "tangent", "attribute", "attributes", "roottip", "seed", "id", "flow"]) {
        return Texture::Unused("hair card attribute maps are not read. Colour comes from hairColor");
    }

    // Animated blood-flow / colour delta maps (cm1..cm3 or basecolor animated delta)
    // still have no shader slot, whereas animated wrinkle normal/region maps are
    // recognised as `Texture::Wrinkle` so `.dna` `AnimatedMaps` can bind them.
    let is_color_word = joined.contains("basecolor")
        || joined.contains("color")
        || has(&list, &["bc", "albedo", "colour", "diffuse"]);
    let is_normal_word = joined.contains("normal") || has(&list, &["n", "nrm", "norm"]);
    if has(&list, &["cm1", "cm2", "cm3"]) || (has(&list, &["animated", "delta"]) && is_color_word) {
        return Texture::Unused("animated wrinkle and blood-flow maps need the face rig");
    }
    if has(&list, &["wm1", "wm2", "wm3", "wrinkle", "wrinkles"])
        || (has(&list, &["stretched", "compressed"]) && (is_normal_word || has(&list, &["wrinkle", "wrinkles", "head", "face"])))
    {
        if has(&list, &["lod"]) || list.iter().any(|w| w.starts_with("lod")) {
            return Texture::Unused("per-level texture variants are not needed");
        }
        let role = if has(&list, &["regions", "region", "mask", "masks"]) && !is_normal_word {
            WrinkleRole::Regions
        } else if has(&list, &["stretched", "stretch"]) {
            WrinkleRole::Stretched
        } else if has(&list, &["compressed", "compress"]) {
            WrinkleRole::Compressed
        } else if has(&list, &["wm1"]) {
            WrinkleRole::Wm1
        } else if has(&list, &["wm2"]) {
            WrinkleRole::Wm2
        } else if has(&list, &["wm3"]) {
            WrinkleRole::Wm3
        } else {
            WrinkleRole::Compressed
        };
        let part = texture_part(path, &list).unwrap_or(Part::Head);
        return Texture::Wrinkle(part, role);
    }
    if has(&list, &["animated", "delta"]) {
        return Texture::Unused("animated wrinkle and blood-flow maps need the face rig");
    }

    if has(&list, &["lod"]) || list.iter().any(|w| w.starts_with("lod")) {
        return Texture::Unused("per-level texture variants are not needed");
    }

    // UE5 packed maps (SRMF / SRM / ORM / ARM): unpack channels instead of dropping.
    if has(&list, &["srmf"]) {
        let Some(part) = texture_part(path, &list) else {
            return Texture::Unknown;
        };
        return Texture::Packed(part, PackedLayout::Srmf);
    }
    if has(&list, &["srm"]) {
        let Some(part) = texture_part(path, &list) else {
            return Texture::Unknown;
        };
        return Texture::Packed(part, PackedLayout::Srm);
    }
    if has(&list, &["orm", "arm", "occlusionroughnessmetallic"])
        || joined.contains("occlusionroughnessmetallic")
    {
        let Some(part) = texture_part(path, &list) else {
            return Texture::Unknown;
        };
        return Texture::Packed(part, PackedLayout::Orm);
    }
    if has(&list, &["specular", "spec"]) {
        return Texture::Unused("standalone specular maps have no slot. Supply settings.materials.<name>.roughness");
    }

    let role = if is_normal_word {
        Role::Normal
    } else if has(&list, &["roughness", "rough"]) {
        Role::Roughness
    } else if has(&list, &["metallic", "metalness", "metal"]) {
        Role::Metallic
    } else if has(&list, &["cavity", "cav"]) {
        Role::Cavity
    } else if has(&list, &["ao", "occlusion"]) {
        Role::Occlusion
    } else if has(&list, &["coverage", "opacity", "alpha", "mask"]) {
        Role::Alpha
    } else if is_color_word {
        Role::Color
    } else {
        // Fallback to single-letter UE5/DCC trailing suffixes (`_D`, `_N`, `_R`, `_M`, `_C`, `_A`).
        match trailing_channel_token(&list) {
            Some("d") => Role::Color,
            Some("n") => Role::Normal,
            Some("r") => Role::Roughness,
            Some("m") => Role::Metallic,
            Some("c") => Role::Cavity,
            Some("a") => Role::Alpha,
            _ => return Texture::Unknown,
        }
    };
    let Some(part) = texture_part(path, &list) else {
        return Texture::Unknown;
    };
    Texture::Map(part, role)
}

/// Joints the engine can drive on a face without Epic's rig logic.
pub(super) const JAW: &str = "FACIAL_C_Jaw";
pub(super) const EYE_LEFT: &str = "FACIAL_L_Eye";
pub(super) const EYE_RIGHT: &str = "FACIAL_R_Eye";
pub(super) fn facial(name: &str) -> bool {
    name.len() > 7 && name[..7].eq_ignore_ascii_case("FACIAL_")
}

/// Source joint to MetaHuman body joint for `settings.retarget.map`. The
/// engine's generated humanoid and the common Mixamo names have three spine
/// joints, a MetaHuman has five.
pub(super) fn retarget_maps() -> serde_json::Value {
    let mut humanoid = serde_json::Map::new();
    let mut mixamo = serde_json::Map::new();
    for (engine, mix, target) in [
        ("pelvis", "Hips", "pelvis"),
        ("spine", "Spine", "spine_02"),
        ("chest", "Spine1", "spine_04"),
        ("", "Spine2", "spine_05"),
        ("neck", "Neck", "neck_01"),
        ("head", "Head", "head"),
    ] {
        if !engine.is_empty() {
            humanoid.insert(engine.into(), target.into());
        }
        mixamo.insert(format!("mixamorig:{mix}"), target.into());
    }
    for (side, long) in [("l", "Left"), ("r", "Right")] {
        for (engine, mix, target) in [
            ("", "Shoulder", "clavicle"),
            ("upperarm", "Arm", "upperarm"),
            ("lowerarm", "ForeArm", "lowerarm"),
            ("hand", "Hand", "hand"),
            ("thigh", "UpLeg", "thigh"),
            ("calf", "Leg", "calf"),
            ("foot", "Foot", "foot"),
            ("", "ToeBase", "ball"),
        ] {
            if !engine.is_empty() {
                humanoid.insert(format!("{engine}_{side}"), format!("{target}_{side}").into());
            }
            mixamo.insert(
                format!("mixamorig:{long}{mix}"),
                format!("{target}_{side}").into(),
            );
        }
    }
    serde_json::json!({"humanoid":humanoid,"mixamo":mixamo})
}
