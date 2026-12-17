// Display program ABI 1. The cooker checks and packs register operations.
// Execute at most once per committed tick. No reads from a prior GPU result.
fn quotient(a:vec4f, b:vec4f) -> vec4f {
    let valid = abs(b) >= vec4f(1e-12);
    return select(vec4f(0.), a / select(vec4f(1.), b, valid), valid);
}
fn truth(b:vec4<bool>) -> vec4f {
    return select(vec4f(0.), vec4f(1.), b);
}
fn readParticle(p:OEParticle, last:vec4f, field:u32) -> vec4f {
    switch field {
        case 0u: {return vec4f(1./60.);}
        case 1u: {return vec4f(p.positionAge.w);}
        case 2u: {return vec4f(p.velocityLife.w);}
        case 3u: {return vec4f(clamp(p.positionAge.w / p.velocityLife.w, 0., 1.));}
        case 4u: {return vec4f(f32(bitcast<u32>(p.data.w) & 0xffffffu));}
        case 5u: {return p.positionAge;}
        case 6u: {return last;}
        case 7u: {return p.velocityLife;}
        case 8u: {return vec4f(p.data.x);}
        case 9u: {return vec4f(last.w);}
        default: {return p.color;}
    }
}
fn runOp(offset:u32, p:OEParticle, last:vec4f, instance:u32, sampled:vec4f,
         a:vec4f, b:vec4f, c:vec4f, d:vec4f) -> vec4f {
    let arg = code[offset + 1u];
    switch code[offset] {
        case 1u: {
            return bitcast<vec4f>(vec4u(code[offset+4u], code[offset+5u],
                                        code[offset+6u], code[offset+7u]));
        }
        case 2u: {
            if (arg == 16u) { return sampled; }
            return readParticle(p, last, arg);
        }
        case 3u: {return a;} // the header routes the original register to its destination
        case 4u: {return controls[instance + 1u + arg];}
        case 5u: {
            return vec4f(a[arg & 3u],a[(arg >> 2u) & 3u],a[(arg >> 4u) & 3u],a[(arg >> 6u) & 3u]);
        }
        case 6u: {return vec4f(a.x, b.x, c.x, d.x);}
        case 7u: {return vec4f(a.x);}
        case 8u: {return a+b;}
        case 9u: {return a-b;}
        case 10u: {return a*b;}
        case 11u: {return quotient(a,b);}
        case 12u: {return min(a,b);}
        case 13u: {return max(a,b);}
        case 14u: {return a+(b-a)*c;}
        case 15u: {return min(max(a,b),c);}
        case 16u: {return -a;}
        case 17u: {return abs(a);}
        case 18u: {return saturate(a);}
        case 19u: {return sqrt(max(a,vec4f(0.)));}
        case 20u: {return floor(a);}
        case 21u: {return fract(a);}
        case 22u: {return ceil(a);}
        case 23u: {return sign(a);}
        case 24u: {return sin(a);}
        case 25u: {return cos(a);}
        case 26u: {return vec4f(dot(a,b));}
        case 27u: {return vec4f(length(a));}
        case 28u: {return quotient(a, vec4f(length(a)));}
        case 29u: {return vec4f(cross(a.xyz,b.xyz),0.);}
        case 30u: {return truth(a < b);}
        case 31u: {return truth(a > b);}
        case 32u: {return truth(a == b);}
        case 33u: {return truth(a <= b);}
        case 34u: {return truth(a >= b);}
        case 35u: {return truth(a != b);}
        case 36u: {return truth(a == vec4f(0.));}
        case 37u: {return truth((a != vec4f(0.)) & (b != vec4f(0.)));}
        case 38u: {return truth((a != vec4f(0.)) | (b != vec4f(0.)));}
        case 39u: {return select(c,b,a.x!=0.);}
        case 44u: {return truth(b >= a);}
        case 45u: {
            let t=saturate(quotient(c-a,b-a));
            return t*t*(3.-2.*t);
        }
        default: {return vec4f(0.);}
    }
}

// Per-particle display
fn sampleGrid(head:u32, position:vec3f) -> vec4f {
    let anchor = fieldTiles[head];
    let d = position - anchor.xyz;
    let span = fieldTiles[head+1u].xy;
    let p = select(select(d.xy,d.xz,anchor.w==1.),d.yz,anchor.w==2.);
    let uv = saturate(p/span)*7.;
    let low = vec2u(uv);
    let high = min(low+vec2u(1u), vec2u(7u));
    let t = uv-vec2f(low);
    let first = head+2u+low.y*8u;
    let last = head+2u+high.y*8u;
    let a = mix(fieldTiles[first+low.x],fieldTiles[first+high.x],t.x);
    let b = mix(fieldTiles[last+low.x],fieldTiles[last+high.x],t.x);
    return mix(a,b,t.y);
}

@compute @workgroup_size(64)
fn cs_main(@builtin(global_invocation_id) gid:vec3u) {
    let i = gid.x;
    if (i >= oe_params.x) { return; }
    let base = i * 4u;
    var payload = rows[base+3u];
    let flags = bitcast<u32>(payload.z);
    if (((flags >> 12u) & 15u) == 5u && tiles[4u] == 0u) {
        payload.z = bitcast<f32>(flags | (1u << 29u));
    }
    let p = OEParticle(rows[base], rows[base+1u], rows[base+2u], payload);
    dots[i] = p;
    let last = prior[i];
    previousDisplay[i] = last;
    let emitter = (flags >> 16u) & 255u;
    if (p.velocityLife.w <= 0. || emitter >= oe_params.y) { return; }
    let header = 200u * emitter;
    let count = code[header];
    if (count == 0u || count > 24u) { return; }
    let instance = 17u * ((flags >> 24u) & 15u);
    let quality = controls[instance];
    if (quality.x != 0. || quality.y == 0.) { return; }
    let slot = code[header+6u];
    var sampled = vec4f(0.);
    if (slot != 0u) {
        if (slot > 4u) { return; }
        let head = 66u*(16u*(slot-1u)+instance/17u);
        if (fieldTiles[head+1u].w <= 0.) { return; }
        sampled = sampleGrid(head,p.positionAge.xyz);
    }
    var reg:array<vec4f,24>;
    // oe:repeat 24 j
    if (j < count) {
        let offset = header + 8u + 8u*j;
        let ids = code[offset+2u];
        let v = runOp(offset, p, last, instance, sampled, reg[ids & 31u], reg[(ids >> 8u) & 31u],
                      reg[(ids >> 16u) & 31u], reg[(ids >> 24u) & 31u]);
        // Dot and length require zeros outside the declared vector width.
        let value = select(vec4f(0.), v, vec4u(0u,1u,2u,3u) < vec4u(code[offset+3u]));
        if (!all(abs(value) <= vec4f(1e30))) { return; }
        reg[j] = value;
    }
    // oe:end
    var out = p;
    var previous = last;
    let pos = code[header+1u];
    let speed = code[header+2u];
    let size = code[header+3u];
    let angle = code[header+4u];
    let tint = code[header+5u];
    if (pos != 0u) {
        let xyz = clamp(reg[pos-1u].xyz,vec3f(-1e7),vec3f(1e7));
        out.positionAge = vec4f(xyz,p.positionAge.w);
        previous = vec4f(last.xyz+(xyz-p.positionAge.xyz),last.w);
    }
    if (speed != 0u) {
        out.velocityLife = vec4f(clamp(reg[speed-1u].xyz,vec3f(-1e6),vec3f(1e6)),p.velocityLife.w);
    }
    if (size != 0u) { out.data.x = clamp(reg[size-1u].x,0.,1e6); }
    if (angle != 0u) { previous.w = clamp(reg[angle-1u].x,-1e7,1e7); }
    if (tint != 0u) { out.color = clamp(reg[tint-1u],vec4f(0.),vec4f(vec3f(65504.),p.color.a)); }
    previousDisplay[i] = previous;
    dots[i] = out;
}
