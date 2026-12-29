#include "device.hpp"
using namespace pe;
namespace {
void times(Job &j, U id, U begin, U end, PassTimestampWrites &marks) {
    marks = std::exchange(j.stamp, PassTimestampWrites{});
    if (id && (j.c.info.features & 1)) {
        marks.querySet = j.c.get<QuerySet>(id);
        marks.beginningOfPassWriteIndex = begin;
        marks.endOfPassWriteIndex = end;
    }
}
StoreOp storeOp(U value) {
    return value ? StoreOp::Store : StoreOp::Discard;
}
LoadOp loadOp(U value) {
    return value == 2 ? LoadOp::Clear : value ? LoadOp::Load : LoadOp::Undefined;
}
} // namespace
TextureView Job::target(U id) {
    if (id)
        return c.get<TextureView>(id);
    if (int result = c.acquire(); result != 0) {
        c.fail("WebGPU window image unavailable (" + std::to_string(result) + ")");
        return nullptr;
    }
    return c.window;
}
int Job::end() {
    if (render) {
        render.End();
        render = nullptr;
        return 0;
    }
    if (compute) {
        compute.End();
        compute = nullptr;
        return 0;
    }
    return fail("cannot end a missing pass");
}
DRIVER(color, U view, U resolve, U clears, U keeps, float r, float g, float b, float a) {
    JOB;
    RenderPassColorAttachment d{};
    if (view != UINT32_MAX) {
        d.view = j.target(view);
        if (resolve)
            d.resolveTarget = c.get<TextureView>(resolve);
        d.loadOp = clears ? LoadOp::Clear : LoadOp::Load;
        d.storeOp = storeOp(keeps);
        d.clearValue = {double(r), double(g), double(b), double(a)};
    }
    j.colors.push_back(std::move(d));
    return 0;
}
DRIVER(begin_render, const uint8_t *name, size_t len, U depth, U depthLoad, U depthStore, float depthValue,
       U stencilLoad, U stencilStore, U stencilValue, U timer, U before, U after, U occlusion) {
    JOB;
    if (j.render || j.compute) {
        j.colors.clear();
        return j.fail("another pass is active");
    }
    RenderPassDescriptor d{};
    d.label = text(name, len);
    d.colorAttachmentCount = j.colors.size();
    d.colorAttachments = j.colors.data();
    RenderPassDepthStencilAttachment z{};
    if (depth) {
        z.view = c.get<TextureView>(depth);
        if (!z.view) {
            j.colors.clear();
            return 1;
        }
        z.depthReadOnly = !depthLoad;
        z.depthLoadOp = loadOp(depthLoad);
        z.depthStoreOp = depthLoad ? storeOp(depthStore) : StoreOp::Undefined;
        if (depthLoad == 2)
            z.depthClearValue = depthValue;
        z.stencilReadOnly = !stencilLoad;
        z.stencilLoadOp = loadOp(stencilLoad);
        z.stencilStoreOp = stencilLoad ? storeOp(stencilStore) : StoreOp::Undefined;
        if (stencilLoad == 2)
            z.stencilClearValue = stencilValue;
        d.depthStencilAttachment = &z;
    }
    if (occlusion)
        d.occlusionQuerySet = c.get<QuerySet>(occlusion);
    PassTimestampWrites marks{};
    times(j, timer, before, after, marks);
    if (marks.querySet)
        d.timestampWrites = &marks;
    j.render = j.commands().BeginRenderPass(&d);
    j.colors.clear();
    return j.render ? 0 : j.fail("could not start render pass");
}
DRIVER(begin_compute, const uint8_t *name, size_t len, U timer, U before, U after) {
    JOB;
    if (j.render || j.compute)
        return j.fail("another pass is active");
    ComputePassDescriptor d{};
    d.label = text(name, len);
    PassTimestampWrites marks{};
    times(j, timer, before, after, marks);
    if (marks.querySet)
        d.timestampWrites = &marks;
    j.compute = j.commands().BeginComputePass(&d);
    return j.compute ? 0 : j.fail("could not start compute pass");
}
DRIVER(end_pass, U kind) {
    JOB;
    if (kind ? !j.compute : !j.render)
        return j.fail("pass kind mismatch");
    return j.end();
}
DRIVER(copy_buffer, U src, U from, U dst, U to, U count) {
    JOB;
    auto *a = c.getRef<Buffer>(src);
    auto *b = c.getRef<Buffer>(dst);
    if (!a || !b)
        return 1;
    j.commands().CopyBufferToBuffer(*a, from, *b, to, count);
    return 0;
}
DRIVER(transfer, U upload, U tex, U mip, U x, U y, U z, U width, U height, U depth, U plane, U id, U offset,
       U row, U rows) {
    JOB;
    TexelCopyTextureInfo t{};
    t.texture = c.get<Texture>(tex);
    t.origin = {x, y, z};
    t.mipLevel = mip;
    t.aspect = aspect(plane);
    TexelCopyBufferInfo b{};
    b.buffer = c.get<Buffer>(id);
    if (!b.buffer || !t.texture)
        return 1;
    b.layout.offset = offset;
    if (row)
        b.layout.bytesPerRow = row;
    if (rows)
        b.layout.rowsPerImage = rows;
    Extent3D size{width, height, std::max(1u, depth)};
    if (upload)
        j.commands().CopyBufferToTexture(&b, &t, &size);
    else
        j.commands().CopyTextureToBuffer(&t, &b, &size);
    return 0;
}
DRIVER(copy_image, U src, U sm, U x, U y, U z, U dst, U dm, U u, U v, U w, U width, U height, U layers) {
    JOB;
    TexelCopyTextureInfo a{}, b{};
    a.texture = c.get<Texture>(src);
    a.mipLevel = sm;
    a.origin = {x, y, z};
    b.texture = c.get<Texture>(dst);
    b.mipLevel = dm;
    b.origin = {u, v, w};
    if (!a.texture || !b.texture)
        return 1;
    Extent3D size{width, height, std::max(layers, 1u)};
    j.commands().CopyTextureToTexture(&a, &b, &size);
    return 0;
}
DRIVER(clear, U id, U offset, U size) {
    JOB;
    auto *b = c.getRef<Buffer>(id);
    if (!b)
        return 1;
    j.commands().ClearBuffer(*b, offset, size ? Q(size) : WGPU_WHOLE_SIZE);
    return 0;
}
DRIVER(resolve, U id, U first, U count, U dst, U offset) {
    JOB;
    if (!c.valid(id) && !(c.info.features & 1))
        return 0;
    auto *q = c.getRef<QuerySet>(id);
    auto *b = c.getRef<Buffer>(dst);
    if (!q || !b)
        return 1;
    j.commands().ResolveQuerySet(*q, first, count, *b, offset);
    return 0;
}
DRIVER(use_pipeline, U kind, U id) {
    JOB;
    if (kind == 0 && j.render) {
        auto *p = c.getRef<RenderPipeline>(id);
        if (!p)
            return 1;
        j.render.SetPipeline(*p);
    } else if (kind == 1 && j.compute) {
        auto *p = c.getRef<ComputePipeline>(id);
        if (!p)
            return 1;
        j.compute.SetPipeline(*p);
    } else
        return j.fail("pipeline type differs from pass");
    return 0;
}
DRIVER(use_group, U kind, U index, U id, const U *offsets, size_t count) {
    JOB;
    auto *b = c.getRef<BindGroup>(id);
    if (!b)
        return 1;
    if (kind == 0 && j.render)
        j.render.SetBindGroup(index, *b, count, offsets);
    else if (kind == 1 && j.compute)
        j.compute.SetBindGroup(index, *b, count, offsets);
    else
        return j.fail("group type differs from pass");
    return 0;
}
#define RENDER                                                                                             \
    JOB;                                                                                                   \
    if (!j.render)                                                                                         \
    return j.fail("render pass missing")
#define COMPUTE                                                                                            \
    JOB;                                                                                                   \
    if (!j.compute)                                                                                        \
    return j.fail("compute pass missing")
DRIVER(vertex, U slot, U id, U offset, U size) {
    RENDER;
    auto *b = c.getRef<Buffer>(id);
    if (!b)
        return 1;
    j.render.SetVertexBuffer(slot, *b, offset, size ? Q(size) : WGPU_WHOLE_SIZE);
    return 0;
}
DRIVER(index, U id, U format, U offset, U size) {
    RENDER;
    auto *b = c.getRef<Buffer>(id);
    if (!b)
        return 1;
    j.render.SetIndexBuffer(*b, format ? IndexFormat::Uint32 : IndexFormat::Uint16, offset,
                            size ? Q(size) : WGPU_WHOLE_SIZE);
    return 0;
}
DRIVER(viewport, float x, float y, float width, float height, float a, float b) {
    RENDER;
    j.render.SetViewport(x, y, width, height, a, b);
    return 0;
}
DRIVER(scissor, U x, U y, U width, U height) {
    RENDER;
    j.render.SetScissorRect(x, y, width, height);
    return 0;
}
DRIVER(draw, U n, U count, U first, U instance) {
    RENDER;
    j.render.Draw(n, count, first, instance);
    return 0;
}
DRIVER(draw_indexed, U n, U count, U first, U base, U instance) {
    RENDER;
    j.render.DrawIndexed(n, count, first, int32_t(base), instance);
    return 0;
}
DRIVER(draw_indirect, U indexed, U id, U offset) {
    RENDER;
    auto *b = c.getRef<Buffer>(id);
    if (!b)
        return 1;
    if (indexed)
        j.render.DrawIndexedIndirect(*b, offset);
    else
        j.render.DrawIndirect(*b, offset);
    return 0;
}
DRIVER(multi_draw_indirect, U indexed, U id, U offset, U count) {
    RENDER;
    if (!count)
        return 0;
    auto *b = c.getRef<Buffer>(id);
    if (!b)
        return 1;
    const Q stride = indexed ? 20u : 16u;
    if (count > 1048576u || Q(offset) + stride * Q(count) > b->GetSize())
        return j.fail("multi-draw indirect range exceeds buffer size");
    if ((c.info.features & 256u) && count > 1u) {
        if (indexed)
            j.render.MultiDrawIndexedIndirect(*b, offset, count);
        else
            j.render.MultiDrawIndirect(*b, offset, count);
        return 0;
    }
    for (U i = 0; i < count; ++i) {
        const Q at = Q(offset) + stride * Q(i);
        if (indexed)
            j.render.DrawIndexedIndirect(*b, at);
        else
            j.render.DrawIndirect(*b, at);
    }
    return 0;
}
DRIVER(dispatch, U x, U y, U z) {
    COMPUTE;
    j.compute.DispatchWorkgroups(x, y, z);
    return 0;
}
DRIVER(dispatch_indirect, U id, U offset) {
    COMPUTE;
    auto *b = c.getRef<Buffer>(id);
    if (!b)
        return 1;
    j.compute.DispatchWorkgroupsIndirect(*b, offset);
    return 0;
}
DRIVER(blend, float r, float g, float b, float a) {
    RENDER;
    Color value{double(r), double(g), double(b), double(a)};
    j.render.SetBlendConstant(&value);
    return 0;
}
DRIVER(stencil_ref, U value) {
    RENDER;
    j.render.SetStencilReference(value);
    return 0;
}
DRIVER(occlusion, U start, U index) {
    RENDER;
    if (start)
        j.render.BeginOcclusionQuery(index);
    else
        j.render.EndOcclusionQuery();
    return 0;
}
