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
    for n in [256, 500, 960, 1536, 4096] {
        assert!(maps::edge(&json!({"textureEdge":n}), "stone").is_err());
    }
    assert!(maps::edge(&json!({"materials":{"skin":{"textureEdge":"1K"}}}), "skin").is_err());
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
    assert!(material::prepare(&raw).is_err());
    let streamed = material::prepare(tiles[3].bytes).unwrap();
    let (slot, edge, bits, pyramid) = material::pyramid(&streamed).unwrap();
    assert_eq!((slot, edge, bits), (0, 1024, flags));
    assert_eq!(pyramid.len(), material::detail::paired_bytes(1024));
    assert!(material::pyramid(&streamed[..streamed.len() - 4]).is_err());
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
