//! An accepted request may be retried with exactly the same typed payload.
//! Storing the whole normalized argument avoids lossy digest collisions.
use super::*;

pub type Signature = [u32; 20];

fn number_bits(k: u32) -> u32 {
    let value: f32 = arg(k);
    if value == 0. { 0 } else { value.to_bits() }
}
fn vector(k: u32) -> [u32; 3] {
    arg::<V>(k).map(|v| if v == 0. { 0 } else { v.to_bits() })
}

pub fn signature(method: u32) -> Signature {
    let mut words = [0; 20];
    if method == key("apply") {
        words[0] = number(key("group"));
        words[1] = number(key("bond"));
        words[2..5].copy_from_slice(&vector(key("point")));
        words[5..8].copy_from_slice(&vector(key("extent")));
        words[8] = number(key("world"));
        words[9] = number(key("shape"));
        words[10] = number_bits(key("falloff"));
        words[11] = number(key("material"));
        words[12] = number(key("mode"));
        words[13] = number_bits(key("amount"));
        words[14] = number(key("cause"));
        words[15] = number(key("delay"));
        words[16] = number(key("duration"));
    } else if method == key("detach") {
        words[0] = number(key("group"));
        words[1] = number(key("bond"));
        words[2] = number(key("cause"));
    } else if method == key("anchor") {
        words[0] = number(key("group"));
        words[1] = number(key("release"));
    } else if method == key("connect") {
        words[0] = number(key("bond"));
    } else if method == key("restore") {
        words[0] = number(key("group"));
    } else if method == key("impulse") {
        words[0] = number(key("group"));
        words[1..4].copy_from_slice(&vector(key("point")));
        words[4..7].copy_from_slice(&vector(key("vector")));
    } else if method == key("cue") {
        words[0..3].copy_from_slice(&vector(key("point")));
        words[3] = number(key("material"));
        words[4] = number(key("part"));
        words[5] = number(key("cause"));
        words[6] = number(key("water"));
    } else if method == key("retire") {
        words[0..3].copy_from_slice(&vector(key("point")));
        words[3..6].copy_from_slice(&vector(key("extent")));
        words[6] = number(key("material"));
        words[7] = number(key("shape"));
        words[8] = number(key("through"));
    } else if method == key("cancel") {
        words[0] = number(key("field"));
    }
    words
}
