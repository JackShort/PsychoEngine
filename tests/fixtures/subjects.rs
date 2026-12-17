//! Portable integration witness. It observes movement but makes no decisions.
#![no_std]
#[path="sdk/mod.rs"]
mod sdk;
use sdk::*;

#[panic_handler]
fn panic(_: &core::panic::PanicInfo)->!{core::arch::wasm32::unreachable()}

const TRACK:u32=key("Track");

#[unsafe(no_mangle)]
pub extern "C" fn step(token:u32)->i32{
    let tick=frame().tick;
    let mut keys=[0;64];
    let mut start=0;
    let mut fail=false;
    loop {
        let count=members(TRACK,start,&mut keys);
        for &actor in &keys[..count]{
            let Some(p)=pose(actor) else{return 8};
            if token==PRE_PHYSICS{
                set(actor,TRACK,key("prior"),&p.translation);
            }else if token==POST_PHYSICS{
                let mut stop=0u32;
                if !get(actor,TRACK,key("stop"),&mut stop){return 9}
                fail|=stop!=0 && tick==stop;
                set(actor,TRACK,key("now"),&p.translation);
                set(actor,TRACK,key("tick"),&tick);
            }else{return 10}
        }
        start+=count;
        if count<keys.len(){break}
    }
    if token==POST_PHYSICS{publish(key("count"),&[tick,start as u32]);}
    if fail{27}else{0}
}
