//! Shared flat records. The host never dereferences guest addresses.
#![allow(dead_code)]
macro_rules! record {
    ($name:ident {$($field:ident:$ty:ty),* $(,)?})=>{
        #[derive(Debug,Default,Copy,Clone,bytemuck::Pod,bytemuck::Zeroable)]
        #[repr(C)]
        pub struct $name {$(pub $field:$ty),*}
    }
}
include!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../sdk/simulation/types.rs"
));
