fn hash32(x: u32) -> u32 {
    var n = (x ^ (x >> 16u)) * 0x7feb352du;
    n = (n ^ (n >> 15u)) * 0x846ca68bu;
    return n ^ (n >> 16u);
}

fn rand1(x: u32) -> f32 {
    return f32(hash32(x) >> 8u) * (1.0 / 16777216.0);
}

fn rand3(x: u32) -> vec3f {
    return vec3f(rand1(x), rand1(x + 3517u), rand1(x + 7231u));
}

fn unit(angle: f32) -> vec2f {
    return vec2f(cos(angle), sin(angle));
}
