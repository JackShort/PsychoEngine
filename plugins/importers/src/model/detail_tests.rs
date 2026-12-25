//! Material imports retain a conventional stack in the exact same format.
//! Synthetic inputs here contain no external assets.
use super::*;
use image::{Rgba, RgbaImage};

#[test]
fn edges_are_opt_in_and_addressable_per_named_material() {
    let settings = json!({
        "textureEdge":1024,
        "materials":{"skin":{"textureEdge":2048},"button":{"textureEdge":512},"strap":{"cutoff":0.6}}
    });
    assert_eq!(maps::edge(&json!({}), "stone").unwrap(), 512);
    assert_eq!(maps::edge(&settings, "button").unwrap(), 512);
    assert_eq!(maps::edge(&settings, "skin").unwrap(), 2048);
    assert_eq!(maps::edge(&settings, "strap").unwrap(), 1024);
    assert_eq!(maps::edge(&settings, "other").unwrap(), 1024);
    assert_eq!(maps::edge(&json!({"textureEdge":4096}), "stone").unwrap(), 4096);
    assert_eq!(maps::edge(&json!({"textureEdge":8192}), "stone").unwrap(), 8192);
    for n in [256, 500, 960, 1536, 16384] {
        assert!(maps::edge(&json!({"textureEdge":n}), "stone").is_err());
    }
    assert!(maps::edge(&json!({"materials":{"skin":{"textureEdge":"1K"}}}), "skin").is_err());
    for n in [512u32, 1024, 2048, 4096, 8192] {
        assert_eq!(maps::skin_map_edge(&json!({"skinMapEdge": n}), "skin").unwrap(), n);
    }
    assert!(maps::skin_map_edge(&json!({"skinMapEdge": 16384}), "skin").is_err());
}

#[test]
fn masked_pair_preserves_legacy_packets_and_prepares_one_complete_stream() {
    let image = RgbaImage::from_fn(1500, 31, |x, y| {
        let coverage = if x % 48 >= 13 { 255 } else { 0 };
        Rgba([x as u8, (x / 4 + y) as u8, 12, coverage])
    });
    let mut png = vec![];
    image::codecs::png::PngEncoder::new(&mut png)
        .write_image(image.as_raw(), 1500, 31, image::ExtendedColorType::Rgba8)
        .unwrap();
    let make = |edge: u32| {
        let mut source = Source::default();
        let settings = json!({"textureEdge":edge});
        let (map, fallback) = maps::load(&mut source, &settings, "leaf", |s| {
            let data = surfaces::Maps {
                color: Some(s.decode(&png)?),
                ..Default::default()
            };
            Ok(maps::Textures {
                data,
                alpha: true,
                ..Default::default()
            })
        })
        .unwrap();
        let finish = map
            .cook(&mut source, Finish::default(), &settings, "leaf", fallback)
            .unwrap();
        assert_eq!(finish.texture, Some(0));
        (finish.average, source.maps.remove(0))
    };
    let (old_color, old) = make(512);
    let (new_color, raw) = make(1024);
    assert_eq!(new_color, old_color);
    assert!(raw.starts_with(&old));
    let mut tiles = material::parse(&raw).unwrap();
    assert_eq!(material::detail::stack(&tiles).unwrap(), Some(1024));
    let flags = tiles[0].flags;
    assert!(flags & material::ALPHA != 0);
    assert!(flags & material::MODEL != 0);
    use material::block::Format;
    assert!(material::prepare(&raw, Format::Rgba8, None).is_err());
    let streamed = material::prepare(tiles[3].bytes, Format::Rgba8, None).unwrap();
    let packet = material::prepared(&streamed).unwrap();
    let material::PreparedHeader { slot, edge, flags: bits, .. } = packet.head;
    let pyramid = packet.levels;
    assert_eq!((slot, edge, bits), (0, 1024, flags));
    assert_eq!(pyramid.len(), material::detail::paired_bytes(1024));
    assert!(material::prepared(&streamed[..streamed.len() - 4]).is_err());
    // In the renderer's block format each level holds what an upload of the
    // plain texels would have encoded, and the small colour copy is the same.
    for format in [Format::Bc7, Format::Astc4x4, Format::Etc2Rgba8] {
        let raw = material::prepare(tiles[3].bytes, format, None).unwrap();
        let blocks = material::prepared(&raw).unwrap();
        assert_eq!((blocks.head.slot, blocks.head.edge, blocks.head.flags, blocks.head.format), (0, 1024, flags, format));
        assert_eq!(blocks.levels.len(), material::detail::paired_bc7_bytes(1024));
        assert_eq!(blocks.albedo(), packet.albedo());
        let mut levels = vec![];
        packet.levels(|map, side, texels| levels.push((map, side, format.encode(texels, side, side).unwrap())));
        assert_eq!(levels.len(), 22);
        let mut at = 0;
        blocks.levels(|map, side, data| {
            assert!((map, side, data) == (levels[at].0, levels[at].1, &levels[at].2[..]));
            at += 1;
        });
        assert_eq!(at, 22);
        assert!(material::prepared(&raw[..raw.len() - 4]).is_err());
        // More threads change the time, never the bytes.
        for threads in [2, 3, 8] {
            assert!(material::prepare_on(tiles[3].bytes, format, None, threads).unwrap() == raw, "{format:?} {threads}");
        }
    }
    assert!(material::detail::stack(&tiles[..2]).is_err());
    tiles.swap(0, 1);
    assert!(material::detail::stack(&tiles).is_err());
    tiles.swap(0, 1);
    tiles[3].slot = 7;
    assert!(material::detail::stack(&tiles).is_err());
    tiles[3].slot = 0;
    tiles[2].flags = 0;
    assert!(material::detail::stack(&tiles).is_err());
    let mut report = Value::Null;
    maps::report_detail(&[raw], &mut report).unwrap();
    assert_eq!(report["textureDetail"]["gpuBytes"], 11184808);
}

/// A virtual map keeps the conventional packets byte for byte and adds
/// bordered tiles for every level above 512, cut from the same planes.
#[test]
fn virtual_pair_keeps_legacy_packets_and_cuts_bordered_tiles() {
    let n = 1024;
    let image = RgbaImage::from_fn(n, n, |x, y| Rgba([(x / 4) as u8, (y / 4) as u8, ((x ^ y) & 255) as u8, 255]));
    let mut png = vec![];
    image::codecs::png::PngEncoder::new(&mut png)
        .write_image(image.as_raw(), n, n, image::ExtendedColorType::Rgba8)
        .unwrap();
    let make = |settings: Value| {
        let mut source = Source::default();
        let (map, fallback) = maps::load(&mut source, &settings, "rock", |s| {
            let data = surfaces::Maps { color: Some(s.decode(&png)?), ..Default::default() };
            Ok(maps::Textures { data, ..Default::default() })
        })
        .unwrap();
        map.cook(&mut source, Finish::default(), &settings, "rock", fallback).unwrap();
        source.maps.remove(0)
    };
    let old = make(json!({}));
    let raw = make(json!({"textureEdge":1024,"materials":{"rock":{"virtual":true}}}));
    assert!(raw.starts_with(&old));
    let tiles = material::parse(&raw).unwrap();
    assert_eq!(tiles.len(), 3);
    assert_eq!(material::detail::stack(&tiles).unwrap(), None);
    let pages = material::tiled::stream_pages(&raw).unwrap();
    assert_eq!(material::tiled::check_pages(&pages, tiles[0].flags).unwrap(), Some(1024));
    assert_eq!(pages.len(), 4);
    // Decode two neighbouring tiles. The right border of one is the first
    // content column of the next, within JPEG error, and both match the source.
    use material::tiled::{BORDER, SLOT, TILE};
    let (left, _) = pages[0].decode(0).unwrap();
    let (right, response) = pages[0].decode(1).unwrap();
    let texel = |m: &[u8], x: u32, y: u32| m[((y * SLOT + x) * 4) as usize] as i32;
    let mut worst = 0;
    for y in BORDER..BORDER + TILE {
        for k in 0..BORDER {
            worst = worst.max((texel(&left, BORDER + TILE + k, y) - texel(&right, BORDER + k, y)).abs());
            worst = worst.max((texel(&right, k, y) - texel(&left, TILE + k, y)).abs());
        }
        // Tile 1 starts at source column 128: red is x / 4.
        worst = worst.max((texel(&right, BORDER + 8, y) - (TILE + 8) as i32 / 4).abs());
    }
    assert!(worst <= 6, "border differs by {worst}");
    // Opaque, flat normal and the model's unit roughness factor.
    assert!(left.chunks_exact(4).all(|p| p[3] == 255));
    assert!(response.chunks_exact(4).all(|p| p[0].abs_diff(128) <= 2 && p[1].abs_diff(128) <= 2));
    // Prepared for the GPU: two tiles in BC7 and the whole mask in RGBA8.
    use art::material::block::Format;
    let packet = material::tiled::prepare(pages[3].bytes, 0b1000_0001, Format::Bc7).unwrap();
    let ready = material::tiled::prepared(&packet).unwrap();
    let placed: Vec<_> = ready.tiles().map(|(x, y, c, r)| (x, y, c.len(), r.len())).collect();
    assert_eq!(placed, [(4, 4, 18496, 18496), (7, 5, 18496, 18496)]);
    assert!(material::tiled::prepared(&packet[..packet.len() - 1]).is_err());
    let all = material::tiled::prepare(pages[0].bytes, u32::MAX, Format::Rgba8).unwrap();
    assert_eq!(material::tiled::prepared(&all).unwrap().tiles().count(), 16);
    let mut report = Value::Null;
    maps::report_detail(&[raw], &mut report).unwrap();
    assert_eq!(report["virtualTexture"]["layers"][0]["edge"], 1024);
    assert_eq!(report["textureDetail"]["layers"][0]["virtual"], true);
    assert_eq!(report["textureDetail"]["gpuBytes"], 0);
    // Alpha-blended materials also stream through the virtual tile cache at 4096/8192.
    assert_eq!(surfaces::virtual_edge(&json!({}), 4096, 4096, material::ALPHA | material::MODEL), Some(4096));
    assert_eq!(surfaces::virtual_edge(&json!({}), 8192, 8192, material::ALPHA | material::MODEL), Some(8192));
    assert_eq!(surfaces::virtual_edge(&json!({}), 4096, 3000, 0), Some(2048));
    assert_eq!(surfaces::virtual_edge(&json!({}), 2048, 4096, 0), None);
    assert_eq!(surfaces::virtual_edge(&json!({"virtual":true}), 2048, 4096, 0), Some(2048));
}

#[test]
fn a_virtual_colour_map_carries_its_relief_map_into_tiles_of_the_same_grid() {
    let png = |n: u32, f: &dyn Fn(u32, u32) -> [u8; 4]| {
        let image = RgbaImage::from_fn(n, n, |x, y| Rgba(f(x, y)));
        let mut out = vec![];
        image::codecs::png::PngEncoder::new(&mut out).write_image(image.as_raw(), n, n, image::ExtendedColorType::Rgba8).unwrap();
        out
    };
    let colour = png(1024, &|x, y| [(x / 4) as u8, (y / 4) as u8, 90, 255]);
    // A slope across x with a ridge every 64 texels.
    let ridge = |x: u32, y: u32| ((x % 256) as f32 * 0.6 + if x % 64 < 3 { 90. } else { 0. } + (y % 7) as f32) as u8;
    let make = |height: &[u8]| {
        let mut source = Source::default();
        let settings = json!({"textureEdge":1024,"virtual":true});
        let (map, fallback) = maps::load(&mut source, &settings, "rock", |s| {
            let data = surfaces::Maps { color: Some(s.decode(&colour)?), ..Default::default() };
            Ok(maps::Textures { data, height: Some(s.decode(height)?), ..Default::default() })
        })
        .unwrap();
        map.cook(&mut source, Finish::default(), &settings, "rock", fallback).unwrap();
        source.maps
    };
    let maps = make(&png(1024, &|x, y| [ridge(x, y), 0, 0, 255]));
    assert_eq!(maps.len(), 2);
    let relief = material::tiled::stream_pages(&maps[1]).unwrap();
    let flags = material::parse(&maps[1]).unwrap()[0].flags;
    assert_eq!(material::tiled::check_pages(&relief, flags).unwrap(), Some(1024));
    assert!(relief.iter().all(|p| p.layout == material::tiled::RELIEF_PLANES));
    // Height comes back from its own plane within JPEG error, in the same
    // place on the same grid as the colour map's tiles.
    use material::tiled::{BORDER, SLOT, TILE};
    let colours = material::tiled::stream_pages(&maps[0]).unwrap();
    assert_eq!(colours.iter().map(|p| (p.level, p.x, p.y)).collect::<Vec<_>>(), relief.iter().map(|p| (p.level, p.x, p.y)).collect::<Vec<_>>());
    let (color, response) = relief[1].decode(5).unwrap();
    let (tx, ty) = (relief[1].x * relief[1].side + 1, relief[1].y * relief[1].side + 1);
    let mut worst = 0;
    for y in BORDER..BORDER + TILE {
        for x in BORDER..BORDER + TILE {
            let source = ridge(tx * TILE + x - BORDER, ty * TILE + y - BORDER) as i32;
            worst = worst.max((color[((y * SLOT + x) * 4 + 3) as usize] as i32 - source).abs());
        }
    }
    assert!(worst <= 12, "height differs by {worst}");
    assert!(response.chunks_exact(4).all(|p| p[3] == 255));
    let mut report = Value::Null;
    maps::report_detail(&maps, &mut report).unwrap();
    assert_eq!(report["virtualTexture"]["layers"].as_array().unwrap().len(), 2);
    // A relief map no larger than the array keeps the array alone.
    let small = make(&png(512, &|x, y| [ridge(x, y), 0, 0, 255]));
    assert!(material::tiled::stream_pages(&small[1]).unwrap().is_empty());
    assert_eq!(material::parse(&small[1]).unwrap().len(), material::EDGES.len());
}

#[test]
fn a_second_layers_mask_streams_under_a_virtual_colour_map_in_the_colours_tiles() {
    let png = |n: u32, f: &dyn Fn(u32, u32) -> [u8; 4]| {
        let image = RgbaImage::from_fn(n, n, |x, y| Rgba(f(x, y)));
        let mut out = vec![];
        image::codecs::png::PngEncoder::new(&mut out).write_image(image.as_raw(), n, n, image::ExtendedColorType::Rgba8).unwrap();
        out
    };
    let colour = png(1024, &|x, y| [(x / 4) as u8, (y / 4) as u8, 90, 255]);
    // Moss bands across y, a different phase in each 128-texel column, so a
    // tile read from the wrong place shows.
    let cover = |x: u32, y: u32| 0.5 + 0.5 * (std::f32::consts::TAU * (y as f32 + (x / 128) as f32 * 9.) / 64.).sin();
    let mask = RgbaImage::from_fn(1024, 1024, |x, y| Rgba([(cover(x, y) * 255.).round() as u8, 0, 0, 255]));
    let mut source = Source::default();
    let settings = json!({"textureEdge":1024,"virtual":true});
    let (map, fallback) = maps::load(&mut source, &settings, "wall", |s| {
        let data = surfaces::Maps { color: Some(s.decode(&colour)?), ..Default::default() };
        let moss = surfaces::Maps { color: Some(RgbaImage::from_pixel(64, 64, Rgba([40, 120, 30, 255]))), ..Default::default() };
        let layer = maps::Second { maps: moss, roughness: 0.9, metallic: 0., mask: mask.clone(), height: None, sharpness: 0.5 };
        Ok(maps::Textures { data, layer: Some(layer), ..Default::default() })
    })
    .unwrap();
    map.cook(&mut source, Finish::default(), &settings, "wall", fallback).unwrap();
    // Colour, relief and the second layer. The layer keeps its arrays.
    let maps = source.maps;
    assert_eq!(maps.len(), 3);
    assert!(material::tiled::stream_pages(&maps[2]).unwrap().is_empty());
    let relief = material::tiled::stream_pages(&maps[1]).unwrap();
    let colours = material::tiled::stream_pages(&maps[0]).unwrap();
    assert_eq!(colours.iter().map(|p| (p.level, p.x, p.y)).collect::<Vec<_>>(), relief.iter().map(|p| (p.level, p.x, p.y)).collect::<Vec<_>>());
    // Each finest tile's green holds the square root of the mask at its own
    // texels, as relief::texel stores it, within JPEG error.
    use material::tiled::{BORDER, SLOT, TILE};
    let mut checked = 0;
    for page in relief.iter().filter(|p| p.level == 0) {
        for i in [0, page.count() - 1] {
            let (color, _) = page.decode(i).unwrap();
            let (tx, ty) = (page.x * page.side + i % page.side, page.y * page.side + i / page.side);
            let mut worst = 0f32;
            for y in BORDER..BORDER + TILE {
                for x in BORDER..BORDER + TILE {
                    let want = cover(tx * TILE + x - BORDER, ty * TILE + y - BORDER).sqrt() * 255.;
                    let got = color[((y * SLOT + x) * 4 + 1) as usize] as f32;
                    worst = worst.max((got - want).abs());
                }
            }
            assert!(worst <= 14., "tile {tx},{ty}: mask differs by {worst}");
            checked += 1;
        }
    }
    assert_eq!(checked, 8);
}

#[test]
fn virtual_cutouts_keep_their_covered_area_and_emissive_maps_follow_their_colour() {
    let png = |n: u32, f: &dyn Fn(u32, u32) -> [u8; 4]| {
        let image = RgbaImage::from_fn(n, n, |x, y| Rgba(f(x, y)));
        let mut out = vec![];
        image::codecs::png::PngEncoder::new(&mut out).write_image(image.as_raw(), n, n, image::ExtendedColorType::Rgba8).unwrap();
        out
    };
    // Leaves: discs with thin stalks, opaque inside, soft at the rim.
    let n = 2048;
    let card = png(n, &|x, y| {
        let (cx, cy) = ((x % 256) as f32 - 128., (y % 256) as f32 - 128.);
        let disc = (90. - (cx * cx + cy * cy).sqrt()).clamp(0., 6.) / 6.;
        let stalk = if cx.abs() < 1.5 && cy > 0. { 1. } else { 0. };
        [60, 140, 40, (disc.max(stalk) * 255.) as u8]
    });
    let glow = png(n, &|x, y| [((x ^ y) & 255) as u8, 30, 200, 255]);
    let mut source = Source::default();
    let settings = json!({"textureEdge":2048,"virtual":true});
    let (map, fallback) = maps::load(&mut source, &settings, "leaves", |s| {
        let data = surfaces::Maps { color: Some(s.decode(&card)?), ..Default::default() };
        Ok(maps::Textures { data, alpha: true, emissive: Some(s.decode(&glow)?), ..Default::default() })
    })
    .unwrap();
    map.cook(&mut source, Finish::default(), &settings, "leaves", fallback).unwrap();
    let tiles = material::parse(&source.maps[0]).unwrap();
    assert_ne!(tiles[0].flags & material::CUTOUT, 0);
    let pages = material::tiled::stream_pages(&source.maps[0]).unwrap();
    assert_eq!(material::tiled::check_pages(&pages, tiles[0].flags).unwrap(), Some(2048));
    // The share of texel centres at or over half opacity, per level, over
    // the tiles' own texels.
    use material::tiled::{BORDER, SLOT, TILE};
    let mut share = [(0u64, 0u64); 2];
    for page in &pages {
        for i in 0..page.count() {
            let (color, _) = page.decode(i).unwrap();
            for y in BORDER..BORDER + TILE {
                for x in BORDER..BORDER + TILE {
                    let s = &mut share[page.level as usize];
                    s.0 += (color[((y * SLOT + x) * 4 + 3) as usize] >= 128) as u64;
                    s.1 += 1;
                }
            }
        }
    }
    let [fine, coarse] = share.map(|(k, n)| k as f64 / n as f64);
    assert!(fine > 0.3 && (fine - coarse).abs() < 0.005, "covered {fine} then {coarse}");
    // The emissive map streams beside its colour map at the same edge.
    let emissive = material::tiled::stream_pages(&source.maps[1]).unwrap();
    let flags = material::parse(&source.maps[1]).unwrap()[0].flags;
    assert_eq!(material::tiled::check_pages(&emissive, flags).unwrap(), Some(2048));
    // Both alpha-blended and cutout materials stream virtual tiles at 4096 and 8192.
    assert_eq!(surfaces::virtual_edge(&json!({}), 4096, 4096, material::ALPHA | material::MODEL), Some(4096));
    assert_eq!(surfaces::virtual_edge(&json!({}), 8192, 8192, material::ALPHA | material::MODEL), Some(8192));
    assert_eq!(surfaces::virtual_edge(&json!({}), 4096, 4096, material::ALPHA | material::CUTOUT | material::MODEL), Some(4096));
}

/// Materials that share images are encoded once. What one of them changes must
/// still show, whichever came before it.
#[test]
fn materials_in_a_row_get_what_each_would_get_alone() {
    let image = |seed: u32| RgbaImage::from_fn(1024, 1024, |x, y| Rgba([(x / 4 + seed) as u8, (y / 4) as u8, ((x ^ y) / 8) as u8, 255]));
    let cook = |source: &mut Source, name: &str, change: &str, flip: bool| {
        let seed = |what: &str| if what == change { 40 } else { 0 };
        let settings = json!({"textureEdge":1024,"virtual":true,"flipGreen":flip});
        let (map, fallback) = maps::load(source, &settings, name, |s| {
            let read = |seed: u32| image::imageops::resize(&image(seed), s.image_edge, s.image_edge, image::imageops::FilterType::Triangle);
            let data = surfaces::Maps { color: Some(read(seed("color"))), ao: Some(read(seed("occlusion"))), ..Default::default() };
            Ok(maps::Textures { data, height: Some(read(seed("height"))), ..Default::default() })
        })
        .unwrap();
        let finish = map.cook(source, Finish::default(), &settings, name, fallback).unwrap();
        [finish.texture, finish.relief_map].map(|t| source.maps[t.unwrap() as usize].clone())
    };
    let mut row = Source::default();
    let mut all = std::collections::BTreeSet::new();
    let list = [("a", "", false), ("b", "", false), ("c", "height", false), ("d", "occlusion", false), ("e", "color", false), ("f", "color", true)];
    for (name, change, flip) in list {
        let here = cook(&mut row, name, change, flip);
        assert!(here == cook(&mut Source::default(), name, change, flip), "{name} {change} {flip}");
        all.insert(here);
    }
    assert_eq!(all.len(), 5);
    let tiles = material::tiled::stream_pages(all.first().unwrap()[1].as_slice()).unwrap();
    assert!(!tiles.is_empty(), "the relief has tiles");
}

/// Images that several materials share are read side by side before the first
/// one asks. That gives the same model as reading each when it is needed.
#[test]
fn shared_images_read_ahead_give_the_same_model() {
    let file = |edges: [u32; 3], broken: bool| {
        let (mut doc, mut data) = animated_panel(true);
        let pictures = edges.map(|n| {
            let image = RgbaImage::from_fn(n, n, |x, y| Rgba([(x * 255 / n) as u8, (y * 255 / n) as u8, ((x ^ y) / 5) as u8, 255]));
            let mut png = vec![];
            image::codecs::png::PngEncoder::new(&mut png).write_image(image.as_raw(), n, n, image::ExtendedColorType::Rgba8).unwrap();
            if broken {
                png.truncate(png.len() / 2);
            }
            png
        });
        for (i, png) in pictures.iter().enumerate() {
            let view = doc["images"][i]["bufferView"].as_u64().unwrap() as usize;
            doc["bufferViews"][view]["byteOffset"] = json!(data.len());
            doc["bufferViews"][view]["byteLength"] = json!(png.len());
            data.extend(png);
        }
        doc["buffers"][0]["byteLength"] = json!(data.len());
        // A second material wears the same images in another way.
        let mut other = doc["materials"][0].clone();
        other["name"] = json!("worn");
        other["normalTexture"]["scale"] = json!(0.5);
        doc["materials"].as_array_mut().unwrap().push(other);
        let mut again = doc["meshes"][0]["primitives"][0].clone();
        again["material"] = json!(1);
        doc["meshes"][0]["primitives"].as_array_mut().unwrap().push(again);
        glb((doc, data))
    };
    for (edge, edges) in [(1024, [1200, 700, 2]), (512, [600, 512, 2])] {
        let bytes = file(edges, false);
        let ahead = convert("panel.glb", &bytes, &json!({"textureEdge":edge})).unwrap();
        // With a setting for one material nothing is read ahead.
        let each = convert("panel.glb", &bytes, &json!({"textureEdge":edge,"materials":{"alloy":{"textureEdge":edge}}})).unwrap();
        assert!(ahead.maps.len() > 3 && ahead.maps == each.maps, "{edge} {edges:?}");
    }
    assert!(convert("panel.glb", &file([64, 64, 64], true), &json!({})).is_err());
}
