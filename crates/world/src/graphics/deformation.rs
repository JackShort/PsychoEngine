//! Core streamed vertex deformation constants, descriptor types, and WGSL shader linker.
use serde::{Deserialize, Serialize};

pub const MAX_HISTORY_BYTES: u64 = 4 * 1024 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Space {
    World,
    Offset,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Sample {
    Frame,
    Tick,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Span {
    pub first: u32,
    pub count: u32,
}

/// Only compile the streamed vertex path in shaders that enable streamed vertex deformation.
pub fn link(src: String) -> String {
    src.replace(
        "/*OE_STREAM_FUNCTIONS*/",
        include_str!("../../../render/src/shaders/deformation.wgsl"),
    )
    .replace(
        "/*OE_STREAM_MORPH*/",
        r#"
            if (refs&0x80000000u)!=0u {row=model_deltas[oe_stream_head(refs)+3u]>>8u;}"#,
    )
    .replace(
        "/*OE_STREAM_VISUAL*/",
        r#"
            if (instance.refs.w&0x80000000u)!=0u {
                let h=oe_stream_head(instance.refs.w);
                o.p=oe_stream_pos(h,index,o.p,false);
                o.pos=f.clip*vec4f(o.p,1.);
                o.old=f.previous*vec4f(oe_stream_pos(h,index,(old*vec4f(shape.previous,1.)).xyz,true),1.);
                o.n=oe_stream_normal(h,index,o.n);
            }"#,
    )
    .replace(
        "/*OE_STREAM_DEPTH*/",
        r#"
            if (instance.refs.w&0x80000000u)!=0u {
                p=oe_stream_pos(oe_stream_head(instance.refs.w),index,p,false);
            }"#,
    )
    .replace(
        "/*OE_STREAM_NORMAL*/",
        r#"
            if (instance.refs.w&0x80000000u)!=0u {
                normal=oe_stream_normal(oe_stream_head(instance.refs.w),index,normal);
            }"#,
    )
    .replace(
        "/*OE_STREAM_CASTER*/",
        r#"
            if (instance.refs.w&0x80000000u)!=0u {
                let p=oe_stream_pos(oe_stream_head(instance.refs.w),index,(m*vec4f(shape.point,1.)).xyz,false);
                projected=light*vec4f(p,1.);
            }"#,
    )
}
