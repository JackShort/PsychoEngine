#include "device.hpp"
#include <cmath>
using namespace pe;

namespace {

// Pass 1: High-quality 4x4 Lanczos-2 edge-preserving upscaler with anti-ringing clamp.
static const char *kLanczosEasuWgsl = R"(
struct UpscaleParams {
    dims: vec4u,      // inW, inH, outW, outH
    opts: vec4f,      // sharpness, jitterX, jitterY, mode
};
@group(0) @binding(0) var<uniform> p: UpscaleParams;
@group(0) @binding(1) var src_tex: texture_2d<f32>;
@group(0) @binding(2) var dst_tex: texture_storage_2d<rgba16float, write>;

fn lanczos2(x: f32) -> f32 {
    let ax = abs(x);
    if (ax < 1e-4) { return 1.0; }
    if (ax >= 2.0) { return 0.0; }
    let pix = 3.14159265359 * ax;
    return (sin(pix) / pix) * (sin(pix * 0.5) / (pix * 0.5));
}

@compute @workgroup_size(8, 8)
fn easu(@builtin(global_invocation_id) gid: vec3u) {
    if (gid.x >= p.dims.z || gid.y >= p.dims.w) { return; }
    let in_size = vec2f(f32(p.dims.x), f32(p.dims.y));
    let out_size = vec2f(f32(p.dims.z), f32(p.dims.w));
    let src_pos = (vec2f(gid.xy) + vec2f(0.5)) * (in_size / out_size) - vec2f(0.5);
    let base = vec2i(floor(src_pos));
    let frac = src_pos - floor(src_pos);
    let max_coord = vec2i(i32(p.dims.x) - 1, i32(p.dims.y) - 1);

    var acc = vec4f(0.0);
    var wsum = 0.0;
    var nmin = vec4f(1e9);
    var nmax = vec4f(-1e9);
    for (var dy = -1; dy <= 2; dy = dy + 1) {
        let wy = lanczos2(f32(dy) - frac.y);
        for (var dx = -1; dx <= 2; dx = dx + 1) {
            let wx = lanczos2(f32(dx) - frac.x);
            let coord = clamp(base + vec2i(dx, dy), vec2i(0), max_coord);
            let s = textureLoad(src_tex, coord, 0);
            if (dx >= 0 && dx <= 1 && dy >= 0 && dy <= 1) {
                nmin = min(nmin, s);
                nmax = max(nmax, s);
            }
            let w = wx * wy;
            acc = acc + s * w;
            wsum = wsum + w;
        }
    }
    var out_c = select(nmin, acc / wsum, abs(wsum) > 1e-5);
    // Anti-ringing neighborhood clamp preserves crisp edges without Lanczos halos.
    out_c = clamp(out_c, nmin, nmax);
    textureStore(dst_tex, vec2i(gid.xy), out_c);
}
)";

// Pass 2 (render target output): AMD FidelityFX RCAS contrast-adaptive sharpening.
static const char *kRcasPresentWgsl = R"(
struct UpscaleParams {
    dims: vec4u,
    opts: vec4f,
};
@group(0) @binding(0) var<uniform> p: UpscaleParams;
@group(0) @binding(1) var mid_tex: texture_2d<f32>;

@vertex fn vs(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4f {
    let uv = vec2f(f32((vi << 1u) & 2u), f32(vi & 2u));
    return vec4f(uv * 2.0 - vec2f(1.0), 0.0, 1.0);
}

fn rcas_luma(c: vec3f) -> f32 {
    return 0.5 * c.g + 0.25 * (c.r + c.b);
}

@fragment fn fs(@builtin(position) pos: vec4f) -> @location(0) vec4f {
    let coord = vec2i(pos.xy);
    let max_c = vec2i(i32(p.dims.z) - 1, i32(p.dims.w) - 1);
    let e = textureLoad(mid_tex, clamp(coord, vec2i(0), max_c), 0);
    let b = textureLoad(mid_tex, clamp(coord + vec2i(0, -1), vec2i(0), max_c), 0).rgb;
    let d = textureLoad(mid_tex, clamp(coord + vec2i(-1, 0), vec2i(0), max_c), 0).rgb;
    let f = textureLoad(mid_tex, clamp(coord + vec2i(1, 0), vec2i(0), max_c), 0).rgb;
    let h = textureLoad(mid_tex, clamp(coord + vec2i(0, 1), vec2i(0), max_c), 0).rgb;

    let lb = rcas_luma(b);
    let ld = rcas_luma(d);
    let le = rcas_luma(e.rgb);
    let lf = rcas_luma(f);
    let lh = rcas_luma(h);
    let mn = min(min(lb, ld), min(lf, lh));
    let mx = max(max(lb, ld), max(lf, lh));
    let mn_e = min(mn, le);
    let mx_e = max(mx, le);
    let hit_min = mn_e / max(4.0 * mx, 1e-4);
    let hit_max = (1.0 - mx_e) / max(4.0 * mn - 4.0, -1e-4);
    let lobe_rgb = max(-hit_min, hit_max);
    let sharp = clamp(p.opts.x, 0.0, 1.0);
    let lobe = max(-0.1875, min(lobe_rgb, 0.0)) * sharp;
    let rcp = 1.0 / (4.0 * lobe + 1.0);
    let rgb = clamp((lobe * (b + d + f + h) + e.rgb) * rcp, vec3f(0.0), vec3f(65504.0));
    return vec4f(rgb, e.a);
}
)";

bool ensureFallbackPipelines(Context &c, TextureFormat outFmt) {
    if (!c.upscaleEasuPipe) {
        ShaderSourceWGSL src{};
        src.code = kLanczosEasuWgsl;
        ShaderModuleDescriptor smd{};
        smd.nextInChain = &src;
        smd.label = "pe_upscale_lanczos2";
        auto sm = c.device.CreateShaderModule(&smd);
        ComputePipelineDescriptor cpd{};
        cpd.label = "pe_upscale_lanczos2";
        cpd.compute.module = sm;
        cpd.compute.entryPoint = "easu";
        c.upscaleEasuPipe = c.device.CreateComputePipeline(&cpd);
        if (!c.upscaleEasuPipe)
            return false;
    }
    if (!c.upscalePresentPipe || c.upscalePresentFmt != outFmt) {
        ShaderSourceWGSL src{};
        src.code = kRcasPresentWgsl;
        ShaderModuleDescriptor smd{};
        smd.nextInChain = &src;
        smd.label = "pe_upscale_rcas";
        auto sm = c.device.CreateShaderModule(&smd);
        ColorTargetState target{};
        target.format = outFmt;
        target.writeMask = ColorWriteMask::All;
        FragmentState fs{};
        fs.module = sm;
        fs.entryPoint = "fs";
        fs.targetCount = 1;
        fs.targets = &target;
        RenderPipelineDescriptor rpd{};
        rpd.label = "pe_upscale_rcas";
        rpd.vertex.module = sm;
        rpd.vertex.entryPoint = "vs";
        rpd.primitive.topology = PrimitiveTopology::TriangleList;
        rpd.fragment = &fs;
        c.upscalePresentPipe = c.device.CreateRenderPipeline(&rpd);
        c.upscalePresentFmt = outFmt;
        if (!c.upscalePresentPipe)
            return false;
    }
    return true;
}

int dispatchComputeFallback(Job &j, UpscalerResource &u, const Texture &colorTex, const Texture &outputTex,
                            float jitterX, float jitterY, float sharpness) {
    auto &c = j.c;
    const TextureFormat outFmt = outputTex.GetFormat();
    if (!ensureFallbackPipelines(c, outFmt))
        return j.fail("could not compile GPU Lanczos+RCAS upscaler pipelines");

    if (!u.midTex) {
        TextureDescriptor td{};
        td.label = "pe_upscale_mid";
        td.size = {u.outW, u.outH, 1};
        td.format = TextureFormat::RGBA16Float;
        td.usage = TextureUsage::StorageBinding | TextureUsage::TextureBinding;
        u.midTex = c.device.CreateTexture(&td);
        if (!u.midTex)
            return j.fail("could not allocate upscaler intermediate texture");
        u.midView = u.midTex.CreateView();
    }
    if (!u.paramBuf) {
        BufferDescriptor bd{};
        bd.label = "pe_upscale_params";
        bd.size = 32;
        bd.usage = BufferUsage::Uniform | BufferUsage::CopyDst;
        u.paramBuf = c.device.CreateBuffer(&bd);
        if (!u.paramBuf)
            return j.fail("could not allocate upscaler uniform buffer");
    }

    struct Params {
        U dims[4];
        float opts[4];
    };
    Params params{{u.inW, u.inH, u.outW, u.outH}, {sharpness, jitterX, jitterY, float(u.mode)}};
    c.queue.WriteBuffer(u.paramBuf, 0, &params, sizeof(params));

    const auto t0 = std::chrono::steady_clock::now();
    auto &enc = j.commands();

    // Pass 1: Lanczos-2 anti-ringing upscale
    {
        auto srcView = colorTex.CreateView();
        BindGroupEntry entries[3]{};
        entries[0].binding = 0;
        entries[0].buffer = u.paramBuf;
        entries[0].size = sizeof(Params);
        entries[1].binding = 1;
        entries[1].textureView = srcView;
        entries[2].binding = 2;
        entries[2].textureView = u.midView;
        BindGroupDescriptor bgd{};
        bgd.layout = c.upscaleEasuPipe.GetBindGroupLayout(0);
        bgd.entryCount = 3;
        bgd.entries = entries;
        auto bg = c.device.CreateBindGroup(&bgd);
        ComputePassDescriptor cpd{};
        cpd.label = "upscale_lanczos2";
        auto pass = enc.BeginComputePass(&cpd);
        pass.SetPipeline(c.upscaleEasuPipe);
        pass.SetBindGroup(0, bg);
        pass.DispatchWorkgroups((u.outW + 7u) / 8u, (u.outH + 7u) / 8u, 1u);
        pass.End();
    }

    // Pass 2: RCAS sharpening into outputTex (direct RenderAttachment or staging copy)
    const bool directRT = (outputTex.GetUsage() & TextureUsage::RenderAttachment) != TextureUsage::None;
    Texture renderTarget = outputTex;
    if (!directRT) {
        TextureDescriptor td{};
        td.label = "pe_upscale_rt_stage";
        td.size = {u.outW, u.outH, 1};
        td.format = outFmt;
        td.usage = TextureUsage::RenderAttachment | TextureUsage::CopySrc;
        renderTarget = c.device.CreateTexture(&td);
        if (!renderTarget)
            return j.fail("could not allocate upscaler staging render target");
    }
    {
        auto dstView = renderTarget.CreateView();
        BindGroupEntry entries[2]{};
        entries[0].binding = 0;
        entries[0].buffer = u.paramBuf;
        entries[0].size = sizeof(Params);
        entries[1].binding = 1;
        entries[1].textureView = u.midView;
        BindGroupDescriptor bgd{};
        bgd.layout = c.upscalePresentPipe.GetBindGroupLayout(0);
        bgd.entryCount = 2;
        bgd.entries = entries;
        auto bg = c.device.CreateBindGroup(&bgd);

        RenderPassColorAttachment ca{};
        ca.view = dstView;
        ca.loadOp = LoadOp::Clear;
        ca.storeOp = StoreOp::Store;
        RenderPassDescriptor rpd{};
        rpd.label = "upscale_rcas";
        rpd.colorAttachmentCount = 1;
        rpd.colorAttachments = &ca;
        auto pass = enc.BeginRenderPass(&rpd);
        pass.SetPipeline(c.upscalePresentPipe);
        pass.SetBindGroup(0, bg);
        pass.Draw(3, 1, 0, 0);
        pass.End();
    }
    if (!directRT) {
        TexelCopyTextureInfo s{}, d{};
        s.texture = renderTarget;
        d.texture = outputTex;
        Extent3D ext{u.outW, u.outH, 1};
        enc.CopyTextureToTexture(&s, &d, &ext);
    }

    u.lastGpuNs = std::max<Q>(1u, nanos(t0));
    ++u.dispatches;
    return 0;
}

} // namespace

DRIVER(create_upscaler, U id, U kind, U inW, U inH, U outW, U outH, U colorFmt, U depthFmt, U motionFmt,
       U mode) {
    JOB;
    if (!inW || !inH || outW < inW || outH < inH || colorFmt == 255u)
        return j.fail("invalid upscaler dimensions or color format");
    if (outW > c.limits.maxTextureDimension2D || outH > c.limits.maxTextureDimension2D)
        return j.fail("upscaler output exceeds maxTextureDimension2D");

    auto u = std::make_shared<UpscalerResource>();
    u->id = id;
    u->requestedKind = kind;
    u->inW = inW;
    u->inH = inH;
    u->outW = outW;
    u->outH = outH;
    u->colorFmt = colorFmt;
    u->depthFmt = depthFmt;
    u->motionFmt = motionFmt;
    u->mode = mode;

    // Prefer native hardware MetalFX when requested (None=auto, MetalFxSpatial=1, MetalFxTemporal=2).
    if (kind <= 2u) {
        std::string nativeErr;
        if (platform::createNativeUpscaler(c, *u, nativeErr)) {
            c.storeSlot(id, std::move(u));
            return 0;
        }
    }
    // High-quality portable GPU Lanczos-2 + RCAS fallback (Fsr=3 / cross-platform provider).
    u->activeProvider = 3u;
    c.storeSlot(id, std::move(u));
    return 0;
}

DRIVER(dispatch_upscaler, U id, U colorTexId, U depthTexId, U motionTexId, U exposureTexId, U outputTexId,
       float jitterX, float jitterY, U reset, float sharpness) {
    JOB;
    if (j.render || j.compute)
        return j.fail("OP_DISPATCH_UPSCALER must be recorded outside render/compute passes");
    auto *upPtr = c.getRef<std::shared_ptr<UpscalerResource>>(id);
    if (!upPtr || !*upPtr)
        return 1;
    auto &u = **upPtr;
    auto colorTex = c.get<Texture>(colorTexId);
    auto outputTex = c.get<Texture>(outputTexId);
    if (!colorTex || !outputTex)
        return 1;
    if (colorTex.GetWidth() != u.inW || colorTex.GetHeight() != u.inH)
        return j.fail("upscaler input texture dimensions do not match UpscalerDesc");
    if (outputTex.GetWidth() != u.outW || outputTex.GetHeight() != u.outH)
        return j.fail("upscaler output texture dimensions do not match UpscalerDesc");

    Texture depthTex = depthTexId ? c.get<Texture>(depthTexId) : Texture(nullptr);
    Texture motionTex = motionTexId ? c.get<Texture>(motionTexId) : Texture(nullptr);
    Texture exposureTex = exposureTexId ? c.get<Texture>(exposureTexId) : Texture(nullptr);
    if ((depthTexId && !depthTex) || (motionTexId && !motionTex) || (exposureTexId && !exposureTex))
        return 1;

    if (u.nativeState) {
        return platform::dispatchNativeUpscaler(j, u, colorTex, depthTex, motionTex, exposureTex, outputTex,
                                                jitterX, jitterY, reset != 0, sharpness);
    }
    return dispatchComputeFallback(j, u, colorTex, outputTex, jitterX, jitterY, sharpness);
}

DRIVER(destroy_upscaler, U id) {
    JOB;
    c.eraseSlot(id);
    return 0;
}

extern "C" PE_WGPU_EXPORT int pe_wgpu_dawn_upscaler_stats(Q ctxId, U id, U *outProvider, Q *outLastGpuNs,
                                                          U *outDispatches) {
    auto c = find(ctxId);
    if (!c)
        return -1;
    std::lock_guard guard(c->lock);
    auto *slot = c->findSlot(id);
    if (!slot)
        return -2;
    auto *up = std::get_if<std::shared_ptr<UpscalerResource>>(slot);
    if (!up || !*up)
        return -2;
    if (outProvider)
        *outProvider = (*up)->activeProvider;
    if (outLastGpuNs)
        *outLastGpuNs = (*up)->lastGpuNs;
    if (outDispatches)
        *outDispatches = (*up)->dispatches;
    return 0;
}
