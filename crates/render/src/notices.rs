//! What the picture has less of than the project asked for, in plain words.
//! Each notice says what is lost, why, and what an author can change. They
//! come from the numbers that the rest of the report already holds, so a
//! limit that shows up there cannot stay silent.
use serde_json::{Value, json};

/// Models named in one notice.
const NAMED: usize = 4;

fn count(v: &Value) -> u64 {
    v.as_u64().unwrap_or_else(|| v.as_array().map_or(0, |a| a.len() as u64))
}
fn mib(v: &Value) -> u64 {
    count(v).div_ceil(1 << 20)
}
fn some(n: u64, one: &str) -> String {
    format!("{} {one}{}", amount(n), if n == 1 { "" } else { "s" })
}
/// A number as one says it.
fn amount(n: u64) -> String {
    match n {
        0..10_000 => n.to_string(),
        10_000..1_000_000 => format!("{} thousand", (n + 500) / 1000),
        _ => format!("{:.1} million", n as f64 / 1e6),
    }
}
/// The first few names, and how many more there are.
fn names<'a>(all: impl Iterator<Item = &'a str>) -> String {
    let mut all = all.map(|n| if n.is_empty() { "a built-in shape" } else { n }).collect::<Vec<_>>();
    all.dedup();
    let more = all.len().saturating_sub(NAMED);
    all.truncate(NAMED);
    all.join(", ") + &if more > 0 { format!(" and {more} more") } else { String::new() }
}

/// Why cloth or hair stays still, and what its author can do.
fn stiffness(what: &str, why: &str, room: u64) -> (String, &'static str) {
    let hair = what.ends_with("hair");
    match why {
        "memory" => (
            format!("it does not fit in the {room} MiB of graphics memory that all live cloth and hair share"),
            match what {
                "cloth" => "Prepare the model with a lower coarseTriangles, or place fewer of it.",
                "fine cloth" => "Prepare the model with fewer triangles, or with threshold:8192 to keep the moving coarse mesh in view.",
                _ => "Give the hair fewer strands, or place fewer of it.",
            },
        ),
        "too many vertices" => (
            "one of its pieces has more than a million vertices".into(),
            if hair { "Give the hair fewer strands." } else { "Prepare the model with a lower coarseTriangles." },
        ),
        "too few triangles" => ("its pieces have fewer than 8 triangles".into(), "Prepare the model with a higher coarseTriangles."),
        "clusters" => ("the pieces of a clustered model stay stiff".into(), "Leave clustered out of the model's settings."),
        "blend shapes" => ("pieces with blend shapes stay stiff".into(), "Give the cloth a piece without blend shapes."),
        "first-person view" => ("models in a first-person view stay stiff".into(), "Move it with an animation clip there."),
        _ => ("the mesh has no surface that can bend".into(), "Look at the mesh with models.inspect."),
    }
}

/// Everything that a renderer's report shows to be below what was asked.
pub(crate) fn notices(report: &Value) -> Vec<Value> {
    let mut out = vec![];
    let mut say = |kind: &str, message: String, hint: &str| out.push(json!({"kind":kind,"message":message,"hint":hint}));
    let (pools, visuals) = (&report["memoryPools"], &report["geometry"]["visuals"]);
    let (cut, pool) = (&visuals["refinement"], &pools["geometry"]);
    let latest = &cut["latest"];

    // How much memory this card gives to models and maps.
    for (name, what, field) in [("geometry", "detail of models", "geometryPoolMiB"), ("textures", "maps of materials", "texturePoolMiB"), ("shadows", "shadow maps", "shadowPoolMiB")] {
        let (asked, limit) = (mib(&pools["asked"][name]), mib(&pools[name]["limit"]));
        if limit < asked {
            say("memory_cut", format!("The {what} may take {limit} of the {asked} MiB that they were meant to have, because other programs use the graphics card's memory."),
                &format!("Close other programs that use the graphics card. A game.budgets.rendering.{field} of {limit} shows what players with such a card see."));
        }
    }

    // Clusters.
    let scale = pool["errorScale"].as_f64().unwrap_or(1.);
    if scale > 1.01 {
        let times = format!("Clustered models draw {scale:.1} times coarser than asked");
        if cut["errorScaleCause"] == "output" {
            say("detail_cut", format!("{times}, to stay within the {} triangles that a frame may draw.", amount(count(&cut["outputLimit"]) / 3)),
                "Raise game.budgets.rendering.cutIndices, or the clustered.pixelError of the densest models.");
        } else {
            say("detail_cut", format!("{times}: the detail in view does not fit in the {} MiB of graphics memory kept for it.", mib(&pool["limit"])),
                "Raise game.budgets.rendering.geometryPoolMiB, or the clustered.pixelError of the densest models.");
        }
    }
    let waiting = cut["waiting"].as_array().map(Vec::as_slice).unwrap_or_default();
    if !waiting.is_empty() {
        let pages = waiting.iter().map(|m| count(&m["pages"])).sum::<u64>();
        let who = names(waiting.iter().map(|m| m["source"].as_str().unwrap_or_default()));
        say("detail_waiting", format!("{who} show a coarser shape while {} of their detail {} not loaded yet.", pages, if pages == 1 { "page is" } else { "pages are" }),
            "This passes once the pages arrive. If it stays, look for failed page requests, or see whether detail_cut appears too.");
    }
    let shed = count(&latest["shedDraws"]);
    if shed > 0 {
        say("placements_cut", format!("{} their coarsest shape: the frame's triangles ran out before their turn.", some(shed, "placement") + if shed == 1 { " draws" } else { " draw" }),
            "Raise game.budgets.rendering.cutIndices.");
    }
    let refused = visuals["clusterAdvice"]["models"].as_array().into_iter().flatten()
        .filter(|m| m["asked"] == true && m["clustered"] == false)
        .map(|m| (m["source"].as_str().unwrap_or_default(), m["reason"].as_str().unwrap_or_default()))
        .filter(|(_, why)| !matches!(*why, "unplaced" | "below cluster threshold"))
        .collect::<Vec<_>>();
    if !refused.is_empty() {
        let mut why = refused.iter().map(|r| r.1).collect::<Vec<_>>();
        why.sort_unstable();
        why.dedup();
        say("models_not_clustered", format!("{} asked for clusters and kept whole levels ({}).", names(refused.iter().map(|r| r.0)), why.join(", ")),
            "The warnings of build.create say what each of them needs.");
    }

    // Live cloth and hair.
    let sims = &visuals["presentationSim"];
    for (what, kind, whose) in [("cloth", "cloth_stiff", "The cloth"), ("hair", "hair_stiff", "The hair"),
        ("fine cloth", "cloth_detail_stiff", "Near the camera the cloth"), ("fine hair", "hair_detail_stiff", "Near the camera the hair")] {
        let stiff = sims["stiff"].as_array().into_iter().flatten().filter(|s| s["what"] == what).collect::<Vec<_>>();
        let mut reasons = stiff.iter().filter_map(|s| s["why"].as_str()).collect::<Vec<_>>();
        reasons.sort_unstable();
        reasons.dedup();
        let (mut message, mut hint) = (vec![], vec![]);
        for why in reasons {
            let who = names(stiff.iter().filter(|s| s["why"] == why).map(|s| s["model"].as_str().unwrap_or_default()));
            let (cause, remedy) = stiffness(what, why, mib(&sims["limit"]));
            message.push(format!("{whose} of {who} does not move: {cause}."));
            hint.push(remedy);
        }
        if !message.is_empty() {
            hint.dedup();
            say(kind, message.join(" "), &hint.join(" "));
        }
    }

    // Materials.
    let below = count(&pools["textures"]["belowWanted"]);
    if below > 0 {
        say("maps_cut", format!("{} on screen {} from smaller maps than {}: {} of {} MiB are in use.", some(below, "material"), if below == 1 { "draws" } else { "draw" },
                if below == 1 { "it asks for" } else { "they ask for" }, mib(&pools["textures"]["used"]), mib(&pools["textures"]["limit"])),
            "Raise game.budgets.rendering.texturePoolMiB, or use smaller maps. While a level loads this passes by itself.");
    }
    if let Some(why) = report["virtualTexture"]["reason"].as_str() {
        say("tiles_off", format!("Large maps draw at 512 texels. {why}"), "If it stays, use fewer extra outputs in the forward pass.");
    }

    // Lights and shadows.
    let clusters = &report["shading"]["lightClusters"];
    let missing = count(&clusters["omittedLightSlots"]).max(u64::from(count(&clusters["overflow"]) > 0));
    if missing > 0 {
        say("lamps_cut", format!("{} not light every place they reach: more than {} meet in one spot.", some(missing, "lamp") + " may", count(&clusters["cellLimit"])),
            "Give lamps a smaller radius, or spread them out.");
    }
    let local = &report["localShadows"];
    let total = count(&local["fallback"]);
    let waiting = count(&local["waitingForDepth"]).min(total);
    let fallback = total - waiting;
    if fallback > 0 {
        say("lamp_shadows_cut", format!("{} of {} of lamps {} no room in the {} texel atlas, and {} simpler shadow.", fallback, some(count(&local["requests"]), "shadow view"),
                if fallback == 1 { "has" } else { "have" }, count(&local["atlas"]), if fallback == 1 { "casts a" } else { "cast a" }),
            "Raise game.budgets.rendering.localShadowAtlas, or let fewer lamps cast shadows.");
    }
    if waiting > 0 {
        say("lamp_shadows_waiting", format!("{} {} a simpler shadow while waiting for map depth.", some(waiting, "lamp view"),
                if waiting == 1 { "uses" } else { "each use" }),
            "Allow time for the maps to update. If this persists, reduce the number of moving shadow lights.");
    }
    let decals = &report["shading"]["decals"];
    if count(&decals["overflow"]) > 0 {
        say("decals_cut", format!("Some decals are missing where more than {} overlap.", count(&decals["cellLimit"])), "Spread them out or use fewer, larger ones.");
    }
    // The compact profile traces boxes by design and has no rows.
    let traced = &report["shading"]["meshTracing"]["scene"];
    let (why, refused) = (traced["unavailable"].as_str().filter(|_| count(&traced["rowBudget"]) > 0), count(&traced["refusedTriangles"]));
    if why.is_some() || refused > 0 {
        let who = if why.is_some() { "the models" } else { "some models" };
        let why = why.map_or_else(|| format!("{} of their triangles have no room", amount(refused)), str::to_owned);
        say("rays_simplified", format!("Reflections and indirect light see boxes in place of {who}: {why}."), "Set traced to false on models that need not show in reflections.");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(report: &Value) -> Vec<String> {
        notices(report).iter().map(|n| n["kind"].as_str().unwrap().to_owned()).collect()
    }

    #[test]
    fn queued_shadow_views_do_not_ask_for_a_larger_atlas() {
        let mut report = json!({"localShadows":{"requests":303,"fallback":133,"waitingForDepth":133,"atlas":2048}});
        assert_eq!(kinds(&report), ["lamp_shadows_waiting"]);
        report["localShadows"]["waitingForDepth"] = json!(132);
        assert_eq!(kinds(&report), ["lamp_shadows_cut", "lamp_shadows_waiting"]);
        assert!(notices(&report)[0].to_string().contains("1 of 303"));
        report["localShadows"]["waitingForDepth"] = json!(0);
        assert_eq!(kinds(&report), ["lamp_shadows_cut"]);
    }

    #[test]
    fn a_picture_that_has_everything_says_nothing() {
        assert!(notices(&json!({})).is_empty());
        let full = json!({"memoryPools":{"asked":{"geometry":1 << 30},"geometry":{"limit":1 << 30,"errorScale":1.0},"textures":{"belowWanted":0}},
            "geometry":{"visuals":{"clusterAdvice":{"models":[{"source":"shed","asked":false,"clustered":false,"reason":"not requested"},{"source":"hut","asked":true,"clustered":true}]},"refinement":{"waiting":[],"latest":{"shedDraws":0}}}},
            "localShadows":{"requests":6,"fallback":0},"shading":{"lightClusters":{"overflow":0},"decals":{"overflow":0}}});
        assert!(kinds(&full).is_empty(), "{:?}", notices(&full));
    }

    #[test]
    fn each_loss_names_its_cause_and_its_remedy() {
        let mut report = json!({"memoryPools":{"asked":{"geometry":1u64 << 30},"geometry":{"limit":512u64 << 20,"errorScale":1.47},"textures":{"belowWanted":1,"used":3 << 20,"limit":4 << 20}},
            "geometry":{"visuals":{"clusterAdvice":{"models":[{"source":"capitol","asked":true,"clustered":false,"reason":"page budget"}]},
                "refinement":{"errorScaleCause":"pool","waiting":[{"source":"museum","pages":3}],"latest":{"shedDraws":2,"demand":9_000},"outputLimit":6_000}}},
            "localShadows":{"requests":40,"fallback":3,"atlas":4096}});
        assert_eq!(kinds(&report), ["memory_cut", "detail_cut", "detail_waiting", "placements_cut", "models_not_clustered", "maps_cut", "lamp_shadows_cut"]);
        let said = notices(&report);
        let text = |k: usize| said[k]["message"].as_str().unwrap();
        assert!(text(0).contains("512 of the 1024 MiB"), "{}", text(0));
        assert!(text(1).contains("1.5 times coarser") && text(1).contains("512 MiB"), "{}", text(1));
        assert!(text(2).starts_with("museum") && text(2).contains("3 of their detail pages"), "{}", text(2));
        assert!(text(4).contains("capitol") && text(4).contains("page budget"), "{}", text(4));
        assert!(said.iter().all(|n| n["hint"].as_str().is_some_and(|h| h.ends_with('.'))));
        report["geometry"]["visuals"]["refinement"]["errorScaleCause"] = json!("output");
        assert!(notices(&report)[1]["message"].as_str().unwrap().contains("within the 2000 triangles"));
    }

    #[test]
    fn stiff_cloth_and_hair_name_the_model_the_reason_and_the_remedy() {
        let stiff = |model: &str, what: &str, why: &str| json!({"model":model,"what":what,"why":why,"pieces":2});
        let report = json!({"geometry":{"visuals":{"presentationSim":{"limit":256u64 << 20,"stiff":[
            stiff("banner","cloth","clusters"), stiff("cape","cloth","memory"), stiff("tent","cloth","memory"), stiff("mane","fine hair","memory")]}}}});
        assert_eq!(kinds(&report), ["cloth_stiff", "hair_detail_stiff"]);
        let said = notices(&report);
        let (message, hint) = (said[0]["message"].as_str().unwrap(), said[0]["hint"].as_str().unwrap());
        assert!(message.starts_with("The cloth of banner does not move") && message.contains("cape, tent") && message.contains("256 MiB"), "{message}");
        assert!(hint.contains("clustered") && hint.contains("coarseTriangles"), "{hint}");
        assert!(said[1]["message"].as_str().unwrap().starts_with("Near the camera the hair of mane"), "{}", said[1]);
        // Each reason that the simulation reports has its own words.
        let other = stiffness("cloth", "no usable surface", 1).0;
        for why in ["memory", "too many vertices", "too few triangles", "clusters", "blend shapes", "first-person view"] {
            assert_ne!(stiffness("cloth", why, 1).0, other, "{why}");
        }
    }

    #[test]
    fn long_lists_stay_short() {
        assert_eq!(names(["a", "b", "c", "d", "e", "f"].into_iter()), "a, b, c, d and 2 more");
        assert_eq!(names(["a", ""].into_iter()), "a, a built-in shape");
        assert_eq!([9_999, 823_048, 2_894_491].map(amount), ["9999", "823 thousand", "2.9 million"]);
    }
}
