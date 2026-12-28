//! The shaders and `pack::Head` must read the same vertices from the same words.
use super::*;
use wgpu as w;

const PROBE: &str = "
@group(0) @binding(0) var<storage, read> ask: array<u32>;
@group(0) @binding(1) var<storage, read_write> told: array<array<vec4f, 7>>;
@compute @workgroup_size(64) fn probe(@builtin(global_invocation_id) id: vec3u) {
  if id.x >= arrayLength(&ask) { return; }
  let index = ask[id.x];
  let v = model_vertex(index);
  // Bits: shadow, skinned, wind, slab/stream, custom vertex hook. The two
  // spare lanes of the UV row report the first failing mode and attribute.
  var failure = vec2f(0.);
  for (var mode = 0u; mode < 32u; mode++) {
      let shadow = (mode & 1u) != 0u;
      let skin = (mode & 2u) != 0u;
      let wind = (mode & 4u) != 0u;
      let slab = (mode & 8u) != 0u;
      let hook = (mode & 16u) != 0u;
      let refs = vec4u(0u, select(0x80000000u, 1u, skin), select(0u, 1u << 18u, wind), select(255u, 256u, slab));
      let p = projected_vertex(index, refs, mode, shadow);
      if any(p.pos != v.pos) { failure = vec2f(f32(mode), 1.); break; }
      if skin && (any(p.joints != v.joints) || any(p.weights != v.weights)) { failure = vec2f(f32(mode), 2.); break; }
      if (slab || wind || hook) && any(p.norm != v.norm) { failure = vec2f(f32(mode), 3.); break; }
      if (shadow || hook) && (any(p.uv != v.uv) || any(p.color != v.color)) { failure = vec2f(f32(mode), 4.); break; }
  }
  told[id.x] = array(vec4f(v.pos, f32(model_vertex_number(ask[id.x]))), v.norm, v.color, vec4f(v.joints), vec4f(v.uv, failure), v.weights, v.tangent);
}";

fn vertices() -> Vec<ModelVertex> {
    let mut dice = art::Dice::new(9);
    let mut some = |least: f32, most: f32| dice.f(least, most);
    // Groups with wide, single, narrow, exactly 32-bit and no joint channels.
    (0..4600)
        .map(|k| {
            let normal = Vec3::new(some(-1., 1.), some(-1., 1.), some(-1., 1.)).normalize_or(Vec3::Y);
            let mut v = ModelVertex::new(Vec3::new(some(-40., 40.), some(0., 9.), some(-0.1, 0.1)), normal, Vec2::new(some(-3., 7.), some(0., 1.)));
            v.color = std::array::from_fn(|_| some(0., 255.) as u8);
            if k < 1024 {
                v.joints = std::array::from_fn(|_| some(0., 900.) as u16);
                let a = some(0., 200.) as u8;
                v.weights = [a, 255 - a, 0, 0];
            } else if k < 2048 {
                v.joints = [(k % 300) as u16, 0, 0, 0];
                v.weights = [255, 0, 0, 0];
            } else if k < 3072 {
                v.joints = [(k % 8) as u16, (k % 32) as u16, (k % 7) as u16, 1];
                let a = (k % 100) as u8;
                let b = (k % 90) as u8;
                v.weights = [a, b, 245 - a - b, 10];
            } else if k < 4096 {
                v.joints = [(k % 256) as u16; 4];
                v.weights = [64, 64, 64, 63];
            }
            if k % 3 > 0 {
                let t = normal.any_orthonormal_vector() * 127.;
                v.tangent = [t.x as i8, t.y as i8, t.z as i8, if k % 2 == 0 { 127 } else { -127 }];
            }
            v
        })
        .collect()
}

/// The groups lie behind `offset` blocks of the buffer.
fn compare(offset: usize) {
    let words = pack::vertices(&vertices());
    let bytes = ((offset * pack::BLOCK + words.len()) * 4) as u64;
    card_turn::take();
    let instance = w::Instance::new(w::InstanceDescriptor::new_without_display_handle_from_env());
    let Ok(adapter) = pool::tests::block(instance.request_adapter(&w::RequestAdapterOptions::default())) else { return };
    let most = adapter.limits();
    if most.max_storage_buffer_binding_size < bytes || most.max_buffer_size < bytes {
        return;
    }
    let base = w::Limits::default();
    let limits = w::Limits {
        max_storage_buffer_binding_size: base.max_storage_buffer_binding_size.max(bytes),
        max_buffer_size: base.max_buffer_size.max(bytes),
        ..base
    };
    let Ok((d, q)) = pool::tests::block(crate::broken_off::request_device(&adapter, &w::DeviceDescriptor { required_limits: limits, ..Default::default() })) else { return };
    let data = empty(&d, "groups", B::STORAGE | B::COPY_DST, bytes as usize);
    q.write_buffer(&data, (offset * pack::BLOCK * 4) as u64, bytemuck::cast_slice(&words));
    let heads = pack::heads(&words).collect::<Vec<_>>();
    let starts = pack::starts(&words);
    let ask = heads.iter().zip(&starts).flat_map(|(h, at)| (0..h.count as u32).map(move |k| (offset as u32 + at) << pack::LOCAL_BITS | k)).collect::<Vec<_>>();
    let asked = crate::gpu::upload(&d, "ask", B::STORAGE, &ask);
    let told = empty(&d, "told", B::STORAGE | B::COPY_SRC, ask.len() * 7 * 16);
    let module = d.create_shader_module(w::ShaderModuleDescriptor {
        label: Some("packed vertices"),
        source: w::ShaderSource::Wgsl(crate::gpu::shader_source::link(PROBE, false).into()),
    });
    let pipeline = crate::gpu::cs(&d, &module, "probe");
    let group = crate::gpu::group(&d, &pipeline, &[crate::gpu::buf(0, &asked), crate::gpu::buf(1, &told), crate::gpu::buf(60, &data)]);
    let mut e = d.create_command_encoder(&Default::default());
    crate::gpu::dispatch(&mut e, "probe", &pipeline, &group, ask.len().div_ceil(64) as u32, 1, None);
    q.submit([e.finish()]);
    let read = pool::tests::read(&d, &q, &told).into_iter().map(f32::from_bits).collect::<Vec<_>>();
    let mut rows = read.chunks_exact(28);
    for h in &heads {
        let mut vertices = vec![];
        h.unpack(&mut vertices);
        for (k, v) in vertices.iter().enumerate() {
            let r = rows.next().unwrap();
            assert_eq!((&r[..3], r[3]), (&v.pos[..], (h.first + k as u32) as f32), "vertex {k}");
            assert_eq!(&r[16..18], &v.uv);
            assert_eq!(&r[18..20], &[0., 0.], "projected vertex {k}, [mode, attribute]");
            assert_eq!(&r[12..16], &v.joints.map(f32::from));
            let near = |got: &[f32], want: [f32; 4], slack: f32| assert!(got.iter().zip(want).all(|(a, b)| (a - b).abs() <= slack), "vertex {k}: {got:?} {want:?}");
            near(&r[4..8], v.normal.map(|n| f32::from(n) / 127.), 1e-5);
            near(&r[8..12], v.color.map(|c| f32::from(c) / 255.), 1e-5);
            near(&r[20..24], v.weights.map(|c| f32::from(c) / 255.), 1e-5);
            near(&r[24..28], v.tangent.map(|c| f32::from(c) / 127.), 0.005);
        }
    }
    assert!(rows.next().is_none());
}

#[test]
fn shaders_read_the_vertices_that_were_packed() {
    compare(0);
}

#[test]
fn groups_behind_512_mib_read_the_same() {
    compare((1 << 21) + 3);
}
