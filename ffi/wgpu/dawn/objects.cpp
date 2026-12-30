#include "device.hpp"
using namespace pe;

// The public stream uses compact, stable texture and vertex codes. These tables
// isolate them from Dawn's versioned C enumerators.
TextureFormat pe::format(U value, TextureFormat surface) {
    using T = TextureFormat;
    static constexpr T formats[] = {
        T::Undefined,
        T::R8Unorm,
        T::RG8Uint,
        T::R16Float,
        T::RGBA8Unorm,
        T::RGBA8UnormSrgb,
        T::BGRA8Unorm,
        T::BGRA8UnormSrgb,
        T::RGBA16Float,
        T::RGBA32Float,
        T::Depth32Float,
        T::R32Uint,
        T::R32Float,
        T::R32Sint,
        T::RG32Uint,
        T::RG32Float,
        T::RGBA32Uint,
        T::RGBA16Uint,
        T::RG8Unorm,
        T::RG16Float,
        T::RGB9E5Ufloat,
        T::R8Uint,
        T::R16Uint,
        T::RG16Uint,
        T::RGBA8Uint,
        T::RGBA8Snorm,
        T::RGB10A2Unorm,
        T::RG11B10Ufloat,
        T::Depth24Plus,
        T::Depth16Unorm,
        T::Depth32FloatStencil8,
        T::Stencil8,
        T::R8Snorm,
        T::RG8Snorm,
        T::RGBA16Sint,
        T::RGBA32Sint,
        T::Undefined,
        T::Undefined,
        T::Undefined,
        T::Undefined,
        T::BC1RGBAUnorm,
        T::BC1RGBAUnormSrgb,
        T::BC3RGBAUnorm,
        T::BC3RGBAUnormSrgb,
        T::BC4RUnorm,
        T::BC5RGUnorm,
        T::BC6HRGBUfloat,
        T::BC7RGBAUnorm,
        T::BC7RGBAUnormSrgb,
        T::Undefined,
        T::ETC2RGB8Unorm,
        T::ETC2RGB8UnormSrgb,
        T::ETC2RGBA8Unorm,
        T::ETC2RGBA8UnormSrgb,
        T::EACR11Unorm,
        T::EACRG11Unorm,
        T::Undefined,
        T::Undefined,
        T::Undefined,
        T::Undefined,
        T::ASTC4x4Unorm,
        T::ASTC4x4UnormSrgb,
        T::ASTC6x6Unorm,
        T::ASTC6x6UnormSrgb,
        T::ASTC8x8Unorm,
        T::ASTC8x8UnormSrgb,
    };
    return !value ? surface : value < std::size(formats) ? formats[value] : T::Undefined;
}
VertexFormat pe::vertexFormat(U code) {
    using T = VertexFormat;
    static constexpr T formats[] = {
        T::Uint8x2,         T::Uint8x4,   T::Unorm8x2,  T::Unorm8x4,  T::Snorm8x4,  T::Uint16x2,
        T::Uint16x4,        T::Unorm16x2, T::Unorm16x4, T::Snorm16x2, T::Snorm16x4, T::Float16x2,
        T::Float16x4,       T::Float32,   T::Float32x2, T::Float32x3, T::Float32x4, T::Uint32,
        T::Uint32x2,        T::Uint32x3,  T::Uint32x4,  T::Sint32,    T::Sint32x2,  T::Sint32x3,
        T::Unorm10_10_10_2, T::Sint16x2,  T::Sint16x4,  T::Sint8x4};
    return code && code <= std::size(formats) ? formats[code - 1] : VertexFormat(0);
}
TextureViewDimension pe::dimension(U code) {
    using T = TextureViewDimension;
    static constexpr T dims[] = {T::e2D, T::e2DArray, T::Cube, T::CubeArray, T::e3D, T::e1D};
    return code < std::size(dims) ? dims[code] : T::Undefined;
}
TextureAspect pe::aspect(U code) {
    return code == 1   ? TextureAspect::DepthOnly
           : code == 2 ? TextureAspect::StencilOnly
                       : TextureAspect::All;
}
CompareFunction pe::compare(U code) {
    using T = CompareFunction;
    static constexpr T fns[] = {T::Never,   T::Less,     T::Equal,        T::LessEqual,
                                T::Greater, T::NotEqual, T::GreaterEqual, T::Always};
    return code < std::size(fns) ? fns[code] : T::Undefined;
}
DRIVER(buffer, U id, U size, U usage, const uint8_t *name, size_t len) {
    JOB;
    BufferDescriptor d{};
    d.size = size;
    d.label = text(name, len);
    BufferUsage bu = BufferUsage(usage & 0x3fffffff);
    if ((usage & 0xc0000000u) && !(bu & (BufferUsage::MapRead | BufferUsage::MapWrite))) {
        bu |= BufferUsage::Storage | BufferUsage::CopySrc;
    }
    d.usage = bu;
    return j.store(id, c.device.CreateBuffer(&d));
}
DRIVER(texture, U id, U w, U h, U layers, U mips, U samples, U fmt, U usage, U dim, const uint8_t *name,
       size_t len) {
    JOB;
    TextureDescriptor d{};
    d.label = text(name, len);
    d.format = format(fmt, c.format);
    if (d.format == TextureFormat::Undefined || dim > 2)
        return j.fail("unsupported WebGPU texture format or dimension");
    d.size = {w, h, std::max(layers, 1u)};
    d.mipLevelCount = std::max(1u, mips);
    d.sampleCount = std::max(1u, samples);
    d.usage = TextureUsage(usage & 0x7fffffff);
    d.dimension = dim == 0   ? TextureDimension::e1D
                  : dim == 1 ? TextureDimension::e2D
                             : TextureDimension::e3D;
    TextureFormat alternate = TextureFormat::Undefined;
    if (usage & 0x80000000) {
        for (auto [lo, hi] : {std::pair{4u, 5u},
                              {6u, 7u},
                              {40u, 41u},
                              {42u, 43u},
                              {47u, 48u},
                              {50u, 51u},
                              {52u, 53u},
                              {60u, 61u},
                              {62u, 63u},
                              {64u, 65u}}) {
            if (fmt == lo || fmt == hi)
                alternate = format(fmt == lo ? hi : lo, c.format);
        }
        if (alternate == TextureFormat::Undefined)
            return j.fail("texture has no sRGB pair");
        d.viewFormats = &alternate;
        d.viewFormatCount = 1;
    }
    return j.store(id, c.device.CreateTexture(&d));
}
DRIVER(view, U id, U image, U fmt, U dim, U plane, U mip, U mips, U layer, U layers, U usage) {
    JOB;
    auto t = c.get<Texture>(image);
    if (!t)
        return 1;
    TextureViewDescriptor d{};
    d.format = fmt == 255 ? TextureFormat::Undefined : format(fmt, c.format);
    d.dimension = dimension(dim);
    d.aspect = aspect(plane);
    d.usage = TextureUsage(usage);
    d.baseMipLevel = mip;
    d.baseArrayLayer = layer;
    if (mips)
        d.mipLevelCount = mips;
    if (layers)
        d.arrayLayerCount = layers;
    return j.store(id, t.CreateView(&d));
}
DRIVER(sampler, U id, U u, U v, U w, U mag, U min, U mip, float lo, float hi, U cmp, U anisotropy) {
    JOB;
    auto address = [](U k) {
        return k == 1 ? AddressMode::Repeat : k == 2 ? AddressMode::MirrorRepeat : AddressMode::ClampToEdge;
    };
    SamplerDescriptor d{};
    d.addressModeU = address(u);
    d.addressModeV = address(v);
    d.addressModeW = address(w);
    d.magFilter = mag ? FilterMode::Linear : FilterMode::Nearest;
    d.minFilter = min ? FilterMode::Linear : FilterMode::Nearest;
    d.mipmapFilter = mip ? MipmapFilterMode::Linear : MipmapFilterMode::Nearest;
    d.lodMinClamp = lo;
    d.lodMaxClamp = hi;
    d.compare = compare(cmp);
    d.maxAnisotropy = static_cast<uint16_t>(std::min<U>(std::max(1u, anisotropy), 65535u));
    return j.store(id, c.device.CreateSampler(&d));
}
DRIVER(module, U id, const uint8_t *src, size_t size, const uint8_t *name, size_t len) {
    JOB;
    // ER-188: deduplicate identical WGSL CreateShaderModule calls per device.
    // wgpu::ShaderModule is intrusively refcounted, so releasing one Venom resource ID
    // never destroys a module still referenced by the cache or another resource ID.
    static constexpr size_t kMaxCachedShaders = 512;
    std::string key;
    if (src && size) {
        key.assign(reinterpret_cast<const char *>(src), size);
        Lock g(c.shaderCacheLock);
        auto it = c.shaderCache.find(key);
        if (it != c.shaderCache.end())
            return j.store(id, ShaderModule(it->second));
    }
    ShaderSourceWGSL wgsl{};
    wgsl.code = text(src, size);
    ShaderModuleDescriptor d{};
    d.nextInChain = &wgsl;
    d.label = text(name, len);
    const U errorsBefore = c.signals->validation.load();
    auto mod = c.device.CreateShaderModule(&d);
    if (mod && !key.empty() && c.signals->validation.load() == errorsBefore && !c.signals->lost) {
        Lock g(c.shaderCacheLock);
        if (c.shaderCache.size() < kMaxCachedShaders)
            c.shaderCache.emplace(std::move(key), mod);
    }
    return j.store(id, std::move(mod));
}
DRIVER(layout_entry, U binding, U stages, U resource, U a, U b, U d) {
    JOB;
    BindGroupLayoutEntry e{};
    e.binding = binding;
    e.visibility = ShaderStage(stages & 7);
    switch (resource) {
    case 1:
    case 2:
    case 3:
        e.buffer.type = resource == 1   ? BufferBindingType::Uniform
                        : resource == 2 ? BufferBindingType::Storage
                                        : BufferBindingType::ReadOnlyStorage;
        e.buffer.hasDynamicOffset = a == 1;
        e.buffer.minBindingSize = b;
        break;
    case 4:
        e.sampler.type = a == 0   ? SamplerBindingType::Filtering
                         : a == 1 ? SamplerBindingType::NonFiltering
                                  : SamplerBindingType::Comparison;
        break;
    case 5: {
        using T = TextureSampleType;
        static constexpr T sample[] = {T::Float, T::UnfilterableFloat, T::Depth, T::Sint, T::Uint};
        if (a >= std::size(sample))
            return j.fail("unsupported texture sample type");
        e.texture.sampleType = sample[a];
        e.texture.viewDimension = dimension(b);
        e.texture.multisampled = d == 1;
        break;
    }
    case 6:
        e.storageTexture.access = a == 0   ? StorageTextureAccess::WriteOnly
                                  : a == 1 ? StorageTextureAccess::ReadOnly
                                           : StorageTextureAccess::ReadWrite;
        e.storageTexture.format = format(b, c.format);
        e.storageTexture.viewDimension = dimension(d);
        break;
    case 7: // BINDING_TREE (TLAS structured BVH buffer binding)
        e.buffer.type = BufferBindingType::ReadOnlyStorage;
        e.buffer.hasDynamicOffset = false;
        e.buffer.minBindingSize = 0;
        break;
    case 8: { // BIND_TEXTURE_ARRAY (`binding_array<texture_*, count>`)
        using T = TextureSampleType;
        static constexpr T sample[] = {T::Float, T::UnfilterableFloat, T::Depth, T::Sint, T::Uint};
        if (a >= std::size(sample))
            return j.fail("unsupported bindless texture array sample type");
        if (!c.hasSizedBindingArray)
            return j.fail("device does not support WGSL sized binding_array");
        if (d == 0 || d > c.limits.maxSampledTexturesPerShaderStage)
            return j.fail("bindless texture array count exceeds maxSampledTexturesPerShaderStage");
        e.bindingArraySize = d;
        e.texture.sampleType = sample[a];
        e.texture.viewDimension = dimension(b);
        e.texture.multisampled = false;
        break;
    }
    default:
        return j.fail("unsupported bind layout entry");
    }
    j.layout.push_back(e);
    return 0;
}
DRIVER(layout, U id) {
    JOB;
    BindGroupLayoutDescriptor d{};
    d.entries = j.layout.data();
    d.entryCount = j.layout.size();
    auto result = c.device.CreateBindGroupLayout(&d);
    j.layout.clear();
    return j.store(id, std::move(result));
}
DRIVER(pipeline_layout, U id, const U *ids, size_t count) {
    JOB;
    std::vector<BindGroupLayout> groups;
    for (size_t i = 0; i < count; i++)
        groups.push_back(c.get<BindGroupLayout>(ids[i]));
    PipelineLayoutDescriptor d{};
    d.bindGroupLayoutCount = count;
    d.bindGroupLayouts = groups.data();
    return j.store(id, c.device.CreatePipelineLayout(&d));
}
DRIVER(group_entry, U binding, U type, U resource, U from, U size) {
    JOB;
    BindGroupEntry entry{};
    entry.binding = binding;
    if (type == 1) {
        entry.buffer = c.get<Buffer>(resource);
        entry.offset = from;
        if (size)
            entry.size = size;
    } else if (type == 3)
        entry.textureView = c.get<TextureView>(resource);
    else if (type == 4)
        entry.sampler = c.get<Sampler>(resource);
    else if (type == 13) { // RES_TLAS
        auto *tlas = c.getRef<std::shared_ptr<TlasResource>>(resource);
        if (!tlas || !*tlas || !(*tlas)->tlasBuffer || (*tlas)->tlasBuffer.GetSize() < 64u)
            return j.fail("TLAS resource is absent or uninitialized");
        entry.buffer = (*tlas)->tlasBuffer;
        entry.offset = 0;
        entry.size = WGPU_WHOLE_SIZE;
    } else
        return j.fail("unsupported bind group resource");
    j.group.push_back(std::move(entry));
    return 0;
}
DRIVER(group, U id, U owner, U kind, U index) {
    JOB;
    BindGroupDescriptor d{};
    if (kind == 0)
        d.layout = c.get<BindGroupLayout>(owner);
    else if (kind == 1) {
        if (auto *p = c.getRef<RenderPipeline>(owner))
            d.layout = p->GetBindGroupLayout(index);
    } else if (kind == 2) {
        if (auto *p = c.getRef<ComputePipeline>(owner))
            d.layout = p->GetBindGroupLayout(index);
    }
    if (!d.layout) {
        j.group.clear();
        return j.fail("invalid bind group parent");
    }
    d.entryCount = j.group.size();
    d.entries = j.group.data();
    auto created = c.device.CreateBindGroup(&d);
    j.group.clear();
    return j.store(id, std::move(created));
}
DRIVER(bindless_group, U id, U owner, U kind, U index, U baseBinding, const U *views, size_t viewCount,
       U samplerBinding, U samplerId, U bufBinding, U bufId, U bufOffset, U bufSize) {
    JOB;
    if (!viewCount || !views)
        return j.fail("bindless group requires at least one texture view");
    if (viewCount > c.limits.maxSampledTexturesPerShaderStage)
        return j.fail("bindless group texture count exceeds maxSampledTexturesPerShaderStage");
    BindGroupDescriptor d{};
    if (kind == 0)
        d.layout = c.get<BindGroupLayout>(owner);
    else if (kind == 1) {
        if (auto *p = c.getRef<RenderPipeline>(owner))
            d.layout = p->GetBindGroupLayout(index);
    } else if (kind == 2) {
        if (auto *p = c.getRef<ComputePipeline>(owner))
            d.layout = p->GetBindGroupLayout(index);
    }
    if (!d.layout)
        return j.fail("invalid bindless group layout parent");
    std::vector<BindGroupEntry> entries;
    entries.reserve(viewCount + 2u);
    for (size_t i = 0; i < viewCount; ++i) {
        auto v = c.get<TextureView>(views[i]);
        if (!v)
            return 1;
        BindGroupEntry e{};
        e.binding = baseBinding + U(i);
        e.textureView = std::move(v);
        entries.push_back(std::move(e));
    }
    if (samplerBinding != UINT32_MAX && samplerId != 0) {
        auto s = c.get<Sampler>(samplerId);
        if (!s)
            return 1;
        BindGroupEntry e{};
        e.binding = samplerBinding;
        e.sampler = std::move(s);
        entries.push_back(std::move(e));
    }
    if (bufBinding != UINT32_MAX && bufId != 0) {
        auto b = c.get<Buffer>(bufId);
        if (!b)
            return 1;
        BindGroupEntry e{};
        e.binding = bufBinding;
        e.buffer = std::move(b);
        e.offset = bufOffset;
        if (bufSize)
            e.size = bufSize;
        entries.push_back(std::move(e));
    }
    d.entryCount = entries.size();
    d.entries = entries.data();
    return j.store(id, c.device.CreateBindGroup(&d));
}
DRIVER(queries, U id, U type, U count) {
    JOB;
    if (type == 1 && !(c.info.features & 1))
        return 0;
    QuerySetDescriptor d{};
    d.type = type == 1 ? QueryType::Timestamp : QueryType::Occlusion;
    d.count = count;
    return j.store(id, c.device.CreateQuerySet(&d));
}
DRIVER(release, U id) {
    JOB;
    c.eraseSlot(id);
    return 0;
}
DRIVER(configure, U w, U h, U fmt, U alpha) {
    JOB;
    return c.configure({w, h, fmt, 0, 0, alpha, 0, 2});
}
DRIVER(write_buffer, U id, U offset, const uint8_t *src, size_t len) {
    JOB;
    auto *b = c.getRef<Buffer>(id);
    if (!b)
        return 1;
    if ((offset | len) & 3 || Q(offset) + len > b->GetSize())
        return j.fail("invalid buffer write range");
    c.queue.WriteBuffer(*b, offset, src, len);
    return 0;
}
DRIVER(write_texture, U id, U mip, U x, U y, U z, U w, U h, U depth, U row, U rows, U plane,
       const uint8_t *src, size_t len) {
    JOB;
    TexelCopyTextureInfo t{};
    t.texture = c.get<Texture>(id);
    if (!t.texture)
        return 1;
    t.origin = {x, y, z};
    t.mipLevel = mip;
    t.aspect = aspect(plane);
    TexelCopyBufferLayout layout{};
    if (row)
        layout.bytesPerRow = row;
    if (rows)
        layout.rowsPerImage = rows;
    Extent3D extent{w, h, depth};
    c.queue.WriteTexture(&t, src, len, &layout, &extent);
    return 0;
}
