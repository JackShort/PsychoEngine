//! Independent test consumer using the simulation-v2 SDK and cooked pins.
#![no_std]
#[path = "sdk/mod.rs"]
mod psy;
use psy::*;

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    core::arch::wasm32::unreachable()
}
const SUBJECT:u32=key("pilot");
const MODEL:u32=key("guide");
const VISUAL:u32=key("Visual");
const CHILD:u32=key("Visual.parts.0.parts.0");

#[unsafe(no_mangle)]
pub extern "C" fn step(token:u32)->i32{
    let mut words=[0u32;8];
    let mut nodes=[0u32;2];
    let mut strict=0u32;
    if !get(SUBJECT,key("Binding"),key("mesh"),&mut words)
        ||!get(SUBJECT,key("Binding"),key("nodes"),&mut nodes)
        ||!get(SUBJECT,key("Binding"),key("strict"),&mut strict){return 10}
    let read=|id,part,asset,node|bone(id,part,asset,node,words);
    let locate=|node|read(SUBJECT,VISUAL,MODEL,node);
    if token==key("locate"){
        let Ok(row)=locate(nodes[1]) else{return 11};
        result(key("tick"),&row.tick);
        result(key("current"),&row.current);
        result(key("previous"),&row.previous);
        return 0;
    }
    if strict!=0{
        // An author can choose to fail atomically on a missing binding.
        return locate(u32::MAX).err().unwrap_or(12) as i32;
    }
    let tick=frame().tick;
    if tick==1{
        let mut stale=words;
        stale[7]^=1<<26;
        if bone(SUBJECT,VISUAL,MODEL,nodes[1],stale).err()!=Some(BONE_STALE) {return 13}
        if locate(u32::MAX).err()!=Some(BONE_NO_NODE){return 14}
        if read(key("absent"),VISUAL,MODEL,0).err()!=Some(BONE_MISSING){return 15}
        if read(key("cube"),VISUAL,MODEL,0).err()!=Some(BONE_UNAUTHORED){return 16}
        if read(key("other"),VISUAL,key("unit"),0).err()!=Some(BONE_UNBOUND){return 17}
        if read(SUBJECT,key("Visual.parts.77"),MODEL,0).err()!=Some(BONE_NO_PART){return 18}
        if read(SUBJECT,VISUAL,key("unit"),0).err()!=Some(BONE_STALE){return 19}
    }
    let Ok(wrist)=locate(nodes[0])else{return 20};
    let Ok(grip)=locate(nodes[1])else{return 21};
    let Ok(small)=read(key("nested"),CHILD,MODEL,nodes[1])else{return 22};
    if wrist.flags&BONE_JOINT==0||grip.flags&BONE_SOCKET==0||small.flags&BONE_SOCKET==0{return 23}
    let records=[wrist,grip,small];
    for r in &records{
        if r.tick!=tick||r.previous_tick+1!=tick||r.mesh_id!=words||
           (r.flags&BONE_PRE_PHYSICS!=0)!=(token==PRE_PHYSICS)||r.flags&BONE_VISIBLE==0{return 24}
    }
    let signal=if token==PRE_PHYSICS{key("incoming")}else{key("solved")};
    // The public SDK records contain no padding.
    let packets=unsafe{core::slice::from_raw_parts(
        records.as_ptr().cast::<u8>(),core::mem::size_of_val(&records))};
    publish_bytes(signal,packets);
    0
}
