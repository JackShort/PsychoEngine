//! What agents say, and what it is called here. Checked before spelling.
use crate::kernel::fault::nearest;

/// Words people know from other tools, by where they appear.
const FUNCTIONS: &[(&str, &str)] = &[
    ("cube", "box"), ("cuboid", "box"), ("block", "box"), ("rectangle", "rect"), ("square", "rect"),
    ("cone", "cylinder"), ("cyl", "cylinder"), ("rod", "cylinder"), ("disc", "cylinder"), ("disk", "cylinder"),
    ("pipe", "tube"), ("icosphere", "sphere"), ("pill", "capsule"), ("donut", "torus"),
    ("ramp", "wedge"), ("lathe", "revolve"), ("prism", "extrude"), ("merge", "union"), ("group", "union"),
    ("combine", "union"), ("join", "union"), ("smoothUnion", "blend"), ("metaball", "blend"), ("polyhedron", "mesh"),
    ("hexagon", "ngon"), ("ellipse3d", "ellipsoid"), ("spheroid", "ellipsoid"), ("egg", "ellipsoid"), ("arm", "limb"), ("leg", "limb"),
    ("branch", "limb"), ("tentacle", "limb"), ("tail", "limb"), ("stone", "rock"), ("boulder", "rock"), ("smin", "blend"), ("animation", "clip"), ("animate", "clip"), ("parameters", "params"), ("param", "params"),
    ("prismatic", "slider"), ("thread", "screw"), ("helical", "screw"), ("revolute", "hinge"), ("wheel", "spin"), ("skeleton", "rig"), ("armature", "rig"),
    ("anchor", "spot"), ("degrees", "deg"), ("vector", "vec"), ("vec3", "vec"), ("rng", "random"), ("mat", "material"),
    ("instances", "scatter"), ("instance", "scatter"), ("distribute", "scatter"), ("addPart", "part"), ("component", "part"), ("shape", "outline"), ("path", "line"), ("bezier", "curve"),
];
const METHODS: &[(&str, &str)] = &[
    ("fillet", "bevel"), ("chamfer", "bevel"), ("round", "bevel"), ("smooth", "subdivide"), ("translate", "move"),
    ("position", "at"), ("place", "at"), ("moveTo", "at"), ("center", "at"), ("rotate", "turn"), ("rotation", "turn"),
    ("subtract", "cut"), ("difference", "cut"), ("minus", "cut"), ("remove", "cut"), ("hole", "cut"), ("carve", "cut"),
    ("union", "add"), ("merge", "add"), ("join", "add"), ("plus", "add"), ("fuse", "add"), ("combine", "add"),
    ("hollow", "shell"), ("material", "paint"), ("color", "paint"), ("above", "on"), ("onTop", "on"), ("attach", "on"),
    ("below", "under"), ("nextTo", "beside"), ("repeat", "row"), ("array", "row"), ("linear", "row"), ("copies", "row"),
    ("polar", "ring"), ("radial", "ring"), ("circular", "ring"), ("reflect", "mirror"), ("resize", "scale"),
    ("lookAt", "facing"), ("face", "facing"), ("orient", "facing"), ("rename", "name"), ("label", "name"),
    ("anchor", "at"), ("normalize", "unit"), ("lerp", "mix"), ("subtract", "sub"), ("multiply", "scale"), ("mul", "scale"), ("decimate", "reduce"), ("simplify", "reduce"), ("remesh", "reduce"), ("retopo", "reduce"), ("noise", "displace"),
    ("roughen", "displace"), ("perturb", "displace"), ("subdiv", "subdivide"), ("trim", "slice"), ("split", "slice"), ("inset", "offset"), ("grow", "offset"), ("rounded", "round"),
];
const OPTIONS: &[(&str, &str)] = &[
    ("r", "radius"), ("rad", "radius"), ("h", "height"), ("length", "height"), ("len", "height"), ("depth", "height"),
    ("thickness", "wall"), ("direction", "axis"), ("sides", "segments"), ("resolution", "segments"), ("steps", "segments"),
    ("bevel", "round"), ("fillet", "round"), ("chamfer", "round"), ("radiusTop", "top"), ("topRadius", "top"), ("r2", "top"),
    ("colour", "color"), ("rough", "roughness"), ("metalness", "metallic"), ("metal", "metallic"), ("emissive", "glow"),
    ("alpha", "opacity"), ("duration", "seconds"), ("length", "seconds"), ("looping", "loop"), ("keys", "tracks"),
    ("pivot", "at"), ("anchor", "at"), ("position", "at"), ("range", "limits"), ("tris", "triangles"), ("polygons", "triangles"),
    ("description", "about"), ("default", "value"), ("choices", "options"), ("enum", "options"), ("rotation", "spin"),
    ("angle", "spin"), ("distance", "gap"), ("centre", "center"), ("thickness", "width"), ("size", "width"), ("radius", "width"),
    ("shape", "curve"), ("profile", "outline"), ("colliders", "collider"), ("easing", "ease"), ("t", "time"), ("translate", "move"),
    ("position", "move"), ("keep", "both"), ("offset", "step"), ("spacing", "step"), ("n", "count"), ("weight", "mass"),
    ("kg", "mass"), ("kilograms", "mass"),
    ("amount", "by"), ("amplitude", "by"), ("strength", "by"), ("frequency", "size"), ("octaves", "detail"), ("kind", "relief"), ("type", "relief"),
    ("smoothness", "radius"), ("subtract", "minus"), ("sharpness", "hold"), ("crease", "keep"), ("path", "points"), ("scale", "stretch"),
    ("radius", "radii"),
];
/// The allowed word an unknown one most likely means.
pub fn near<'a>(kind: &str, word: &str, options: &[&'a str]) -> Option<&'a str> {
    let table: &[(&str, &str)] = match kind {
        "function" => FUNCTIONS,
        "method" => METHODS,
        "option" => OPTIONS,
        _ => &[],
    };
    let known = table.iter().filter(|(from, _)| from.eq_ignore_ascii_case(word));
    known.filter_map(|(_, to)| options.iter().find(|o| *o == to)).next().copied()
        .or_else(|| options.iter().find(|o| o.eq_ignore_ascii_case(word)).copied())
        .or_else(|| nearest(word, options.iter().copied()).filter(|o| word.len() > 4 || o.chars().next() == word.chars().next()))
}
/// A whole example where one word is not enough.
pub fn example(function: &str) -> Option<&'static str> {
    Some(match function {
        "cone" => "cylinder({ radius: 0.2, height: 0.4, top: 0 })",
        "square" => "rect(0.2, 0.2)",
        "disc" | "disk" => "cylinder({ radius: 0.2, height: 0.02 })",
        "hexagon" => "ngon(6, 0.2)",
        "prism" => "extrude(ngon(6, 0.2), 0.4)",
        "difference" | "subtract" => "body.cut(tool, \"hole\")",
        "translate" => "shape.move([0, 0.1, 0])",
        "rotate" => "shape.turn(\"y\", 45)",
        "print" | "log" => "console.log(\"text\")",
        "smoothUnion" | "metaball" => "blend([a, b], 0.05)",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn familiar_words_win_over_spelling() {
        assert_eq!(near("method", "fillet", &["move", "bevel"]), Some("bevel"));
        assert_eq!(near("option", "length", &["name", "seconds", "tracks"]), Some("seconds"));
        assert_eq!(near("option", "Radius", &["height", "radius"]), Some("radius"));
        assert_eq!(near("option", "zebra", &["height", "radius"]), None);
        assert_eq!(near("value", "stel", &["steel", "wood"]), Some("steel"));
    }
}
