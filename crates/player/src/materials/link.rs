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
            include_str!("../shaders/material_detail.wgsl"),
        )
        .replace(
            "/*OE_DETAIL_COLOR*/",
            "if surfaces.layer[slot].x>512.{return detail_color(slot,p,lod);}",
        )
}
