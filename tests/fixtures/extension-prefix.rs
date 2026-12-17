//! Compare two complete array writes with the same logical result.
#![no_std]
#[path="sdk/mod.rs"]
mod psy;
#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! { core::arch::wasm32::unreachable() }

const UNIT:u32=psy::key("probe");
const CONTACTS:u32=psy::key("Contacts");

#[unsafe(no_mangle)]
pub extern "C" fn step(_:u32)->i32 {
    let tick=psy::frame().tick;
    let count=[0usize,18,2,1,0,336,12,32][(tick%8) as usize];
    let mut points=[[0.0_f32;3];336];
    for (i,point) in points[..count].iter_mut().enumerate(){
        *point=[tick as f32, i as f32, -((tick+i as u32) as f32)];
    }
    #[cfg(full)]
    psy::set(UNIT,CONTACTS,psy::key("points"),&points);
    #[cfg(not(full))]
    psy::set_prefix(UNIT,CONTACTS,psy::key("points"),psy::RANGE_VEC3,&points[..count]);
    // The read on the same invocation must see both the new end and cleared tail.
    let mut tail=[[0.0_f32;3];2];
    let start=count.saturating_sub(1).min(334);
    if !psy::get_range(UNIT,CONTACTS,psy::key("points"),psy::RANGE_VEC3,start,&mut tail) ||
        tail!=points[start..start+2] { return 1; }
    0
}
