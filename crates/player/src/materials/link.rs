//! Specialize material reads at shader construction. Compact and ordinary
//! scenes retain the two original sampled textures and no per-sample branch.
pub fn link(source: String, detail: bool) -> String {
    if !detail {
        return source;
    }
    source
        .replace(
            "/*OE_MATERIAL_DETAIL*/",
            include_str!("../shaders/material_detail.wgsl"),
        )
        .replace(
            "/*OE_DETAIL_COLOR*/",
            "if surfaces.layer[slot].x>512.{return detail_sample(slot,p,lod,0);}",
        )
        .replace(
            "/*OE_DETAIL_RESPONSE*/",
            "if surfaces.layer[slot].x>512.{return detail_sample(slot,p,lod,1);}",
        )
}
