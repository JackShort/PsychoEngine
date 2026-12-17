use super::*;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    Frame,
    Seed,
    Members,
    Get,
    GetRange,
    GetBatch,
    Set,
    SetPrefix,
    Pose,
    Bone,
    JointRead,
    JointWrite,
    Body,
    Mass,
    SetMass,
    MassFrame,
    SetMassFrame,
    Bodies,
    Mesh,
    Contacts,
    Apply,
    Surface,
    Weather,
    Cast,
    Param,
    Result,
    Publish,
    Channel,
    Config,
    PreviousConfig,
    SoundCursor,
    Navigation,
    Move,
    Movement,
}
pub const IMPORTS: &[(&str, &str, &str, Op)] = &[
    ("psy_v2.config", "config.read", "out:bytes,capacity", Op::Config),
    ("psy_v2.previous_config", "config.read", "out:bytes,capacity", Op::PreviousConfig),
    ("psy_v2.frame", "time.tick", "out:Frame", Op::Frame),
    ("psy_v2.seed", "world.seed", "", Op::Seed),
    ("psy_v2.navigation", "navigation.read", "in:NavQuery,out:rows,capacity,start", Op::Navigation),
    ("psy_v2.move", "controller.write", "in:Move,count", Op::Move),
    ("psy_v2.movement", "controller.read", "in:keys,out:Movement,count,out:Hit,hitCapacity", Op::Movement),
    (
        "psy_v2.members",
        "components.read",
        "component,out:keys,capacity,start",
        Op::Members,
    ),
    (
        "psy_v2.get",
        "components.read",
        "entity,component,field,out:words,words",
        Op::Get,
    ),
    (
        "psy_v2.get_range",
        "components.read",
        "entity,component,field,out:elements,kind8_start12_count12",
        Op::GetRange,
    ),
    (
        "psy_v2.get_batch",
        "components.read",
        "in:ReadRequest,count",
        Op::GetBatch,
    ),
    (
        "psy_v2.set",
        "components.write",
        "entity,component,field,in:words,words",
        Op::Set,
    ),
    (
        "psy_v2.set_prefix",
        "components.write",
        "entity,component,field,in:words,kind8_zero12_count12",
        Op::SetPrefix,
    ),
    ("psy_v2.pose", "transform.read", "entity,out:Pose", Op::Pose),
    ("psy_v2.bone", "animation.read", "entity,part,asset,node,inout:BonePose", Op::Bone),
    ("psy_v2.joint_read", "animation.read", "entity,part,asset,node,inout:JointRead", Op::JointRead),
    ("psy_v2.joint_write", "animation.write", "entity,part,asset,node,in:JointWrite", Op::JointWrite),
    ("psy_v2.body", "body.read", "entity,out:Body", Op::Body),
    ("psy_v2.mass", "body.read", "entity,out:MassProperties", Op::Mass),
    ("psy_v2.set_mass", "body.mass", "entity,in:MassProperties", Op::SetMass),
    ("psy_v2.mass_frame", "body.read", "entity,out:MassFrame", Op::MassFrame),
    ("psy_v2.set_mass_frame", "body.mass", "entity,in:MassFrame", Op::SetMassFrame),
    (
        "psy_v2.bodies",
        "body.scan",
        "out:keys,capacity,start,layerMask",
        Op::Bodies,
    ),
    (
        "psy_v2.mesh",
        "body.mesh",
        "entity,kind,out:triples,capacity,start",
        Op::Mesh,
    ),
    (
        "psy_v2.contacts",
        "contacts.read",
        "entityOrZero,out:Contact,capacity,start",
        Op::Contacts,
    ),
    (
        "psy_v2.apply",
        "body.actuate",
        "entity,action,in:Action",
        Op::Apply,
    ),
    (
        "psy_v2.surface",
        "terrain.sample",
        "in:xz,out:Surface,count",
        Op::Surface,
    ),
    (
        "psy_v2.weather",
        "weather.sample",
        "in:xyz,out:Weather,count",
        Op::Weather,
    ),
    (
        "psy_v2.cast",
        "scene.query",
        "in:Query,out:Hit,capacity",
        Op::Cast,
    ),
    (
        "psy_v2.param",
        "method.read",
        "field,out:words,words",
        Op::Param,
    ),
    (
        "psy_v2.result",
        "method.write",
        "field,in:words,words",
        Op::Result,
    ),
    (
        "psy_v2.publish",
        "channel.write",
        "channel,in:bytes,length",
        Op::Publish,
    ),
    (
        "psy_v2.channel",
        "channel.read",
        "channel,out:bytes,capacity",
        Op::Channel,
    ),
    (
        "psy_v2.sound_cursor",
        "audio.read",
        "instance,out:SoundCursor",
        Op::SoundCursor,
    ),
];

pub(super) fn validate(plugin: &Plugin) -> Result<()> {
    let m = &plugin.manifest;
    if m.abi != ABI || m.profile != PROFILE {
        return Err("expected abi 2 profile simulation-v2".into());
    }
    validation::version(m)?;
    let empty = Simulation::default();
    let spec = m.simulation.as_ref().unwrap_or(&empty);
    let hooks = !spec.systems.is_empty() || !spec.methods.is_empty();
    let lim = &m.limits;
    if lim.fuel > MAX_FUEL
        || lim.memory_pages > MAX_PAGES
        || lim.host_calls > MAX_CALLS
        || lim.outputs > MAX_OUTPUTS
        || (hooks && (lim.fuel == 0 || lim.memory_pages == 0))
    {
        return Err("simulation limits exceed 4000000 fuel, 64 pages, 16384 host calls or 4096 outputs. Hooks require fuel and private memory".into());
    }
    if hooks && plugin.wasm.is_empty() {
        return Err("simulation systems and methods require WebAssembly code".into());
    }
    if m.imports.contains("psy_v2.joint_write") && !spec.systems.contains(&Phase::Animation) {
        return Err("joint_write requires an animation hook".into());
    }
    if m.imports.contains("psy_v2.move") && !spec.systems.contains(&Phase::PrePhysics) {
        return Err("move requires a prePhysics hook".into());
    }
    if m.imports.contains("psy_v2.movement") && !spec.systems.contains(&Phase::PostPhysics) {
        return Err("movement requires a postPhysics hook".into());
    }
    if m.imports.contains("psy_v2.previous_config") && spec.on_input_change.is_none() {
        return Err("previous_config requires a declared onInputChange command".into());
    }
    if let Some(hook) = &spec.on_input_change {
        let method = spec.methods.get(hook).ok_or("onInputChange needs a declared method")?;
        if method.mode != Mode::Command || !method.params.is_empty()
            || !method.results.get("status").is_some_and(|f| f.kind == Kind::U32 && f.count.is_none())
            || !m.imports.contains("psy_v2.config")
            || method.results.values().map(Field::words).sum::<usize>() > 64
        {
            return Err("onInputChange needs psy_v2.config and a parameterless command returning status:u32 and at most 64 result words".into());
        }
    }
    for (phase, cap) in &spec.system_fuel {
        if !spec.systems.contains(phase) || !(1..=lim.fuel).contains(cap) {
            return Err(format!("systemFuel.{phase:?} must target a declared hook and be within 1..=limits.fuel ({})",lim.fuel))
        }
    }
    for (name, method) in &spec.methods {
        if method.fuel.is_some_and(|cap| !(1..=lim.fuel).contains(&cap)) {
            return Err(format!("methods.{name}.fuel must be within 1..=limits.fuel ({})",lim.fuel))
        }
    }
    if !hooks && (!m.imports.is_empty() || !plugin.wasm.is_empty() || spec.state_bytes != 0) {
        return Err("GPU or data-only plugin has no system or method to execute guest code".into());
    }
    if spec.state_bytes > MAX_STATE
        || u64::from(spec.state_bytes) > 65536 * u64::from(lim.memory_pages)
    {
        return Err("persistent stateBytes must fit guest memory and the 512 KiB state cap".into());
    }
    if spec.components.len() > 64 || spec.methods.len() > 64 || spec.channels.len() > 32 {
        return Err("at most 64 component types, 64 methods and 32 channels per extension".into());
    }
    let mut required = Set::<String>::new();
    for import in &m.imports {
        let (_, cap, _, _) = IMPORTS
            .iter()
            .find(|(name, _, _, _)| *name == import)
            .ok_or_else(|| format!("unsupported import {import}"))?;
        if !m.capabilities.contains(*cap) {
            return Err(format!("undeclared capability {cap} required by {import}"));
        }
        if !plugin.grants.contains(*cap) {
            return Err(format!("capability denied: {cap} required by {import}"));
        }
        required.insert(cap.to_string());
    }
    let mut channel_limits = Map::<String, u32>::new();
    for (name, ch) in &spec.channels {
        if !(1..=MAX_CHANNEL).contains(&ch.max_bytes) {
            return Err(format!("channel {name}: maxBytes must be 1–1048576"));
        }
        channel_limits.insert(name.clone(), ch.max_bytes);
    }
    let providers = providers::Providers::resolved(spec)?;
    providers.validate(plugin, spec, &mut required)?;
    if let Some(stream)=&spec.lights {
        stream.validate(spec,m,&providers)?;
        required.insert(lights::GRANT.into());
    }
    if let Some(source) = &providers.atmosphere {
        use crate::climate::field;
        if source.version != field::VERSION
            || !channel_limits
                .get(&source.channel)
                .is_some_and(|n| *n >= (field::HEADER + field::CELL) as u32)
        {
            return Err("simulation.atmosphere requires version 1 and a declared channel of at least 80 bytes".into());
        }
        if !m.imports.contains("psy_v2.publish") || !m.capabilities.contains(field::GRANT) {
            return Err("atmosphere provider requires psy_v2.publish and atmosphere.write".into());
        }
        required.insert(field::GRANT.into());
    }
    if let Some(library) = &m.dsp {
        if !m.capabilities.contains(crate::audio::DSP_GRANT) {
            return Err("manifest.dsp requires audio.dsp".into());
        }
        required.insert(crate::audio::DSP_GRANT.into());
        crate::audio::validate_library(library)?;
    }
    if let Some(graph) = &m.gpu {
        for cap in &m.capabilities {
            if crate::extension_gpu::CAPABILITIES.contains(&cap.as_str()) {
                required.insert(cap.clone());
            }
        }
        crate::extension_gpu::validate(graph, &m.capabilities, &plugin.grants, &channel_limits)?;
        // Binding a project product is a config read even when the package
        // has no CPU guest. Graph validation checks the explicit grant.
        if graph.resources.values().any(|r| matches!(
            r, crate::extension_gpu::Resource::Buffer { product: Some(_), .. }
        )) {
            required.insert("config.read".into());
        }
    }
    for cap in &m.capabilities {
        if !plugin.grants.contains(cap) {
            return Err(format!("capability denied: {cap}"));
        }
    }
    if required != m.capabilities || required != plugin.grants {
        return Err("unused or unsupported simulation capabilities or project grants".into());
    }
    if !hooks && spec.components.is_empty() && m.gpu.is_none() && m.dsp.is_none() {
        return Err(
            "expected simulation systems, methods, custom components, a GPU graph or a DSP library".into(),
        );
    }
    Ok(())
}
