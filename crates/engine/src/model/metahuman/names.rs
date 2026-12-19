//! Naming conventions of a MetaHuman export. Mesh names come from the DNA
//! (`head_lod0_mesh`), material names from Unreal Engine's baked instances
//! (`MI_Face_Skin_Baked_LOD0`). Texture file names are matched by token,
//! because no public reference fixes them.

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
/// A mesh named by the DNA decides first. An Unreal Engine export has one
/// mesh per level with a material per section, so the material decides next.
pub(super) fn part(mesh: &str, material: &str) -> Part {
    let node = words(mesh);
    if node.last().is_some_and(|w| w == "mesh") && node.iter().any(|w| w.starts_with("lod")) {
        if let Some(p) = classify(&node) {
            return p;
        }
    }
    classify(&words(material))
        .or_else(|| classify(&node))
        .unwrap_or(Part::Other)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Role {
    Color,
    Normal,
    Roughness,
    Occlusion,
    Alpha,
}
impl Role {
    pub fn key(self) -> &'static str {
        match self {
            Role::Color => "color",
            Role::Normal => "normal",
            Role::Roughness => "roughness",
            Role::Occlusion => "occlusion",
            Role::Alpha => "alpha",
        }
    }
}
pub(super) enum Texture {
    Map(Part, Role),
    /// A recognised MetaHuman map that this renderer cannot use.
    Unused(&'static str),
    Unknown,
}
pub(super) fn texture(path: &str) -> Texture {
    let stem = path.rsplit('/').next().unwrap_or(path);
    let stem = stem.rsplit_once('.').map_or(stem, |x| x.0);
    let list = words(stem);
    let joined = list.concat();
    if has(&list, &["animated", "delta", "cm1", "cm2", "cm3", "wm1", "wm2", "wm3"]) {
        return Texture::Unused("animated wrinkle and blood-flow maps need the face rig");
    }
    if has(&list, &["scatter", "sss", "subsurface", "thickness"]) {
        return Texture::Unused("scatter maps have no slot. The skin family uses a fixed profile");
    }
    if has(&list, &["srmf", "srm", "specular", "spec"]) {
        return Texture::Unused("packed specular maps are not read. Supply settings.materials.<name>.roughness");
    }
    if has(&list, &["underwear"]) {
        return Texture::Unused("underwear variants are not selected automatically");
    }
    if has(&list, &["depth", "tangent", "attribute", "attributes", "roottip", "seed", "id", "flow"]) {
        return Texture::Unused("hair card attribute maps are not read. Colour comes from hairColor");
    }
    let role = if joined.contains("normal") || has(&list, &["n", "nrm"]) {
        Role::Normal
    } else if has(&list, &["roughness", "rough"]) {
        Role::Roughness
    } else if has(&list, &["cavity", "ao"]) {
        Role::Occlusion
    } else if has(&list, &["coverage", "opacity", "alpha", "mask"]) {
        Role::Alpha
    } else if joined.contains("basecolor") || joined.contains("color") || has(&list, &["bc", "albedo", "colour", "diffuse"]) {
        Role::Color
    } else {
        return Texture::Unknown;
    };
    if has(&list, &["lod"]) || list.iter().any(|w| w.starts_with("lod")) {
        return Texture::Unused("per-level texture variants are not needed");
    }
    let part = match classify(&list) {
        Some(Part::HairMesh) => Part::HairCards,
        Some(p) => p,
        None if has(&list, &["chest"]) => Part::Body,
        None if has(&list, &["skin"]) => Part::Head,
        None => return Texture::Unknown,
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
