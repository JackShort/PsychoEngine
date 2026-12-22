//! Headless GPU material baker rendering programmable `MaterialAsset` and
//! `MaterialInstance` shaders into tileable `Rgba8Unorm` texture maps
//! (`color_alpha`, `normal_orm`, `emission_ao`).

#[cfg(not(target_arch = "wasm32"))]
use std::collections::BTreeMap;
#[cfg(not(target_arch = "wasm32"))]
use wgpu as w;
#[cfg(not(target_arch = "wasm32"))]
use world::materials::{
    MAX_MATERIAL_PARAMS_VEC4, bake_shader_wgsl, layout_params, pack_instance_params, resolve,
};

/// Input RGBA8 albedo+alpha and normal+roughness+metallic surface textures
/// supplied to [`bake_material_with_device`].
#[derive(Clone, Debug)]
pub struct GpuBakeInputSurface {
    pub width: u32,
    pub height: u32,
    pub color: Vec<u8>,
    pub response: Vec<u8>,
}

/// Tightly packed RGBA8 output maps produced by [`bake_material_with_device`].
#[derive(Clone, Debug)]
pub struct GpuBakedTextures {
    pub edge: u32,
    /// RGBA8: gamma-2 RGB + alpha (`@location(0)`).
    pub color_alpha: Vec<u8>,
    /// RGBA8: `0.5 + 0.5 * nt.xy`, roughness, metallic (`@location(1)`).
    pub normal_orm: Vec<u8>,
    /// RGBA8: clamped emission RGB + AO (`@location(2)`).
    pub emission_ao: Vec<u8>,
}

#[cfg(not(target_arch = "wasm32"))]
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct OeBakeUniform {
    tile_scale: f32,
    seconds: f32,
    wetness: f32,
    param_base: u32,
    base_color: [f32; 4],
    pbr: [f32; 4],
}

#[cfg(not(target_arch = "wasm32"))]
fn resample_rgba8(src: &[u8], src_w: u32, src_h: u32, dst_w: u32, dst_h: u32) -> Vec<u8> {
    if src_w == dst_w && src_h == dst_h {
        return src.to_vec();
    }
    let mut out = vec![0u8; (dst_w as usize) * (dst_h as usize) * 4];
    for y in 0..dst_h {
        let sy = ((u64::from(y) * u64::from(src_h)) / u64::from(dst_h)).min(u64::from(src_h - 1)) as u32;
        for x in 0..dst_w {
            let sx = ((u64::from(x) * u64::from(src_w)) / u64::from(dst_w)).min(u64::from(src_w - 1)) as u32;
            let si = ((sy * src_w + sx) * 4) as usize;
            let di = ((y * dst_w + x) * 4) as usize;
            out[di..di + 4].copy_from_slice(&src[si..si + 4]);
        }
    }
    out
}

#[cfg(not(target_arch = "wasm32"))]
fn downsample_box_rgba8(src: &[u8], w: u32, h: u32) -> (u32, u32, Vec<u8>) {
    let nw = (w / 2).max(1);
    let nh = (h / 2).max(1);
    let mut out = vec![0u8; (nw as usize) * (nh as usize) * 4];
    for y in 0..nh {
        let sy0 = (y * 2).min(h - 1);
        let sy1 = (y * 2 + 1).min(h - 1);
        for x in 0..nw {
            let sx0 = (x * 2).min(w - 1);
            let sx1 = (x * 2 + 1).min(w - 1);
            let i00 = ((sy0 * w + sx0) * 4) as usize;
            let i10 = ((sy0 * w + sx1) * 4) as usize;
            let i01 = ((sy1 * w + sx0) * 4) as usize;
            let i11 = ((sy1 * w + sx1) * 4) as usize;
            let di = ((y * nw + x) * 4) as usize;
            for c in 0..4 {
                let sum = u32::from(src[i00 + c])
                    + u32::from(src[i10 + c])
                    + u32::from(src[i01 + c])
                    + u32::from(src[i11 + c]);
                out[di + c] = ((sum + 2) / 4) as u8;
            }
        }
    }
    (nw, nh, out)
}

#[cfg(not(target_arch = "wasm32"))]
fn upload_array_layer_mips(
    queue: &w::Queue,
    texture: &w::Texture,
    layer: u32,
    mut width: u32,
    mut height: u32,
    mip_count: u32,
    mut pixels: Vec<u8>,
) {
    for mip in 0..mip_count {
        queue.write_texture(
            w::TexelCopyTextureInfo {
                texture,
                mip_level: mip,
                origin: w::Origin3d { x: 0, y: 0, z: layer },
                aspect: w::TextureAspect::All,
            },
            &pixels,
            w::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width * 4),
                rows_per_image: Some(height),
            },
            w::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        if mip + 1 < mip_count {
            let (nw, nh, next) = downsample_box_rgba8(&pixels, width, height);
            width = nw;
            height = nh;
            pixels = next;
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn read_staging_rgba8(
    device: &w::Device,
    buffer: &w::Buffer,
    edge: u32,
    row_bytes: u32,
) -> Result<Vec<u8>, String> {
    use std::sync::{Arc, Mutex};
    use std::task::Poll;

    let slice = buffer.slice(..);
    let done = Arc::new(Mutex::new(None));
    let slot = done.clone();
    slice.map_async(w::MapMode::Read, move |r| {
        *slot.lock().unwrap() = Some(r);
    });
    crate::render::native::wait(
        Some(device),
        std::future::poll_fn(|_| match done.lock().unwrap().take() {
            Some(r) => Poll::Ready(r),
            None => Poll::Pending,
        }),
    )
    .map_err(|e| format!("GPU bake readback map failed: {e}"))?;

    let mapped = slice
        .get_mapped_range()
        .map_err(|e| format!("GPU bake readback range failed: {e}"))?;
    let row_len = (edge * 4) as usize;
    let stride = row_bytes as usize;
    let mut out = Vec::with_capacity(row_len * edge as usize);
    for y in 0..edge as usize {
        out.extend_from_slice(&mapped[y * stride..y * stride + row_len]);
    }
    drop(mapped);
    buffer.unmap();
    Ok(out)
}

/// Bakes a `MaterialAsset` or `MaterialInstance` on `device`/`queue` into three
/// tightly packed `edge × edge` `Rgba8Unorm` texture maps (`color_alpha`,
/// `normal_orm`, `emission_ao`) using `world::materials::bake_shader_wgsl`.
#[cfg(not(target_arch = "wasm32"))]
#[allow(clippy::too_many_arguments)]
pub fn bake_material_with_device(
    device: &w::Device,
    queue: &w::Queue,
    project: &world::Project,
    target_id: &str,
    surfaces: &BTreeMap<String, GpuBakeInputSurface>,
    edge: u32,
    time: f32,
    wetness: f32,
    tile_scale: f32,
) -> Result<GpuBakedTextures, String> {
    if edge == 0 || edge > device.limits().max_texture_dimension_2d {
        return Err(format!(
            "bake edge {edge} must be in 1..={}",
            device.limits().max_texture_dimension_2d
        ));
    }
    let resolved = resolve(project, target_id)
        .ok_or_else(|| format!("unknown material {target_id:?}"))?;
    let wgsl = bake_shader_wgsl(project, target_id)?;

    // Validate input surfaces and assign deterministic 2D-array layer slots.
    let mut surface_slots: BTreeMap<&str, u32> = BTreeMap::new();
    let mut arr_w = 1u32;
    let mut arr_h = 1u32;
    for (idx, (id, surf)) in surfaces.iter().enumerate() {
        let expected = (surf.width as usize)
            .checked_mul(surf.height as usize)
            .and_then(|n| n.checked_mul(4))
            .ok_or_else(|| format!("surface {id:?} dimensions overflow"))?;
        if surf.width == 0 || surf.height == 0 || surf.color.len() != expected || surf.response.len() != expected {
            return Err(format!(
                "surface {id:?} expects {}x{} RGBA8 color & response buffers",
                surf.width, surf.height
            ));
        }
        arr_w = arr_w.max(surf.width);
        arr_h = arr_h.max(surf.height);
        surface_slots.insert(id.as_str(), idx as u32);
    }

    let layer_count = (surfaces.len() as u32).max(1);
    if layer_count > device.limits().max_texture_array_layers {
        return Err(format!(
            "bake input needs {layer_count} array layers, device supports {}",
            device.limits().max_texture_array_layers
        ));
    }
    let mip_count = arr_w.max(arr_h).ilog2() + 1;

    let make_input_array = |label: &str| {
        device.create_texture(&w::TextureDescriptor {
            label: Some(label),
            size: w::Extent3d {
                width: arr_w,
                height: arr_h,
                depth_or_array_layers: layer_count,
            },
            mip_level_count: mip_count,
            sample_count: 1,
            dimension: w::TextureDimension::D2,
            format: w::TextureFormat::Rgba8Unorm,
            usage: w::TextureUsages::TEXTURE_BINDING | w::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: Some(w::TextureViewDimension::D2Array),
        })
    };
    let bake_rgb = make_input_array("material bake input rgb");
    let bake_orm = make_input_array("material bake input orm");

    if surfaces.is_empty() {
        upload_array_layer_mips(queue, &bake_rgb, 0, 1, 1, 1, vec![255, 255, 255, 255]);
        upload_array_layer_mips(queue, &bake_orm, 0, 1, 1, 1, vec![128, 128, 128, 0]);
    } else {
        for (layer, surf) in surfaces.values().enumerate() {
            let rgb = resample_rgba8(&surf.color, surf.width, surf.height, arr_w, arr_h);
            let orm = resample_rgba8(&surf.response, surf.width, surf.height, arr_w, arr_h);
            upload_array_layer_mips(queue, &bake_rgb, layer as u32, arr_w, arr_h, mip_count, rgb);
            upload_array_layer_mips(queue, &bake_orm, layer as u32, arr_w, arr_h, mip_count, orm);
        }
    }

    let bake_rgb_view = bake_rgb.create_view(&w::TextureViewDescriptor {
        dimension: Some(w::TextureViewDimension::D2Array),
        ..Default::default()
    });
    let bake_orm_view = bake_orm.create_view(&w::TextureViewDescriptor {
        dimension: Some(w::TextureViewDimension::D2Array),
        ..Default::default()
    });
    let bake_sampler = device.create_sampler(&w::SamplerDescriptor {
        label: Some("material bake sampler"),
        address_mode_u: w::AddressMode::Repeat,
        address_mode_v: w::AddressMode::Repeat,
        address_mode_w: w::AddressMode::Repeat,
        mag_filter: w::FilterMode::Linear,
        min_filter: w::FilterMode::Linear,
        mipmap_filter: w::MipmapFilterMode::Linear,
        ..Default::default()
    });

    let base_surface_slot = resolved
        .base_surface
        .and_then(|s| surface_slots.get(s).copied())
        .map(|slot| slot as f32)
        .unwrap_or(-1.0);
    let base_rgb = resolved
        .color
        .and_then(|hex| world::visual::parse_hex_color(hex).ok())
        .unwrap_or([1.0, 1.0, 1.0]);
    let default_rough = if base_surface_slot >= 0.0 { 1.0 } else { 0.55 };
    let default_metal = if base_surface_slot >= 0.0 { 1.0 } else { 0.0 };
    let bake_uniform = OeBakeUniform {
        tile_scale: tile_scale.max(1e-4),
        seconds: time,
        wetness: wetness.clamp(0.0, 1.0),
        param_base: 0,
        base_color: [base_rgb[0], base_rgb[1], base_rgb[2], 1.0],
        pbr: [
            resolved.roughness.unwrap_or(default_rough),
            resolved.metallic.unwrap_or(default_metal),
            resolved.opacity.unwrap_or(1.0),
            base_surface_slot,
        ],
    };

    let layout = layout_params(&resolved.master.params);
    let unbound = (surfaces.len() as u32).max(crate::materials::custom::UNBOUND_SURFACE_SLOT);
    let packed = pack_instance_params(&layout, &resolved.params, |surf_id| {
        surface_slots.get(surf_id).copied().unwrap_or(unbound)
    });
    let mut param_table = vec![[0.0_f32; 4]; MAX_MATERIAL_PARAMS_VEC4];
    let copy_len = packed.len().min(MAX_MATERIAL_PARAMS_VEC4);
    param_table[..copy_len].copy_from_slice(&packed[..copy_len]);

    let bake_layers: [u32; 4] = [surfaces.len() as u32, 0, 0, 0];

    let bake_buf = crate::gpu::upload(
        device,
        "material bake uniform",
        w::BufferUsages::UNIFORM,
        std::slice::from_ref(&bake_uniform),
    );
    let params_buf = crate::gpu::upload(
        device,
        "material bake param table",
        w::BufferUsages::UNIFORM,
        &param_table,
    );
    let layers_buf = crate::gpu::upload(
        device,
        "material bake layer count",
        w::BufferUsages::UNIFORM,
        std::slice::from_ref(&bake_layers),
    );

    // Explicit bind group layout ensures materials with zero parameters (which
    // do not statically reference `oe_mat_params`) still bind identically.
    let bgl = device.create_bind_group_layout(&w::BindGroupLayoutDescriptor {
        label: Some("material bake layout"),
        entries: &[
            w::BindGroupLayoutEntry {
                binding: 0,
                visibility: w::ShaderStages::FRAGMENT,
                ty: w::BindingType::Buffer {
                    ty: w::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            w::BindGroupLayoutEntry {
                binding: 1,
                visibility: w::ShaderStages::FRAGMENT,
                ty: w::BindingType::Buffer {
                    ty: w::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            w::BindGroupLayoutEntry {
                binding: 2,
                visibility: w::ShaderStages::FRAGMENT,
                ty: w::BindingType::Texture {
                    sample_type: w::TextureSampleType::Float { filterable: true },
                    view_dimension: w::TextureViewDimension::D2Array,
                    multisampled: false,
                },
                count: None,
            },
            w::BindGroupLayoutEntry {
                binding: 3,
                visibility: w::ShaderStages::FRAGMENT,
                ty: w::BindingType::Texture {
                    sample_type: w::TextureSampleType::Float { filterable: true },
                    view_dimension: w::TextureViewDimension::D2Array,
                    multisampled: false,
                },
                count: None,
            },
            w::BindGroupLayoutEntry {
                binding: 4,
                visibility: w::ShaderStages::FRAGMENT,
                ty: w::BindingType::Sampler(w::SamplerBindingType::Filtering),
                count: None,
            },
            w::BindGroupLayoutEntry {
                binding: 5,
                visibility: w::ShaderStages::FRAGMENT,
                ty: w::BindingType::Buffer {
                    ty: w::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
        ],
    });
    let pipeline_layout = device.create_pipeline_layout(&w::PipelineLayoutDescriptor {
        label: Some("material bake pipeline layout"),
        bind_group_layouts: &[Some(&bgl)],
        immediate_size: 0,
    });
    let bg = device.create_bind_group(&w::BindGroupDescriptor {
        label: Some("material bake bind group"),
        layout: &bgl,
        entries: &[
            crate::gpu::buf(0, &bake_buf),
            crate::gpu::buf(1, &params_buf),
            crate::gpu::tex(2, &bake_rgb_view),
            crate::gpu::tex(3, &bake_orm_view),
            crate::gpu::sample(4, &bake_sampler),
            crate::gpu::buf(5, &layers_buf),
        ],
    });

    let module = device.create_shader_module(w::ShaderModuleDescriptor {
        label: Some("material bake shader"),
        source: w::ShaderSource::Wgsl(wgsl.into()),
    });
    let targets = [
        Some(w::ColorTargetState {
            format: w::TextureFormat::Rgba8Unorm,
            blend: None,
            write_mask: w::ColorWrites::ALL,
        }),
        Some(w::ColorTargetState {
            format: w::TextureFormat::Rgba8Unorm,
            blend: None,
            write_mask: w::ColorWrites::ALL,
        }),
        Some(w::ColorTargetState {
            format: w::TextureFormat::Rgba8Unorm,
            blend: None,
            write_mask: w::ColorWrites::ALL,
        }),
    ];
    let pipeline = device.create_render_pipeline(&w::RenderPipelineDescriptor {
        label: Some("material bake pipeline"),
        layout: Some(&pipeline_layout),
        vertex: w::VertexState {
            module: &module,
            entry_point: Some("vs_bake"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: w::PrimitiveState {
            topology: w::PrimitiveTopology::TriangleList,
            cull_mode: None,
            ..Default::default()
        },
        depth_stencil: None,
        multisample: Default::default(),
        fragment: Some(w::FragmentState {
            module: &module,
            entry_point: Some("fs_bake"),
            compilation_options: Default::default(),
            targets: &targets,
        }),
        multiview_mask: None,
        cache: None,
    });

    let make_rt = |label: &str| {
        device.create_texture(&w::TextureDescriptor {
            label: Some(label),
            size: w::Extent3d {
                width: edge,
                height: edge,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: w::TextureDimension::D2,
            format: w::TextureFormat::Rgba8Unorm,
            usage: w::TextureUsages::RENDER_ATTACHMENT | w::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: None,
        })
    };
    let rt_color = make_rt("material bake color_alpha");
    let rt_normal = make_rt("material bake normal_orm");
    let rt_emission = make_rt("material bake emission_ao");
    let view_color = rt_color.create_view(&Default::default());
    let view_normal = rt_normal.create_view(&Default::default());
    let view_emission = rt_emission.create_view(&Default::default());

    let row_bytes = (edge * 4).next_multiple_of(w::COPY_BYTES_PER_ROW_ALIGNMENT);
    let staging_bytes = (row_bytes as usize) * (edge as usize);
    let stg_color = crate::gpu::empty(
        device,
        "bake staging color",
        w::BufferUsages::COPY_DST | w::BufferUsages::MAP_READ,
        staging_bytes,
    );
    let stg_normal = crate::gpu::empty(
        device,
        "bake staging normal",
        w::BufferUsages::COPY_DST | w::BufferUsages::MAP_READ,
        staging_bytes,
    );
    let stg_emission = crate::gpu::empty(
        device,
        "bake staging emission",
        w::BufferUsages::COPY_DST | w::BufferUsages::MAP_READ,
        staging_bytes,
    );

    let mut enc = device.create_command_encoder(&w::CommandEncoderDescriptor {
        label: Some("material bake"),
    });
    {
        let clear = |view| {
            Some(w::RenderPassColorAttachment {
                view,
                depth_slice: None,
                resolve_target: None,
                ops: w::Operations {
                    load: w::LoadOp::Clear(w::Color::TRANSPARENT),
                    store: w::StoreOp::Store,
                },
            })
        };
        let mut pass = enc.begin_render_pass(&w::RenderPassDescriptor {
            label: Some("material bake pass"),
            color_attachments: &[clear(&view_color), clear(&view_normal), clear(&view_emission)],
            depth_stencil_attachment: None,
            ..Default::default()
        });
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &bg, &[]);
        pass.draw(0..3, 0..1);
    }

    let copy_rt = |enc: &mut w::CommandEncoder, tex: &w::Texture, dst: &w::Buffer| {
        enc.copy_texture_to_buffer(
            w::TexelCopyTextureInfo {
                texture: tex,
                mip_level: 0,
                origin: w::Origin3d::ZERO,
                aspect: w::TextureAspect::All,
            },
            w::TexelCopyBufferInfo {
                buffer: dst,
                layout: w::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row_bytes),
                    rows_per_image: Some(edge),
                },
            },
            w::Extent3d {
                width: edge,
                height: edge,
                depth_or_array_layers: 1,
            },
        );
    };
    copy_rt(&mut enc, &rt_color, &stg_color);
    copy_rt(&mut enc, &rt_normal, &stg_normal);
    copy_rt(&mut enc, &rt_emission, &stg_emission);
    queue.submit([enc.finish()]);

    let color_alpha = read_staging_rgba8(device, &stg_color, edge, row_bytes)?;
    let normal_orm = read_staging_rgba8(device, &stg_normal, edge, row_bytes)?;
    let emission_ao = read_staging_rgba8(device, &stg_emission, edge, row_bytes)?;

    Ok(GpuBakedTextures {
        edge,
        color_alpha,
        normal_orm,
        emission_ao,
    })
}
