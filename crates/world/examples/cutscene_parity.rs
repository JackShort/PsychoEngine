//! The pictures and values of a cutscene in every tick, whose report must be
//! byte-identical on every target.
//!
//! Native: `cargo run --locked -p world --example cutscene_parity`
//! WebAssembly: `scripts/animation-parity.sh cutscene_parity` runs both and compares the reports.
#![recursion_limit = "256"]
use serde_json::{Value, json};
use world::cutscene::{Writes, programs, validate};
use world::sequence::aim::{Sight, matrix};
use world::{Lens, Project, Result, fingerprint};

fn project() -> Result<Project> {
    let entity = |id: &str, components: Value| json!({"id":id,"name":id,"components":components});
    let text = json!({
        "game":{"schema":1,"id":"parity","name":"Parity","scene":"set","seed":1,"tickLimit":3600,"rules":"main",
            "terrain":{},"environment":{},"play":{
                "params":{"glow":{"type":"number","default":0,"min":0,"max":1},"place":{"type":"vec3","default":[0,0,0]}},
                "sequences":{"all":{"version":1,"fps":[24000,1001],"sensorMm":24.9,"aspect":[21,9],"shots":[
                    {"id":"cubic","range":[0,50],"tracks":{
                        "eye":{"interpolation":"cubic","keys":[{"frame":0,"value":[0.1,2.3,7.7],"outTangent":[0.03,0,-0.1]},{"frame":50,"value":[4.3,1.1,2.9]}],
                            "additive":[{"keys":[{"frame":0,"value":[0,0,0]},{"frame":31,"value":[0.07,0.13,0]}],"weight":0.37}]},
                        "target":[0.3,1.7,0.1],"aperture":2.8,"shutter":172.8,"focalMm":{"keys":[{"frame":0,"value":21},{"frame":50,"value":83}]},"roll":0.13,
                        "sun":{"keys":[{"frame":0,"value":[0.1,0.7,0.2]},{"frame":50,"value":[0.9,0.3,-0.4]}]},"fog":0.73},
                     "params":{"glow":{"keys":[{"frame":0,"value":0.1},{"frame":49,"value":0.9}]}}},
                    {"id":"turn","range":[50,90],"camera":"side","tracks":{
                        "rotation":{"interpolation":"cubic","keys":[{"frame":50,"value":[0,0,0,1]},{"frame":90,"value":[0.1,0.7,0.1,0.7]}]}},
                     "params":{"place":{"keys":[{"frame":50,"value":[1,2,3]},{"frame":89,"value":[3.3,2.2,1.1]}]}},
                     "actors":{"lamp":{"clip":"wave","tracks":{
                        "rotation":{"keys":[{"frame":50,"value":[0,0,0,1]},{"frame":90,"value":[0.5,0.1,0.7,0.5]}]},
                        "translation":{"keys":[{"frame":50,"value":[0,0,0]},{"frame":90,"value":[7.1,0.3,-2.9]}]},"opacity":0.61}}}},
                    {"id":"ride","range":[90,130],"follow":"lamp","lookAt":"head","local":true,"dampingFrames":7,"focusOn":"head","focusFrom":"side",
                        "grade":{"stops":0.3},"lights":{
                            "key":{"follow":"lamp","lookAt":"head","local":true,"color":"#fe9a41","tracks":{"position":[0.9,1.3,-2.1],"target":[0.1,0.2,0.3],
                                "lumens":{"interpolation":"cubic","keys":[{"frame":90,"value":31},{"frame":130,"value":907}]},"outer":33.3}},
                            "fill":{"cameraRelative":true,"tracks":{"position":[-0.7,0.3,0.1],"lumens":77.7,"linearRgb":[0.3,0.7,0.9]}},
                            "dusk":{"source":"bulb","tracks":{"dimmer":{"keys":[{"frame":90,"value":0.9},{"frame":130,"value":0.1}]}}}},
                        "tracks":{"eye":[-0.7,1.9,4.3],"target":[0.1,0.2,0],"aperture":1.7,"clearance":0.4,"focusOffset":[0,0.05,0],
                            "focusMix":{"keys":[{"frame":90,"value":0},{"frame":120,"value":1}]},"grade.contrast":{"keys":[{"frame":90,"value":1},{"frame":130,"value":1.3}]}}},
                    // Over the top and down the other side, with both in the picture.
                    {"id":"over","range":[130,190],"stabilization":{"version":1,"mode":"transport"},
                        "framing":{"subjects":["crown","post"],"safe":[0.1,0.1,0.9,0.8],"maxOffset":[2,2,5],"lensMm":[17,70],"dampingFrames":5},
                        "tracks":{"eye":{"interpolation":"cubic","keys":[{"frame":130,"value":[0.3,5.1,7.3]},{"frame":160,"value":[0.1,9.3,0.02]},{"frame":190,"value":[-0.2,4.7,-6.1]}]},
                            "target":[0,0.7,0],"focalMm":41,"roll":0.21,"gain.music":{"keys":[{"frame":130,"value":1},{"frame":150,"value":0.23}]},"gain.master":1.7}},
                    {"id":"level","range":[190,210],"follow":"crown","lookAt":"post","stabilization":{"version":1,"mode":"worldUp","up":[0.2,1,0.1]},
                        "framing":{"subjects":["lamp","post"],"locks":["pedestal"]},"tracks":{"eye":[0.3,0.7,4.1],"fov":31}}
                ],"bindings":{"head":{"entity":"lamp","offset":[0.1,1.6,0.05]},"crown":{"entity":"lamp","socket":"top","offset":[0,0.1,0]},
                    "post":{"entity":"side","socket":"center","center":[0.1,-1.1,0.3],"size":[0.7,2.3,0.9]}}}}}},
        "scene":{"schema":1,"scene":"set","entities":[
            entity("camera", json!({"Transform":{"translation":[0,4,7]},"Camera":{"target":[0,0,0],"fov":45}})),
            entity("side", json!({"Transform":{"translation":[6.1,2.2,0.4]},"Camera":{"target":[0,1.3,0],"fov":37}})),
            entity("bulb", json!({"Light":{"color":"#ffffff","lumens":60,"radius":4}})),
            entity("lamp", json!({"Transform":{"translation":[1,0,0]},"Driver":{},"Visual":{"kind":"box","size":[0.6,1.7,0.5],"rotation":[0.1,0.2,0,0.97],"color":"#ffffff"}}))]},
        "scripts":{"main":"return {step(f){return {}}}"}
    });
    serde_json::from_value(text).map_err(|e| e.to_string())
}

fn report() -> Result<String> {
    let p = project()?;
    validate(&p)?;
    let programs = programs(&p);
    let program = &programs["all"];
    let specs = &p.game.play.as_ref().ok_or("no game")?.params;
    let own: Lens = serde_json::from_value(json!({"eye":[0,4,7],"target":[0,0,0],"fov":49})).map_err(|e| e.to_string())?;
    let mut lines = Vec::new();
    for speed in [0.37, 1., 2.9] {
        let mut ticks = 0;
        let mut seen = Vec::new();
        let mut trail = None;
        loop {
            let frame = program.frame(ticks, speed).min(program.end());
            let shift = [-192.5, 0.25, 64.125];
            // The lamp goes along a bow and turns, by numbers that every platform works out alike.
            let u = ticks as f32 / 200.;
            let lamp = |id: &str| (id == "lamp").then(|| matrix([1.1, 0.9, 1.3], [0.1, u, 0.05, 1.], [7.1 * u, u * u, -2.9 * u]));
            let see = Sight { pose: &lamp, bone: &|_, _| None, shift: shift.into(), ground: Some(p.game.terrain()), grade: Default::default(), trail: None };
            trail = program.trail(frame, trail.as_ref(), speed, &own, &see);
            let lens = program.lens(frame, &own, &Sight { trail: trail.as_ref(), ..see });
            let mut writes = Writes::default();
            program.write(program.shot(frame), frame, specs, shift, &mut writes);
            seen.push(json!([frame, lens.interpolated(&own, 0.31), lens, format!("{writes:?}")]));
            if ticks % 40 == 0 {
                lines.push(format!("speed {speed} tick {ticks} {}", fingerprint(&seen)));
            }
            if frame >= program.end() {
                break;
            }
            ticks += 1;
        }
        lines.push(format!("speed {speed} ends in tick {ticks} {}", fingerprint(&seen)));
    }
    Ok(lines.join("\n"))
}

static mut REPORT: Vec<u8> = Vec::new();

/// For a host with no standard output: build the report, return its length
/// and leave the bytes at `parity_report()`.
#[unsafe(no_mangle)]
pub extern "C" fn parity_run() -> usize {
    let text = report().unwrap_or_else(|e| format!("error {e}"));
    // SAFETY: the module is single threaded and this is its only writer.
    unsafe {
        let slot = &mut *(&raw mut REPORT);
        *slot = text.into_bytes();
        slot.len()
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn parity_report() -> *const u8 {
    // SAFETY: read after `parity_run` by the same single thread.
    unsafe { (*(&raw const REPORT)).as_ptr() }
}

fn main() -> Result<()> {
    println!("{}", report()?);
    Ok(())
}
