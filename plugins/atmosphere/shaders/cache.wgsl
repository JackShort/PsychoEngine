// A shape depends on local coordinates, independent of translation. Reuse
// density and lighting across motion, zero deformation, camera cuts and views.
fn shapeKey(i: u32) -> vec4f {
    let k = cloudOffset() + i * 6u;
    return vec4f(storm[k].yz, storm[k + 1u].w, storm[k + 5u].x);
}

fn shapeClock(i: u32) -> vec4f {
    let k = cloudOffset() + i * 6u;
    return vec4f(storm[k + 3u].xyz, storm[k + 3u].w * storm[3].z);
}

fn sameShape(i: u32) -> bool {
    let b = i * 5u;
    if (b + 4u >= arrayLength(&stormCache)) {
        return false;
    }
    let k = cloudOffset() + i * 6u;
    // Shape consumes XYZ extent. The density in W is a lighting-only edit.
    return all(stormCache[b + 2u].xyz == storm[k + 2u].xyz)
        && stormCache[b + 4u].x > 0.0
        && stormCache[b + 4u].y == storm[k + 3u].w
        && all(stormCache[b] == shapeKey(i))
        && all(stormCache[b + 1u] == shapeClock(i));
}

fn sameLight(i: u32) -> bool {
    let b = i * 5u;
    if (b + 4u >= arrayLength(&stormCache)) {
        return false;
    }
    let k = cloudOffset() + i * 6u;
    // The atlas stores optical attenuation along the primary direction.
    // Camera-local intensity in sun.w belongs to the view integral.
    return sameShape(i)
        && all(stormCache[b + 2u] == storm[k + 2u])
        && all(stormCache[b + 3u].xyz == f.sun.xyz);
}
