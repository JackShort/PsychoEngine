//! Uncompressed containers are assembled here byte by byte. The four Basis
//! Universal files in `ktx/` were encoded once from `picture` below with the
//! Basis encoder of the imgio 0.2.0 crate (ETC1S at quality 255, UASTC at its
//! default level, the last one with Zstandard level 3) and are checked against
//! that picture, so they hold nothing but this synthetic image.
use super::*;
use std::io::Write;

const ETC1S: &[u8] = include_bytes!("ktx/etc1s.ktx2");
const ETC1S_ALPHA: &[u8] = include_bytes!("ktx/etc1s_alpha.ktx2");
const UASTC: &[u8] = include_bytes!("ktx/uastc.ktx2");
const UASTC_ALPHA_ZSTD: &[u8] = include_bytes!("ktx/uastc_alpha_zstd.ktx2");

/// Four flat quadrants. With `alpha` the lower left one is mostly transparent.
fn picture(width: u32, height: u32, alpha: bool) -> Vec<u8> {
    let mut out = vec![];
    for y in 0..height {
        for x in 0..width {
            out.extend(match (x < width / 2, y < height / 2) {
                (true, true) => [220, 40, 40, 255],
                (false, true) => [40, 200, 60, 255],
                (true, false) => [40, 60, 220, if alpha { 64 } else { 255 }],
                (false, false) => [230, 230, 230, 255],
            });
        }
    }
    out
}

#[derive(Clone)]
struct File {
    format: u32,
    size: (u32, u32),
    scheme: u32,
    level: Vec<u8>,
    inflated: usize,
    premultiplied: bool,
    orientation: Option<&'static str>,
}
impl File {
    fn new(format: u32, size: (u32, u32), level: &[u8]) -> Self {
        Self {
            format,
            size,
            scheme: NONE,
            level: level.to_vec(),
            inflated: level.len(),
            premultiplied: false,
            orientation: None,
        }
    }
    fn packed(mut self, scheme: u32) -> Self {
        self.level = match scheme {
            ZSTD => zstd(&self.level),
            _ => {
                let mut encoder =
                    flate2::write::ZlibEncoder::new(vec![], flate2::Compression::default());
                encoder.write_all(&self.level).unwrap();
                encoder.finish().unwrap()
            }
        };
        self.scheme = scheme;
        self
    }
    fn bytes(&self) -> Vec<u8> {
        let mut descriptor = vec![0u8; 44];
        descriptor[..4].copy_from_slice(&44u32.to_le_bytes());
        descriptor[8..10].copy_from_slice(&2u16.to_le_bytes());
        descriptor[10..12].copy_from_slice(&40u16.to_le_bytes());
        // RGBSDA colour model, BT.709 primaries, sRGB transfer.
        descriptor[12..16].copy_from_slice(&[1, 1, 2, self.premultiplied as u8]);
        let mut metadata = vec![];
        if let Some(value) = self.orientation {
            let entry = format!("KTXorientation\0{value}\0");
            metadata.extend((entry.len() as u32).to_le_bytes());
            metadata.extend(entry.bytes());
            metadata.resize(metadata.len().next_multiple_of(4), 0);
        }
        let at = HEADER + LEVEL;
        let data = at + descriptor.len() + metadata.len();
        let mut out = MAGIC.to_vec();
        for word in [self.format, 1, self.size.0, self.size.1, 0, 0, 1, 1, self.scheme] {
            out.extend(word.to_le_bytes());
        }
        for word in [at, descriptor.len(), at + descriptor.len(), metadata.len()] {
            out.extend((word as u32).to_le_bytes());
        }
        for long in [0, 0, data, self.level.len(), self.inflated] {
            out.extend((long as u64).to_le_bytes());
        }
        out.extend(descriptor);
        out.extend(metadata);
        out.extend(&self.level);
        out
    }
}
/// One Zstandard frame of raw blocks, which needs no encoder.
fn zstd(payload: &[u8]) -> Vec<u8> {
    let mut out = vec![0x28, 0xB5, 0x2F, 0xFD];
    // A single segment whose content size takes one byte, or two above 255.
    match u8::try_from(payload.len()) {
        Ok(length) => out.extend([0x20, length]),
        Err(_) => {
            out.push(0x60);
            out.extend((payload.len() as u16 - 256).to_le_bytes());
        }
    }
    let header = (payload.len() as u32) << 3 | 1;
    out.extend(&header.to_le_bytes()[..3]);
    out.extend(payload);
    out
}
fn message(bytes: &[u8]) -> String {
    format!("{:#}", rgba(bytes).err().expect("a malformed file was accepted"))
}
fn worst(image: &RgbaImage, expected: &[u8]) -> u8 {
    assert_eq!(image.as_raw().len(), expected.len());
    image
        .as_raw()
        .iter()
        .zip(expected)
        .map(|(a, b)| a.abs_diff(*b))
        .max()
        .unwrap()
}

#[test]
fn uncompressed_formats_and_both_deflaters_decode_to_the_same_pixels() {
    let source = picture(12, 8, true);
    let reorder = |slots: &[usize], width: usize| -> Vec<u8> {
        source
            .chunks_exact(4)
            .flat_map(|p| slots.iter().flat_map(move |s| [p[*s] ^ 0x5a, p[*s]].into_iter().skip(2 - width)))
            .collect()
    };
    let opaque: Vec<u8> = source.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2], 255]).collect();
    for (format, slots, width, expected) in [
        (37, &[0, 1, 2, 3][..], 1, &source),
        (43, &[0, 1, 2, 3], 1, &source),
        (44, &[2, 1, 0, 3], 1, &source),
        (91, &[0, 1, 2, 3], 2, &source),
        (23, &[0, 1, 2], 1, &opaque),
        (36, &[2, 1, 0], 1, &opaque),
        (84, &[0, 1, 2], 2, &opaque),
    ] {
        let file = File::new(format, (12, 8), &reorder(slots, width));
        for file in [file.clone(), file.clone().packed(ZSTD), file.packed(ZLIB)] {
            let image = rgba(&file.bytes()).unwrap();
            assert_eq!((image.width(), image.height()), (12, 8));
            assert_eq!(image.as_raw(), expected, "format {format} scheme {}", file.scheme);
        }
    }
    // One channel is a grey image, as it is for a greyscale PNG.
    let grey = rgba(&File::new(9, (2, 1), &[10, 200]).bytes()).unwrap();
    assert_eq!(grey.as_raw(), &[10, 10, 10, 255, 200, 200, 200, 255]);
    crate::register_host();
    // The public texture decoder recognises the container by its signature.
    let file = File::new(37, (12, 8), &source).bytes();
    assert_eq!(engine::surfaces::rgba(&file).unwrap().as_raw(), &source);
    // A version 1 container is named, not left to the image format sniffers.
    let mut old = file.clone();
    old[5..7].copy_from_slice(b"11");
    let error = format!("{:#}", engine::surfaces::rgba(&old).err().unwrap());
    assert!(error.contains("KTX version 1 textures are not supported"), "{error}");
}

#[test]
fn orientation_premultiplied_alpha_and_two_channel_normals_are_normalised() {
    let rows = [[1u8, 2, 3, 255], [4, 5, 6, 255], [7, 8, 9, 255], [10, 11, 12, 255]].concat();
    let mut file = File::new(37, (2, 2), &rows);
    file.orientation = Some("ru");
    assert_eq!(rgba(&file.bytes()).unwrap().as_raw(), &[rows[8..].to_vec(), rows[..8].to_vec()].concat());
    file.orientation = Some("ld");
    assert_eq!(
        rgba(&file.bytes()).unwrap().as_raw(),
        &[&rows[4..8], &rows[..4], &rows[12..], &rows[8..12]].concat()
    );
    file.orientation = Some("rd");
    assert_eq!(rgba(&file.bytes()).unwrap().as_raw(), &rows);

    let mut file = File::new(37, (3, 1), &[100, 50, 0, 128, 9, 9, 9, 0, 7, 8, 9, 255]);
    file.premultiplied = true;
    assert_eq!(
        rgba(&file.bytes()).unwrap().as_raw(),
        &[199, 100, 0, 128, 9, 9, 9, 0, 7, 8, 9, 255]
    );

    // A flat normal, one tilted along X, and one outside the unit disc.
    let normals = rgba(&File::new(16, (3, 1), &[128, 128, 230, 128, 255, 255]).bytes()).unwrap();
    assert_eq!(normals.as_raw(), &[128, 128, 255, 255, 230, 128, 203, 255, 255, 255, 128, 255]);
}

#[test]
fn basis_universal_files_decode_close_to_the_source_picture() {
    for (name, file, size, alpha, tolerance) in [
        ("ETC1S", ETC1S, (16, 16), false, 8),
        ("ETC1S with alpha", ETC1S_ALPHA, (16, 16), true, 8),
        ("UASTC", UASTC, (16, 16), false, 0),
        ("UASTC with alpha and Zstandard", UASTC_ALPHA_ZSTD, (12, 8), true, 0),
    ] {
        let image = rgba(file).unwrap();
        assert_eq!((image.width(), image.height()), size, "{name}");
        let error = worst(&image, &picture(size.0, size.1, alpha));
        assert!(error <= tolerance, "{name}: channel error {error}");
    }
    // A red-green ETC1S layout keeps Y in the alpha slice.
    let head = header(ETC1S_ALPHA).unwrap();
    assert_eq!((head.model, head.channels.as_slice()), (163, &[0, 15][..]));
    let descriptor = u32::from_le_bytes(ETC1S_ALPHA[48..52].try_into().unwrap()) as usize;
    let mut file = ETC1S_ALPHA.to_vec();
    file[descriptor + 28 + 3] = 3;
    file[descriptor + 44 + 3] = 4;
    let image = rgba(&file).unwrap();
    let plain = rgba(ETC1S_ALPHA).unwrap();
    for (pixel, source) in image.pixels().zip(plain.pixels()) {
        assert_eq!((pixel[0], pixel[1], pixel[3]), (source[0], source[3], 255));
    }
}

#[test]
fn malformed_containers_are_rejected_with_a_reason() {
    let source = picture(4, 4, false);
    let good = File::new(37, (4, 4), &source);
    assert!(rgba(&good.bytes()).is_ok());
    let field = |at: usize, value: u32| {
        let mut bytes = good.bytes();
        bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
        bytes
    };
    let long = |at: usize, value: u64| {
        let mut bytes = good.bytes();
        bytes[at..at + 8].copy_from_slice(&value.to_le_bytes());
        bytes
    };
    for (bytes, expected) in [
        (good.bytes()[..60].to_vec(), "truncated KTX2 file"),
        (field(20, 0), "outside 1 to 16384"),
        (field(20, 16385), "outside 1 to 16384"),
        (field(24, 1 << 31), "outside 1 to 16384"),
        (field(24, 0), "two-dimensional"),
        (field(28, 2), "two-dimensional"),
        (field(32, 3), "array textures"),
        (field(36, 6), "cube maps"),
        (field(40, 4), "invalid KTX2 level count"),
        (field(40, u32::MAX), "invalid KTX2 level count"),
        (field(52, u32::MAX), "data format descriptor lies outside the file"),
        (field(60, 1 << 20), "metadata lies outside the file"),
        (long(72, u64::MAX), "global data lies outside the file"),
        (long(80, 16), "overlaps the header"),
        (long(80, 1 << 40), "level lies outside the file"),
        (long(88, 65), "level lies outside the file"),
        (long(88, 60), "does not match the texture"),
        (field(44, 1), "scheme 1 is not supported"),
        (field(44, 9), "scheme 9 is not supported"),
        // BC7 and other GPU block formats are named rather than misread.
        (field(12, 145), "vkFormat 145"),
        (field(12, 97), "vkFormat 97"),
        (field(12, 0), "colour model 1"),
    ] {
        let text = message(&bytes);
        assert!(text.contains(expected), "{expected}: {text}");
    }
    // A width that the level cannot cover, with and without a deflater.
    let mut wide = good.clone();
    wide.size = (8192, 8192);
    assert!(message(&wide.bytes()).contains("does not match the texture"));
    for scheme in [ZSTD, ZLIB] {
        let mut file = good.clone().packed(scheme);
        file.inflated += 4;
        assert!(message(&file.bytes()).contains("does not match the texture"));
        // The level claims the right size but inflates to more, or to less.
        let mut long = File::new(37, (4, 4), &[source.clone(), vec![0; 4]].concat()).packed(scheme);
        long.inflated = 64;
        assert!(message(&long.bytes()).contains("does not inflate to the size"));
        let mut short = File::new(37, (4, 4), &source[..60]).packed(scheme);
        short.inflated = 64;
        assert!(message(&short.bytes()).contains("does not inflate to the size"));
        let mut broken = good.clone().packed(scheme);
        broken.level.truncate(5);
        let text = message(&broken.bytes());
        assert!(text.contains("invalid") || text.contains("does not inflate"), "{text}");
    }
    // Sixteen-bit RGBA at 16K would pass the edge limit alone (2 GiB > 1 GiB decode limit).
    let mut huge = File::new(91, (16384, 16384), &[]);
    huge.inflated = 16384 * 16384 * 8;
    assert!(message(&huge.bytes()).contains("1024 MiB decode budget"));
    // Basis Universal data with the wrong container fields.
    let mut video = UASTC.to_vec();
    video[44..48].copy_from_slice(&3u32.to_le_bytes());
    assert!(message(&video).contains("not valid for Basis Universal"));
    let mut short = UASTC.to_vec();
    short.truncate(UASTC.len() - 16);
    assert!(message(&short).contains("level lies outside the file"));
    let mut size = UASTC.to_vec();
    size[20..24].copy_from_slice(&20u32.to_le_bytes());
    assert!(message(&size).contains("does not match the texture"));
    let mut cut = ETC1S.to_vec();
    cut.truncate(200);
    assert!(rgba(&cut).is_err());
}

#[test]
fn damaged_files_return_errors_without_panicking() {
    let source = picture(12, 8, true);
    let raw = File::new(37, (12, 8), &source);
    let files = [
        ETC1S.to_vec(),
        ETC1S_ALPHA.to_vec(),
        UASTC.to_vec(),
        UASTC_ALPHA_ZSTD.to_vec(),
        raw.bytes(),
        raw.clone().packed(ZSTD).bytes(),
        raw.packed(ZLIB).bytes(),
    ];
    let mut seed = 0x9e37_79b9_7f4a_7c15u64;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed as usize
    };
    let mut accepted = 0;
    for file in &files {
        for round in 0..3000 {
            let mut copy = file.clone();
            match round % 4 {
                0 => {
                    let at = next() % copy.len();
                    copy[at] = next() as u8;
                }
                1 => {
                    for _ in 0..1 + next() % 6 {
                        let at = next() % copy.len();
                        copy[at] ^= 1 << (next() % 8);
                    }
                }
                2 => copy.truncate(next() % copy.len()),
                // The header and index hold every size and offset.
                _ => {
                    let at = next() % copy.len().min(HEADER + LEVEL + 60);
                    copy[at] = [0, 1, 0x7f, 0x80, 0xff][next() % 5];
                }
            }
            if let Ok(image) = rgba(&copy) {
                assert!(image.width() <= MAX_EDGE && image.height() <= MAX_EDGE);
                accepted += 1;
            }
        }
    }
    // Damage to pixel data still decodes. Damage to the structure must not.
    assert!((1..files.len() * 3000).contains(&accepted));
}
