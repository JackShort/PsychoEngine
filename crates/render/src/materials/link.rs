//! Specialize material reads at shader construction. Compact and ordinary
//! scenes retain the two original sampled textures and no per-sample branch.
pub fn link(source: String, detail: bool) -> String {
    if !detail {
        return source;
    }
    // Read base color and surface response together. Opacity-only
    // passes retain the single lookup in surface_color.
    source
        .replace(
            "/*OE_DETAIL_PAIR*/",
            r#"if config.x>512.{
        let layer=i32(u32(config.z)>>8u)*2;
        if config.x==1024.{
            tex=textureSampleLevel(tile_1024,tile_sampler,p,layer,lod);
            nrm=textureSampleLevel(tile_1024,tile_sampler,p,layer+1,lod);
        }else{
            tex=textureSampleLevel(tile_2048,tile_sampler,p,layer,lod);
            nrm=textureSampleLevel(tile_2048,tile_sampler,p,layer+1,lod);
        }
    }else"#,
        )
        .replace(
            "/*OE_MATERIAL_DETAIL*/",
            world::wgsl!("../shaders/material_detail.wgsl"),
        )
        .replace(
            "/*OE_DETAIL_COLOR*/",
            "if surfaces.layer[slot].x>512.{return detail_color(slot,p,lod);}",
        )
}

/// Virtual layers read their tile cache in `baked`, `baked_grad` and
/// `surface_color`, so every material-reading entry point binds it alike.
/// Without virtual layers the source is returned unchanged.
pub fn link_virtual(source: String, tiles: bool) -> String {
    if !tiles {
        return source;
    }
    source
        .replace("/*OE_MATERIAL_VIRTUAL*/", world::wgsl!("../shaders/material_virtual.wgsl"))
        .replace("/*OE_VIRTUAL_COLOR*/", "if virtual_layer(slot){return virtual_color(slot,p,lod);}")
        .replace("/*OE_VIRTUAL_PAIR*/", "if virtual_layer(slot){return virtual_baked(slot,p,vec2f(span,0.),vec2f(0.,span));}")
        .replace("/*OE_VIRTUAL_GRAD*/", "if virtual_layer(slot){return virtual_baked(slot,p,ds,dt);}")
}

/// Render-to-texture cameras write into a 16-layer 2D array that forward
/// surfaces sample when `glow_slot` selects one of the camera slots. Without RTT the source
/// is returned unchanged, adding zero bindings to non-RTT scenes.
#[allow(dead_code)]
pub fn link_rtt(source: String, rtt: bool) -> String {
    if !rtt {
        return source;
    }
    source
        .replace(
            "/*OE_RTT_DECL*/",
            "@group(0) @binding(52) var rtt_targets:texture_2d_array<f32>;\n@group(0) @binding(53) var rtt_sampler:sampler;",
        )
        .replace(
            "/*OE_RTT_SAMPLE*/",
            r#"else if glow_slot<RTT_END{
            let rtt_idx=glow_slot-RTT_FIRST;
            direct=vec3f(0.);
            gi=vec3f(0.);
            if f.rtt.x!=rtt_idx+1u&&(f.rtt.y&(1u<<rtt_idx))!=0u{
                let rtt_uv=clamp(v.uv,vec2f(0.),vec2f(1.));
                let picture=textureSampleGrad(rtt_targets,rtt_sampler,rtt_uv,i32(rtt_idx),ds,dt);
                glow=v.dye.xyz*picture.rgb;
                // Bits 16 to 31 say whose picture was drawn since the last frame.
                // One that waits for its next turn is still until then.
                picture_change=select(0.,picture.a,(f.rtt.y&(65536u<<rtt_idx))!=0u);
            }
        }"#,
        )
}

#[allow(dead_code)]
const VERTEX: &str = "@vertex fn visual(@location(6) inst:u32,@builtin(vertex_index) corner:u32)->Varying{";
/// All 16 places between the stages are taken, so where a vertex lies in the
/// atlas travels beside the one that holds a single number.
#[allow(dead_code)]
const BLEND: &str = "@location(12) blend_v:f32,";
/// The forward shader with the read of baked light on opaque models. Only
/// the programs that `Demand::lit_vertex` starts have the bindings for it.
#[allow(dead_code)]
pub fn link_baked(source: String) -> String {
    debug_assert!(source.contains(VERTEX) && source.contains(BLEND));
    let entry = |name: &str, more: &str| VERTEX.replace("fn visual(", &format!("fn {name}(")) + &format!("var o=visual_vertex(inst,corner);{more}return o;}}\n");
    source
        .replace(VERTEX, &[entry("visual", ""), entry("visual_lit", "baked_vertex(&o,inst,model_vertex_number(corner));"), "fn visual_vertex(inst:u32,corner:u32)->Varying{".into()].concat())
        .replace("/*OE_BAKED_DECL*/", world::wgsl!("../shaders/baked.wgsl"))
        .replace(BLEND, "@location(12) blend_light:vec3f,")
        .replace(".blend_v", ".blend_light.x")
        .replace("/*OE_BAKED_READ*/", "baked_read(v);")
        .replace("/*OE_BAKED_MIRROR*/", "if textureNumLevels(local_radiance)>1u{return baked_mirror(index,ray,r);}")
        .replace("/*OE_BAKED_BOUNCE*/", "else if baked_here{\n           bounce=baked_towards(diffuse_n);\n           toward=baked_towards(gather_n);\n       }")
        .replace("/*OE_BAKED_ALONE*/", "&&!baked_here")
        // It knows its corners already, so no screen pass darkens them again.
        .replace("/*OE_BAKED_SHARE*/", "*select(1.,0.,baked_here)")
}

/// Injects custom programmable WGSL materials and `@group(0) @binding(16)`
/// `oe_mat_params` when the project defines at least one programmable
/// `MaterialAsset`. Returns `source` unchanged otherwise.
#[allow(dead_code)]
pub fn link_custom(source: String, project: Option<&world::Project>) -> String {
    match project {
        Some(p) if world::materials::has_programmable_materials(p) => {
            world::materials::apply_custom_materials(p, &source)
        }
        _ => source,
    }
}
