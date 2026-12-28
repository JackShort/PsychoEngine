#include "device.hpp"
#include <thread>
using namespace pe;
namespace {
std::vector<ConstantEntry> constants(const PipelineBuilder &object, U stage) {
    std::vector<ConstantEntry> entries;
    for (const auto &[key, n] : object.constants[stage]) {
        ConstantEntry entry{};
        entry.key = std::string_view(key);
        entry.value = n;
        entries.push_back(entry);
    }
    return entries;
}
BlendFactor factor(U value) {
    using T = BlendFactor;
    static constexpr T codes[] = {T::Zero,
                                  T::One,
                                  T::Src,
                                  T::OneMinusSrc,
                                  T::SrcAlpha,
                                  T::OneMinusSrcAlpha,
                                  T::Dst,
                                  T::OneMinusDst,
                                  T::DstAlpha,
                                  T::OneMinusDstAlpha,
                                  T::SrcAlphaSaturated,
                                  T::Constant,
                                  T::OneMinusConstant};
    return value < std::size(codes) ? codes[value] : T::Undefined;
}
BlendOperation operation(U value) {
    using T = BlendOperation;
    static constexpr T codes[] = {T::Add, T::Subtract, T::ReverseSubtract, T::Min, T::Max};
    return value < std::size(codes) ? codes[value] : T::Undefined;
}
StencilOperation stencil(U value) {
    using T = StencilOperation;
    static constexpr T codes[] = {T::Keep,           T::Zero,           T::Replace,       T::Invert,
                                  T::IncrementClamp, T::DecrementClamp, T::IncrementWrap, T::DecrementWrap};
    return value < std::size(codes) ? codes[value] : T::Undefined;
}
} // namespace
// WaitAnyOnly delivers the callback on this thread. Never publish an old
// pipeline over a newer object that reused its resource id.
void Job::waitFor(const Ticket &item) {
    if (item->complete)
        return;
    WaitStatus status;
    while ((status = c.instance.WaitAny(item->future, 0)) == WaitStatus::TimedOut)
        std::this_thread::sleep_for(50us);
    item->complete = true;
    if (status != WaitStatus::Success || (!item->render && !item->compute))
        c.fail("WebGPU pipeline " + std::to_string(item->id) + ": " +
               (item->error.empty() ? "request failed" : item->error));
    if (item->render)
        ++renderReady;
    if (item->compute)
        ++computeReady;
    auto slot = c.table.find(item->id);
    if (slot == c.table.end())
        return;
    auto active = std::get_if<Ticket>(&slot->second);
    if (!active || *active != item)
        return;
    if (item->render)
        slot->second = std::move(item->render);
    else if (item->compute)
        slot->second = std::move(item->compute);
    else
        c.table.erase(slot);
}
void Job::waitAll() {
    for (const auto &item : pending)
        waitFor(item);
    pending.clear();
}
DRIVER(ready_pipeline, U id) {
    JOB;
    auto slot = c.table.find(id);
    if (slot != c.table.end()) {
        if (auto value = std::get_if<Ticket>(&slot->second)) {
            auto ticket = *value;
            j.waitFor(ticket);
        }
    }
    return 0;
}
DRIVER(pipeline_batch, U *render, U *compute) {
    JOB;
    j.waitAll();
    *render = j.renderReady;
    *compute = j.computeReady;
    return 0;
}
DRIVER(constant, U stage, const uint8_t *key, size_t len, double value) {
    JOB;
    if (stage > 1)
        return j.fail("invalid pipeline stage");
    j.pipeline.constants[stage].emplace_back(string(text(key, len)), value);
    return 0;
}
DRIVER(compute_pipeline, U id, U layout, U module, const uint8_t *entry, size_t n, const uint8_t *label,
       size_t len) {
    JOB;
    auto builder = std::exchange(j.pipeline, PipelineBuilder{});
    auto entries = constants(builder, 0);
    ComputePipelineDescriptor d{};
    d.label = text(label, len);
    if (layout)
        d.layout = c.get<PipelineLayout>(layout);
    d.compute.module = c.get<ShaderModule>(module);
    if (!d.compute.module || (layout && !d.layout))
        return 1;
    if (n)
        d.compute.entryPoint = text(entry, n);
    d.compute.constantCount = entries.size();
    d.compute.constants = entries.data();
    auto item = std::make_shared<PipelineTicket>(id);
    item->future = c.device.CreateComputePipelineAsync(
        &d, CallbackMode::WaitAnyOnly,
        [item](CreatePipelineAsyncStatus status, ComputePipeline pipeline, StringView message) {
            if (status == CreatePipelineAsyncStatus::Success)
                item->compute = std::move(pipeline);
            else
                item->error = string(message);
        });
    j.pending.push_back(item);
    return j.store(id, std::move(item));
}
DRIVER(depth, U fmt, U writes, U cmp, U readMask, U writeMask, U bias, float slope, float clamp) {
    JOB;
    j.pipeline.useDepth = true;
    auto &depth = j.pipeline.depth;
    depth.format = format(fmt, c.format);
    depth.depthWriteEnabled = writes != 0;
    depth.depthCompare = compare(cmp);
    depth.stencilReadMask = readMask;
    depth.stencilWriteMask = writeMask;
    depth.depthBias = int32_t(bias);
    depth.depthBiasSlopeScale = slope;
    depth.depthBiasClamp = clamp;
    return 0;
}
DRIVER(stencil, U back, U cmp, U fail, U zFail, U pass) {
    JOB;
    auto &face = back ? j.pipeline.depth.stencilBack : j.pipeline.depth.stencilFront;
    face.compare = compare(cmp);
    face.failOp = stencil(fail);
    face.depthFailOp = stencil(zFail);
    face.passOp = stencil(pass);
    return 0;
}
DRIVER(vertex_layout, U stride, U instance) {
    JOB;
    VertexBufferLayout buffer{};
    buffer.arrayStride = stride;
    buffer.stepMode = instance ? VertexStepMode::Instance : VertexStepMode::Vertex;
    j.pipeline.attributes.emplace_back();
    j.pipeline.vertexBuffers.push_back(buffer);
    return 0;
}
DRIVER(attribute, U fmt, U offset, U location) {
    JOB;
    if (j.pipeline.attributes.empty())
        return j.fail("vertex layout missing");
    VertexAttribute a{};
    a.format = vertexFormat(fmt);
    a.offset = offset;
    a.shaderLocation = location;
    j.pipeline.attributes.back().push_back(a);
    return 0;
}
DRIVER(color_target, U fmt, U mask, U blend, U src, U dst, U op, U alphaSrc, U alphaDst, U alphaOp) {
    JOB;
    ColorTargetState target{};
    target.format = fmt == 255 ? TextureFormat::Undefined : format(fmt, c.format);
    target.writeMask = ColorWriteMask(mask & 15u);
    BlendState state{};
    if (blend) {
        state.color.srcFactor = factor(src);
        state.color.dstFactor = factor(dst);
        state.color.operation = operation(op);
        state.alpha.srcFactor = factor(alphaSrc);
        state.alpha.dstFactor = factor(alphaDst);
        state.alpha.operation = operation(alphaOp);
    }
    j.pipeline.targets.push_back(target);
    j.pipeline.blends.push_back(state);
    j.pipeline.useBlend.push_back(blend != 0);
    return 0;
}
DRIVER(render_pipeline, U id, U layout, const uint8_t *label, size_t len, U vertex, const uint8_t *entry,
       size_t n, U fragment, const uint8_t *entry2, size_t m, U primitive, U front, U cull, U unclipped,
       U samples, U mask, U coverage) {
    JOB;
    auto builder = std::exchange(j.pipeline, PipelineBuilder{});
    auto vc = constants(builder, 0);
    auto fc = constants(builder, 1);
    RenderPipelineDescriptor d{};
    d.label = text(label, len);
    if (layout)
        d.layout = c.get<PipelineLayout>(layout);
    d.vertex.module = c.get<ShaderModule>(vertex);
    if (!d.vertex.module || (layout && !d.layout))
        return 1;
    if (n)
        d.vertex.entryPoint = text(entry, n);
    d.vertex.constantCount = vc.size();
    d.vertex.constants = vc.data();
    auto &buffers = builder.vertexBuffers;
    for (size_t k = 0; k < buffers.size(); k++) {
        buffers[k].attributeCount = builder.attributes[k].size();
        buffers[k].attributes = builder.attributes[k].data();
    }
    d.vertex.bufferCount = buffers.size();
    d.vertex.buffers = buffers.data();
    using T = PrimitiveTopology;
    static constexpr T topology[] = {T::TriangleList, T::TriangleStrip, T::LineList, T::LineStrip,
                                     T::PointList};
    if (primitive >= std::size(topology))
        return j.fail("unsupported primitive topology");
    d.primitive.topology = topology[primitive];
    d.primitive.frontFace = front ? FrontFace::CW : FrontFace::CCW;
    d.primitive.cullMode = cull == 1 ? CullMode::Front : cull == 2 ? CullMode::Back : CullMode::None;
    d.primitive.unclippedDepth = unclipped != 0;
    if (builder.useDepth)
        d.depthStencil = &builder.depth;
    d.multisample.count = std::max(1u, samples);
    d.multisample.mask = mask;
    d.multisample.alphaToCoverageEnabled = coverage != 0;
    FragmentState f{};
    if (fragment) {
        f.module = c.get<ShaderModule>(fragment);
        if (!f.module)
            return 1;
        if (m)
            f.entryPoint = text(entry2, m);
        f.constantCount = fc.size();
        f.constants = fc.data();
        for (size_t k = 0; k < builder.targets.size(); k++)
            if (builder.useBlend[k])
                builder.targets[k].blend = &builder.blends[k];
        f.targetCount = builder.targets.size();
        f.targets = builder.targets.data();
        d.fragment = &f;
    }
    auto item = std::make_shared<PipelineTicket>(id);
    item->future = c.device.CreateRenderPipelineAsync(
        &d, CallbackMode::WaitAnyOnly,
        [item](CreatePipelineAsyncStatus status, RenderPipeline pipeline, StringView message) {
            if (status == CreatePipelineAsyncStatus::Success)
                item->render = std::move(pipeline);
            else
                item->error = string(message);
        });
    j.pending.push_back(item);
    return j.store(id, std::move(item));
}
