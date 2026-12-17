//! Standalone integration tests for the register compiler. Naga is only
//! linked by this qualification binary. The cooker only needs serde_json.
#[path = "compiler.rs"]
pub mod compiler;
#[path = "runtime.rs"]
pub mod ir;
use ir::{Particle, Program};
use serde_json::{Value, json};
fn cooling() -> Value {
    json!({"id":"cool","version":1,"stage":"particleUpdate",
 "source":"function cool(p, inputs, dt) {\n  const heat = max(0, p.heat - inputs.coolingPerSecond * dt)\n  return { heat, tint: sampleGradient(inputs.palette, heat) }\n}",
 "attributes":{"heat":{"type":"number","initial":1,"slot":0,"min":0,"max":1}},
 "inputs":{"coolingPerSecond":0.5,"palette":{"type":"gradient",
     "keys":[[0,[0.1,0.0,0.01,1.0]],[0.5,[1,0.2,0.02,1]],[1,[3,1,0.1,1]]]}},
 "writes":["heat","tint"]})
}
fn validate_shader(source: &str) -> Result<(), String> {
    use naga::valid::*;
    let module = naga::front::wgsl::parse_str(source).map_err(|e| e.emit_to_string(source))?;
    let mut valid = Validator::new(ValidationFlags::all(), Capabilities::empty());
    valid
        .validate(&module)
        .map_err(|e| e.emit_to_string(source))?;
    Ok(())
}

#[test]
fn language_limits_stop_invalid_modules_before_activation(){
    let mut module=cooling();
    module["reasd"]=json!(["age"]);
    reject(&module,"unknown module field");
    let mut module=cooling();
    module["source"]=json!("a".repeat(8193));
    reject(&module,"8192");
    module["source"]=json!(format!("function cool(p,inputs,dt){{return {{heat:{}dt{}}}}}", "(".repeat(35),")".repeat(35)));
    reject(&module,"nesting exceeds");
    module["source"]=json!("a ".repeat(1025));
    reject(&module,"1024 tokens");
    module["source"]=json!(format!("function cool(p,inputs,dt){{return {{heat:{}dt}}}}","dt+".repeat(100)));
    reject(&module,"96 output registers");
    let mut module=cooling();
    module["inputs"]["wind"]=json!({"type":"field","size":[8,8,3],"values":[]});
    reject(&module,"exceeds 128 cells");
}
fn qualify(def: &Value) -> (Program, Value) {
    let result = compiler::compile(def).unwrap();
    let report = &result.1;
    let source = format!(
        "{}\n{}",
        report["wgslTypes"].as_str().unwrap(),
        report["wgsl"].as_str().unwrap()
    );
    validate_shader(&source).unwrap_or_else(|e| panic!("{e}\n{source}"));
    assert!(ir::validate(&result.0));
    result
}

#[test]
fn bound_spawn_has_checked_random_lanes(){
    let doc=json!({"id":"scatter","version":1,"stage":"particleSpawn",
        "source":"function scatter(p,inputs,dt){return {position:p.position+p.birthRandom.xyz,tint:p.birthRandom}}",
        "writes":["position","tint"]});
    let (program,report)=qualify(&doc);
    assert_eq!(report["stage"],"particleSpawn");
    assert!(report["wgsl"].as_str().unwrap().contains("birthRandom: vec4f"));
    let mut row=Particle::default();
    let values=[0.1,0.2,0.3,0.4];
    assert!(ir::evaluate_row(&program,&mut row,1./60.,4,&[],values));
    assert_eq!(row.tint,values);
    assert_eq!(row.position,[0.1,0.2,0.3]);
}

#[test]
fn bound_event_uses_checked_delivery_and_sibling_inputs(){
    let mut doc=json!({"id":"wave","version":1,"stage":"particleEvent",
        "source":"function wave(p,inputs,dt){const w=p.eventKind+p.eventIndex+p.eventCount+p.eventParent+p.eventTick+p.eventOrdinal;return {position:p.eventPosition+p.eventNormal, velocity:p.eventVelocity, tint:p.eventTint,rotation:w+p.birthRandom.x}}",
        "writes":["position","velocity","tint","rotation"]});
    let (program,report)=qualify(&doc);
    assert_eq!(report["stage"],"particleEvent");
    assert_eq!(report["attributes"],json!({}));
    assert!(report["wgsl"].as_str().unwrap().contains("eventData: array<vec4f,6>"));
    let mut p=Particle::default();
    let event=[[1.,2.,3.,0.],[0.,1.,0.,0.],[2.,-8.,4.,0.],
               [1.,0.6,0.2,1.],[1.,3.,4.,6.],[11.,2.,0.,0.]];
    assert!(!ir::evaluate_bound(&program,&mut p,1./60.,2,&[]));
    assert_eq!(p,Particle::default());
    assert!(ir::evaluate_input(&program,&mut p,1./60.,2,&[],[0.5;4],Some(&event)));
    assert_eq!(p.position,[1.,3.,3.]);
    assert_eq!(p.velocity,[2.,-8.,4.]);
    assert_eq!(p.tint,event[3]);
    assert_eq!(p.rotation,27.5);
    doc["stage"]=json!("particleSpawn");
    reject(&doc,"eventKind");
    doc["stage"]=json!("particleEvent");
    doc["attributes"]=json!({"eventNormal":{"type":"number","initial":0}});
    reject(&doc,"read-only event input");
}

#[test]
fn cool() {
    let (program, report) = qualify(&cooling());
    assert_eq!(report["reads"], json!(["heat"]));
    assert_eq!(report["writes"], json!(["heat", "tint"]));
    let mut particle = Particle {
        life: 3.,
        attrs: [1., 0., 0., 0.],
        ..Default::default()
    };
    let mut rows = vec![];
    for tick in 1..=180 {
        assert!(ir::evaluate(&program, &mut particle, 1. / 60.));
        let expected = (1. - tick as f32 / 120.).max(0.);
        assert!((particle.attrs[0] - expected).abs() < 0.00001);
        if [1, 30, 60, 90, 119, 120, 180].contains(&tick) {
            rows.push(json!({"tick":tick,"heat":particle.attrs[0],"tint":particle.tint}))
        }
    }
    assert_eq!(particle.attrs[0], 0.);
    if let Ok(file) = std::env::var("VFX_MODULE_RECORD") {
        std::fs::write(
            file,
            serde_json::to_string_pretty(
                &json!({"definition":cooling(),"report":report,"samples":rows}),
            )
            .unwrap(),
        )
        .unwrap();
    }
}

fn reject(def:&Value,pattern:&str){
 let error=compiler::compile(def).expect_err("invalid module accepted");
 assert!(error.contains(pattern),"wanted {pattern:?} in {error}");
}

#[test]
fn reject_malformed_sources_before_replacing_a_valid_program(){
 let mut def=cooling();
 let (program,report)=qualify(&def);
 let original=program;
 for(source,error)in [
    ("function cool(p,inputs,dt){\nfor(;;){} return {heat:0}}","source:2:1"),
    ("function cool(p,inputs,dt){const a=b; const b=a; return {heat:a}}","cycles"),
    ("function cool(p,inputs,dt){return {heat:eval(dt)}}","source:"),
    ("function cool(p,inputs,dt){return {heat:inputs.missing}}","inputs.missing"),
    ("function cool(p,inputs,dt){return {heat:sampleCurve(inputs.palette,1)}}","expected curve"),
    ("function cool(p,inputs,dt){return {heat:p.unknown}}","uninitialized attribute"),
    ("function cool(p,inputs,dt){return {heat:p.tint.rgb}}","expected number, received vec3"),
    ("function cool(p,inputs,dt){return {heat:dt, heat:0}}","duplicate write"),
    ("function cool(p,inputs,dt){return {velocity:p.velocity}}","undeclared"),
    ("function cool(p,inputs,dt){return {heat:dt}}","missing declared write"),
    ("function cool(p,inputs,dt){return {tint:vec4(1,2,3)}}","needs 4 lanes"),
    ("function cool(p,inputs,dt){return {heat:dt - true}}","operand types"),
    ("function cool(p,inputs,dt){return {heat:true ? 0 : false}}","operand types"),
    ("function cool(p,inputs,dt){return {heat:p.velocity.w}}","swizzle"),
    ("function cool(p,inputs,dt){\n /* unfinished","unterminated"),
 ]{
    def["source"]=json!(source);
    reject(&def,error)
 }

 let mut def=cooling();
 def["attributes"]["heat"].as_object_mut().unwrap().remove("initial");
 reject(&def,"uninitialized attribute");
 let mut broken=cooling();
 broken["wgsl"]=json!("bad bypass");
 reject(&broken,"separately validated");
 assert!(validate_shader(&format!("{}\n{}\nfn bad(){{let a:vec4f=7u;}}",report["wgslTypes"].as_str().unwrap(),report["wgsl"].as_str().unwrap())).is_err());
 assert_eq!(program,original);
 assert_eq!(program,compiler::compile(&cooling()).unwrap().0);
}
#[test]
fn curve_wrap_modes_dynamic_binding_and_vector_physics(){
 let mut def=json!({
  "id":"courier",
  "source":"function steer(p,inputs,dt) {\n const a=sampleCurve(inputs.light, p.age); const v=normalize(inputs.vector.xyz); const boost=p.id >= 4 && p.normalizedAge < 0.9; const velocity=boost ? p.velocity + v*(inputs.acceleration*dt) : vec3(0); return {velocity, tint:vec4(vec3(a),1), position:p.position + velocity*dt} }",
  "inputs":{"vector":[0,3,4],"acceleration":{"param":"power"},"light":{"type":"curve","keys":[[0,0],[1,1]],"wrap":"mirror"}},
  "writes":["velocity","position","tint"]
 });
 let params=json!({"power":{"default":5,"type":"number"}});
 let linked=compiler::bind(&def,&params).unwrap();
 let (program,_)=qualify(&linked);
 let mut p=Particle{age:1.25,life:2.,..Default::default()};
 assert!(ir::evaluate_bound(&program,&mut p,0.5,5,&[[10.,0.,0.,0.]]));
 assert_eq!(p.velocity,[0.,3.,4.]);
 assert_eq!(p.position,[0.,1.5,2.]);
 assert_eq!(p.tint,[0.75,0.75,0.75,1.]);

 def["inputs"]["light"]["wrap"]=json!("repeat");
 let (program,_)=qualify(&compiler::bind(&def,&params).unwrap());
 assert!(ir::evaluate(&program,&mut p,0.5));
 assert_eq!(p.tint,[0.25,0.25,0.25,1.]);
 assert_eq!(p.velocity,[0.;3]);
 assert!(compiler::bind(&def,&json!({})).is_err());
}
#[test]
fn field_texture_color_and_swizzle(){
 let mut def=json!({
   "id":"smoke.raster",
   "source":"function advect(p,inputs,dt){const wind=sampleField(inputs.wind,p.position); const dye=sampleTexture(inputs.image,p.position.xy); return { velocity:wind, tint:dye, cache:wind.xz }}",
   "attributes":{"cache":{"type":"vec2","initial":[0,0],"slot":2}},
   "writes":["velocity","tint","cache"],
   "inputs":{
      "image":{"type":"texture","size":[2,2],"values":["#000000","#ff0000","#00ff00","#0000ff"]},
      "wind":{"type":"field","size":[2,2,2],"values":[[0,0,0],[1,0,0],[0,1,0],[1,1,0],[0,0,1],[1,0,1],[0,1,1],[1,1,1]]}
   }
 });
 let (program,_)=qualify(&def);
 let mut p=Particle{position:[0.5,0.5,0.25],attrs:[3.,2.,1.,0.],..Default::default()};
 assert!(ir::evaluate(&program,&mut p,0.));
 assert_eq!(p.velocity,p.position);
 assert_eq!(p.tint,[0.25,0.25,0.25,1.]);
 assert_eq!(p.attrs,[3.,2.,0.5,0.25]);
 def["inputs"]["image"]["filter"]=json!("nearest");
 let (program,_)=qualify(&def);
 assert!(ir::evaluate(&program,&mut p,0.));
 assert_eq!(p.tint,[0.,0.,1.,1.]);
}

