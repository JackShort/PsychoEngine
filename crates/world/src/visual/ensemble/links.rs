use super::*;
pub const HUMAN_LINKS: [usize; 30] = [
    0, 0, 1, 2, 3, 4, 3, 6, 7, 8, 7, 3, 11, 12, 13, 12, 0, 16, 17, 18, 0, 20, 21, 22, 0, 0, 0, 0,
    0, 0,
];
pub const HORSE_LINKS: [usize; 32] = [
    0, 0, 1, 2, 3, 4, 5, 6, 3, 8, 9, 10, 11, 3, 13, 14, 15, 16, 0, 18, 19, 20, 21, 0, 23, 24, 25,
    26, 0, 28, 29, 30,
];
pub const JOINTS: usize = 16 + PALETTE;

pub const LEG: f32 = 0.425;
pub const HIP: f32 = 0.958;
pub const MOUNT: f32 = 1.213;
pub const SADDLE: Vec3 = Vec3::new(0., 0.49, -0.121);
