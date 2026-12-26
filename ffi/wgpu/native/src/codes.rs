//! The numbers of the command stream and what they stand for in wgpu. The other
//! half of every table is packages/pe-gpu-abi/src/wire.blood.
use wgpu as w;

pub fn format(code: u32, window: w::TextureFormat) -> Option<w::TextureFormat> {
    use w::{AstcBlock as B, AstcChannel as C, TextureFormat as F};
    let astc = |block, channel| F::Astc { block, channel };
    Some(match code {
        0 => window,
        1 => F::R8Unorm,
        2 => F::Rg8Uint,
        3 => F::R16Float,
        4 => F::Rgba8Unorm,
        5 => F::Rgba8UnormSrgb,
        6 => F::Bgra8Unorm,
        7 => F::Bgra8UnormSrgb,
        8 => F::Rgba16Float,
        9 => F::Rgba32Float,
        10 => F::Depth32Float,
        11 => F::R32Uint,
        12 => F::R32Float,
        13 => F::R32Sint,
        14 => F::Rg32Uint,
        15 => F::Rg32Float,
        16 => F::Rgba32Uint,
        17 => F::Rgba16Uint,
        18 => F::Rg8Unorm,
        19 => F::Rg16Float,
        20 => F::Rgb9e5Ufloat,
        21 => F::R8Uint,
        22 => F::R16Uint,
        23 => F::Rg16Uint,
        24 => F::Rgba8Uint,
        25 => F::Rgba8Snorm,
        26 => F::Rgb10a2Unorm,
        27 => F::Rg11b10Ufloat,
        28 => F::Depth24Plus,
        29 => F::Depth16Unorm,
        30 => F::Depth32FloatStencil8,
        31 => F::Stencil8,
        32 => F::R8Snorm,
        33 => F::Rg8Snorm,
        34 => F::Rgba16Sint,
        35 => F::Rgba32Sint,
        40 => F::Bc1RgbaUnorm,
        41 => F::Bc1RgbaUnormSrgb,
        42 => F::Bc3RgbaUnorm,
        43 => F::Bc3RgbaUnormSrgb,
        44 => F::Bc4RUnorm,
        45 => F::Bc5RgUnorm,
        46 => F::Bc6hRgbUfloat,
        47 => F::Bc7RgbaUnorm,
        48 => F::Bc7RgbaUnormSrgb,
        50 => F::Etc2Rgb8Unorm,
        51 => F::Etc2Rgb8UnormSrgb,
        52 => F::Etc2Rgba8Unorm,
        53 => F::Etc2Rgba8UnormSrgb,
        54 => F::EacR11Unorm,
        55 => F::EacRg11Unorm,
        60 => astc(B::B4x4, C::Unorm),
        61 => astc(B::B4x4, C::UnormSrgb),
        62 => astc(B::B6x6, C::Unorm),
        63 => astc(B::B6x6, C::UnormSrgb),
        64 => astc(B::B8x8, C::Unorm),
        65 => astc(B::B8x8, C::UnormSrgb),
        _ => return None,
    })
}

pub fn vertex_format(code: u32) -> Option<w::VertexFormat> {
    use w::VertexFormat as F;
    Some(match code {
        1 => F::Uint8x2,
        2 => F::Uint8x4,
        3 => F::Unorm8x2,
        4 => F::Unorm8x4,
        5 => F::Snorm8x4,
        6 => F::Uint16x2,
        7 => F::Uint16x4,
        8 => F::Unorm16x2,
        9 => F::Unorm16x4,
        10 => F::Snorm16x2,
        11 => F::Snorm16x4,
        12 => F::Float16x2,
        13 => F::Float16x4,
        14 => F::Float32,
        15 => F::Float32x2,
        16 => F::Float32x3,
        17 => F::Float32x4,
        18 => F::Uint32,
        19 => F::Uint32x2,
        20 => F::Uint32x3,
        21 => F::Uint32x4,
        22 => F::Sint32,
        23 => F::Sint32x2,
        24 => F::Sint32x4,
        25 => F::Unorm10_10_10_2,
        26 => F::Sint16x2,
        27 => F::Sint16x4,
        28 => F::Sint8x4,
        _ => return None,
    })
}

/// 0 to 7; anything else is no comparison at all.
pub fn compare(code: u32) -> Option<w::CompareFunction> {
    use w::CompareFunction as C;
    [C::Never, C::Less, C::Equal, C::LessEqual, C::Greater, C::NotEqual, C::GreaterEqual, C::Always].get(code as usize).copied()
}

pub fn dimension(code: u32) -> Option<w::TextureViewDimension> {
    use w::TextureViewDimension as D;
    [D::D2, D::D2Array, D::Cube, D::CubeArray, D::D3, D::D1].get(code as usize).copied()
}

pub fn aspect(code: u32) -> w::TextureAspect {
    [w::TextureAspect::All, w::TextureAspect::DepthOnly, w::TextureAspect::StencilOnly].get(code as usize).copied().unwrap_or_default()
}

pub fn address(code: u32) -> w::AddressMode {
    use w::AddressMode as A;
    [A::ClampToEdge, A::Repeat, A::MirrorRepeat, A::ClampToBorder].get(code as usize).copied().unwrap_or_default()
}

pub fn filter(code: u32) -> w::FilterMode {
    if code == 0 { w::FilterMode::Nearest } else { w::FilterMode::Linear }
}

pub fn cull(code: u32) -> Option<w::Face> {
    [None, Some(w::Face::Front), Some(w::Face::Back)].get(code as usize).copied().flatten()
}

pub fn topology(code: u32) -> w::PrimitiveTopology {
    use w::PrimitiveTopology as T;
    [T::TriangleList, T::TriangleStrip, T::LineList, T::LineStrip, T::PointList].get(code as usize).copied().unwrap_or_default()
}

pub fn blend_factor(code: u32) -> Option<w::BlendFactor> {
    use w::BlendFactor as B;
    [
        B::Zero, B::One, B::Src, B::OneMinusSrc, B::SrcAlpha, B::OneMinusSrcAlpha, B::Dst, B::OneMinusDst, B::DstAlpha, B::OneMinusDstAlpha,
        B::SrcAlphaSaturated, B::Constant, B::OneMinusConstant,
    ]
    .get(code as usize)
    .copied()
}

pub fn blend_operation(code: u32) -> Option<w::BlendOperation> {
    use w::BlendOperation as B;
    [B::Add, B::Subtract, B::ReverseSubtract, B::Min, B::Max].get(code as usize).copied()
}

pub fn stencil_operation(code: u32) -> Option<w::StencilOperation> {
    use w::StencilOperation as S;
    [S::Keep, S::Zero, S::Replace, S::Invert, S::IncrementClamp, S::DecrementClamp, S::IncrementWrap, S::DecrementWrap].get(code as usize).copied()
}

pub fn sample_type(code: u32) -> Option<w::TextureSampleType> {
    use w::TextureSampleType as T;
    [T::Float { filterable: true }, T::Float { filterable: false }, T::Depth, T::Sint, T::Uint].get(code as usize).copied()
}

pub fn access(code: u32) -> Option<w::StorageTextureAccess> {
    use w::StorageTextureAccess as A;
    [A::WriteOnly, A::ReadOnly, A::ReadWrite].get(code as usize).copied()
}

/// WebGPU's bits as they are. The two above them are for the trees of rays.
pub fn buffer_usages(bits: u32) -> w::BufferUsages {
    let mut usages = w::BufferUsages::empty();
    usages.buffer_usages_webgpu = w::wgt::BufferUsagesWebGPU::from_bits_retain(bits & 0x3fff_ffff);
    usages.set(w::BufferUsages::BLAS_INPUT, bits >> 30 & 1 != 0);
    usages.set(w::BufferUsages::TLAS_INPUT, bits >> 31 & 1 != 0);
    usages
}
/// 1 for vertices, 2 for fragments and 4 for compute.
pub fn stages(bits: u32) -> w::ShaderStages {
    let mut stages = w::ShaderStages::empty();
    for (at, stage) in [w::ShaderStages::VERTEX, w::ShaderStages::FRAGMENT, w::ShaderStages::COMPUTE].into_iter().enumerate() {
        stages.set(stage, bits >> at & 1 != 0);
    }
    stages
}
