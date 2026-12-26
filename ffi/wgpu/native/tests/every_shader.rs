//! Translates every finished shader of the renderer as wgpu does on Direct3D 12,
//! Vulkan and Metal, without a graphics card. A Mac so shows what only the
//! other two refuse, and a PC what only Metal does.
//!
//! wgpu checks a program when it is made and translates it only for a pipeline.
//! Some that it accepts it cannot write for one of the three, and its writer can
//! even end the thread over them.
//!
//! Only the Venom code knows how the files are joined. So a test of it,
//! packages/render/src/shader_files_tests.blood, writes the finished texts to
//! `target/shader-texts`, or to the folder in `PSYCHOENGINE_SHADER_TEXTS`: one
//! `.wgsl` file for each program, named after it and its switches.
//!
//! Not tested here: the shaders of plugins, which nobody writes to that folder yet,
//! and what the driver's own compiler does with a translation.
//!
//!     cargo test --locked --manifest-path ffi/wgpu/native/Cargo.toml --test every_shader
use naga::{
    ShaderStage,
    back::{PipelineConstants, hlsl, msl, pipeline_constants::process_overrides, spv},
    proc::{BoundsCheckPolicies, BoundsCheckPolicy},
    valid::{Capabilities, ModuleInfo, ValidationFlags, Validator},
};
use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    path::{Path, PathBuf},
};

type Written = Result<(), String>;

fn direct3d(model: hlsl::ShaderModel, module: &naga::Module, info: &ModuleInfo, stage: ShaderStage, entry: &str) -> Written {
    let options = hlsl::Options { shader_model: model, ..Default::default() };
    let pipeline = hlsl::PipelineOptions { entry_point: Some((stage, entry.into())), multisampled: false };
    let mut out = String::new();
    let made = hlsl::Writer::new(&mut out, &options, &pipeline).write(module, info, None).map_err(|e| e.to_string())?;
    made.entry_point_names.into_iter().try_for_each(|name| name.map(drop).map_err(|e| e.to_string()))
}

fn vulkan(version: (u8, u8), checks: BoundsCheckPolicy, module: &naga::Module, info: &ModuleInfo, stage: ShaderStage, entry: &str) -> Written {
    use spv::Capability as C;
    // What a card has with the features that `Context::open` asks for.
    let mut has = vec![C::Shader, C::Matrix, C::Sampled1D, C::Image1D, C::ImageQuery, C::DerivativeControl, C::StorageImageExtendedFormats, C::SampledCubeArray, C::SampleRateShading, C::Geometry, C::Float16];
    if version >= (1, 4) {
        has.push(C::RayQueryKHR);
    }
    let options = spv::Options {
        lang_version: version,
        flags: spv::WriterFlags::LABEL_VARYINGS | spv::WriterFlags::FORCE_POINT_SIZE,
        capabilities: Some(has.into_iter().collect()),
        bounds_check_policies: BoundsCheckPolicies { index: BoundsCheckPolicy::Restrict, buffer: checks, image_load: checks, binding_array: BoundsCheckPolicy::Unchecked },
        ..Default::default()
    };
    let pipeline = spv::PipelineOptions { shader_stage: stage, entry_point: entry.into() };
    spv::write_vec(module, info, &options, Some(&pipeline)).map(drop).map_err(|e| e.to_string())
}

fn metal(version: (u8, u8), module: &naga::Module, info: &ModuleInfo, stage: ShaderStage, entry: &str) -> Written {
    let checks = BoundsCheckPolicy::Restrict;
    let options = msl::Options {
        lang_version: version,
        bounds_check_policies: BoundsCheckPolicies { index: checks, buffer: checks, image_load: checks, binding_array: BoundsCheckPolicy::Unchecked },
        ..Default::default()
    };
    let pipeline = msl::PipelineOptions { entry_point: Some((stage, entry.into())), ..Default::default() };
    let (_, made) = msl::write_string(module, info, &options, &pipeline).map_err(|e| e.to_string())?;
    made.entry_point_names.into_iter().try_for_each(|name| name.map(drop).map_err(|e| e.to_string()))
}

/// The answer of a writer, also when it ends in a panic.
fn caught<T>(work: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    catch_unwind(AssertUnwindSafe(work)).unwrap_or_else(|why| {
        let text = why.downcast_ref::<String>().map(String::as_str).or_else(|| why.downcast_ref::<&str>().copied());
        Err(format!("the writer ends the thread: {}", text.unwrap_or("without a message")))
    })
}

/// How many translations worked, and a line for each that did not.
fn translate(name: &str, code: &str) -> (usize, Vec<String>) {
    use hlsl::ShaderModel as M;
    let module = match caught(|| naga::front::wgsl::parse_str(code).map_err(|e| e.emit_to_string(code))) {
        Ok(module) => module,
        Err(e) => return (0, vec![format!("{name}: {e}")]),
    };
    let info = match caught(|| Validator::new(ValidationFlags::all(), Capabilities::all()).validate(&module).map_err(|e| e.emit_to_string(code))) {
        Ok(info) => info,
        Err(e) => return (0, vec![format!("{name}: {e}")]),
    };
    let enabled = |what: &str| code.lines().any(|line| line.trim() == format!("enable {what};"));
    let (rays, half) = (enabled("wgpu_ray_query"), enabled("f16"));
    // The oldest version that has what the program needs, and what a new card takes.
    let models: &[M] = if rays { &[M::V6_5, M::V6_7] } else if half { &[M::V6_2, M::V6_7] } else { &[M::V5_1, M::V6_0, M::V6_7] };
    let spirv: &[(u8, u8)] = if rays { &[(1, 4), (1, 6)] } else { &[(1, 0), (1, 6)] };
    let msl: &[(u8, u8)] = if rays { &[(2, 4), (4, 0)] } else { &[(2, 1), (4, 0)] };

    let (mut good, mut bad) = (0, vec![]);
    if module.entry_points.is_empty() {
        bad.push(format!("{name}: no entry point"));
    }
    for entry in &module.entry_points {
        let (stage, entry) = (entry.stage, entry.name.as_str());
        // wgpu gives the constants of a pipeline their values first.
        let ready = caught(|| process_overrides(&module, &info, Some((stage, entry)), &PipelineConstants::default()).map_err(|e| e.to_string()));
        let (module, info) = match &ready {
            Ok((module, info)) => (module.as_ref(), info.as_ref()),
            Err(e) => {
                bad.push(format!("{name}, {entry}, constants: {e}"));
                continue;
            }
        };
        let mut note = |target: String, written: Written| match written {
            Ok(()) => good += 1,
            Err(e) => bad.push(format!("{name}, {entry}, {target}: {e}")),
        };
        for &model in models {
            note(format!("Direct3D 12 (shader model {model:?})"), caught(|| direct3d(model, module, info, stage, entry)));
        }
        for &version in spirv {
            // An old card needs the checks in the program, a new one makes them itself.
            let checks = if version < (1, 6) { BoundsCheckPolicy::Restrict } else { BoundsCheckPolicy::Unchecked };
            note(format!("Vulkan (SPIR-V {}.{})", version.0, version.1), caught(|| vulkan(version, checks, module, info, stage, entry)));
        }
        for &version in msl {
            note(format!("Metal ({}.{})", version.0, version.1), caught(|| metal(version, module, info, stage, entry)));
        }
    }
    (good, bad)
}

fn folder() -> PathBuf {
    // Cargo starts a test in the folder of its crate, and the Venom code runs at the root.
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(3).unwrap();
    root.join(std::env::var_os("PSYCHOENGINE_SHADER_TEXTS").unwrap_or("target/shader-texts".into()))
}

#[test]
fn every_shader_can_be_written_for_every_system() {
    let folder = folder();
    let mut files: Vec<_> = std::fs::read_dir(&folder).into_iter().flatten().flatten().map(|f| f.path()).filter(|p| p.extension().is_some_and(|e| e == "wgsl")).collect();
    files.sort();
    assert!(!files.is_empty(), "no shader in {}: let the Venom code write them first", folder.display());
    let (mut good, mut bad) = (0, vec![]);
    for path in &files {
        let code = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        let (worked, failed) = translate(&path.file_stem().unwrap().to_string_lossy(), &code);
        good += worked;
        bad.extend(failed);
    }
    println!("{} programs, {good} translations", files.len());
    assert!(bad.is_empty(), "{} failed:\n{}", bad.len(), bad.join("\n"));
}

/// The case that this test is there for: wgpu's checks pass, and only the writer
/// for Vulkan fails.
#[test]
fn a_program_that_only_vulkan_refuses_is_named() {
    let code = "struct Pair{a:f32,b:f32}
        fn add(to:ptr<function,f32>){*to+=1.;}
        @fragment fn good()->@location(0) vec4f{return vec4f(1.);}
        @fragment fn bad()->@location(0) vec4f{var pair=Pair(1.,2.);add(&pair.b);return vec4f(pair.b);}";
    let (good, bad) = translate("pair", code);
    assert_eq!((good, bad.len()), (12, 2), "{bad:#?}");
    assert!(bad.iter().all(|line| line.starts_with("pair, bad, Vulkan (SPIR-V ")), "{bad:#?}");
}

#[test]
fn a_program_that_is_no_program_is_named() {
    for (code, why) in [("fn f(){nonsense}", "pair: "), ("fn f()->u32{return 1;}", "no entry point"), ("@fragment fn f()->@location(0) vec4f{return 1.;}", "pair: ")] {
        let (good, bad) = translate("pair", code);
        assert!(good == 0 && bad.len() == 1 && bad[0].contains(why), "{bad:#?}");
    }
}
