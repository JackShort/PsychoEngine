use super::*;
use crate::kernel::{
    check::fixtures::{block, model, part},
    glb::{Dressing, Maps, Severity, validate, write_with},
    model::Model,
};
use glam::Vec3;

/// A picture of one side, with a colour for each texel.
fn picture(edge: u32, at: impl Fn(u32, u32) -> [u8; 4]) -> Vec<u8> {
    let rgba = (0..edge * edge).flat_map(|i| at(i % edge, i / edge)).collect();
    crate::kernel::preview::Picture { width: edge, height: edge, rgba }.png().unwrap()
}
/// Each side of a block on a square of its own, a quarter of the image wide.
fn sides() -> Vec<[[f32; 2]; 3]> {
    (0..12)
        .map(|t| {
            let (x, y) = ((t / 2 % 4) as f32 * 0.25, (t / 8) as f32 * 0.25);
            let c = [[x, y], [x, y + 0.25], [x + 0.25, y + 0.25], [x + 0.25, y]];
            if t % 2 == 0 { [c[0], c[1], c[2]] } else { [c[0], c[2], c[3]] }
        })
        .collect()
}
fn textured(m: &Model, uvs: Vec<[[f32; 2]; 3]>, maps: Maps, textures: Vec<Vec<u8>>) -> Parcel {
    let dressing = Dressing { portable: true, uvs: (0..m.parts.len()).map(|i| (i, uvs.clone())).collect(), textures, maps: [(0, maps)].into(), ..Dressing::default() };
    Parcel::open(&write_with(m, &dressing).unwrap()).unwrap()
}
fn plain(m: &Model) -> Parcel {
    Parcel::open(&write_with(m, &Dressing { portable: true, ..Dressing::default() }).unwrap()).unwrap()
}
fn receipt(p: &Parcel) -> Receipt {
    let sizes: Vec<usize> = p.views.iter().map(Vec::len).collect();
    p.receipt(&sizes, p.close().unwrap().len())
}
fn sound(p: &Parcel) {
    let bad: Vec<_> = validate(&p.close().unwrap()).into_iter().filter(|i| i.severity == Severity::Error).collect();
    assert!(bad.is_empty(), "{bad:#?}");
}

#[test]
fn a_file_taken_apart_goes_together_again() {
    let file = write_with(&model(vec![part("a", block([1.; 3], [0.; 3]))]), &Dressing::default()).unwrap();
    assert!(Parcel::open(&file).unwrap().close().unwrap() == file);
    assert_eq!(Parcel::open(&file[..40]).err().unwrap().code, "export_broken");
    assert_eq!(Parcel::open(b"no file").err().unwrap().code, "export_broken");
}

#[test]
fn a_receipt_counts_what_the_scene_shows() {
    // Three parts, two of them with the same mesh.
    let mut twin = part("twin", block([1., 2., 1.], [0.; 3]));
    twin.origin = glam::DVec3::new(5., 0., 0.);
    let m = model(vec![part("a", block([1., 2., 1.], [0.; 3])), twin, part("b", block([1.; 3], [0., 0., 4.]))]);
    let r = receipt(&plain(&m));
    assert_eq!((r.triangles, r.vertices), (36, 72));
    assert_eq!((r.stored.triangles, r.stored.vertices), (24, 48));
    assert_eq!((r.min, r.max), ([-0.5, -1., -0.5], [5.5, 1., 4.5]));
    assert_eq!((r.mesh.clone(), r.uv, r.texels), (Default::default(), None, None));
    assert_eq!(r.bytes.geometry + r.bytes.other, r.bytes.all);
    // Positions, normals and small indices of the two meshes.
    assert_eq!(r.bytes.geometry, 2 * (24 * 24 + 36));
}

#[test]
fn a_receipt_finds_holes_and_faces_that_lie_on_each_other() {
    let mut open = block([1.; 3], [0.; 3]);
    open.triangles.truncate(10);
    open.owner.truncate(10);
    let r = receipt(&plain(&model(vec![part("whole", block([1.; 3], [3., 0., 0.])), part("open", open)])));
    assert_eq!((r.mesh.open, r.mesh.crowded, r.mesh.doubled, r.mesh.flat), (4, 0, 0, 0));
    assert_eq!(r.mesh.worst["open"], "open");

    // Side by side they touch back to back, and nothing flickers.
    let beside = model(vec![part("a", block([1.; 3], [0.; 3])), part("b", block([1.; 3], [1., 0., 0.]))]);
    assert_eq!(receipt(&plain(&beside)).mesh.doubled, 0);
    // Half inside each other, their tops, bottoms and two sides share planes.
    let within = |lift: f64| model(vec![part("a", block([1.; 3], [0.; 3])), part("b", block([1.; 3], [0.5, lift, 0.]))]);
    assert_eq!(receipt(&plain(&within(0.))).mesh.doubled, 16);
    assert_eq!(receipt(&plain(&within(1e-6))).mesh.doubled, 16);
    // A millimetre is enough to tell them apart, so only front and back stay.
    assert_eq!(receipt(&plain(&within(1e-3))).mesh.doubled, 8);
    // Away from the axes and the origin.
    let mut turned = within(0.);
    for p in &mut turned.parts {
        let mut s = (*p.solid).clone();
        s.transform(glam::DAffine3::from_rotation_translation(glam::DQuat::from_euler(glam::EulerRot::XYZ, 0.3, 0.7, 1.1), glam::DVec3::new(7., 3., -4.)));
        p.solid = s.into();
    }
    assert_eq!(receipt(&plain(&turned)).mesh.doubled, 16);

    // Three walls on one edge, and a triangle that is only a line.
    let mut m = plain(&model(vec![part("a", block([1.; 3], [0.; 3]))]));
    let wall = |x: f32, z: f32| [[0., 0., 0.], [0., 1., 0.], [x, 0., z]];
    let points: Vec<f32> = [wall(1., 0.), wall(-1., 0.1), wall(0., 1.), [[0., 5., 0.], [0., 6., 0.], [0., 7., 0.]]].as_flattened().as_flattened().to_vec();
    let at = m.vertices(&points, "VEC3", 3);
    m.doc["meshes"][0]["primitives"] = json!([{"attributes": {"POSITION": at}}]);
    let r = receipt(&m);
    assert_eq!((r.mesh.flat, r.mesh.crowded), (1, 1));
}

#[test]
fn a_receipt_tells_how_the_images_lie_on_the_surface() {
    let image = picture(256, |_, _| [200, 100, 50, 255]);
    let maps = Maps { color: Some(0), orm: Some(0), ..Maps::default() };
    // A quarter of 256 texels on a side of two metres.
    let one = model(vec![part("a", block([2.; 3], [0.; 3]))]);
    let r = receipt(&textured(&one, sides(), maps, vec![image.clone()]));
    let t = r.texels.unwrap();
    assert_eq!((t.least, t.middle, t.most, t.coarsest.as_str()), (32., 32., 32., "wood"));
    let uv = r.uv.unwrap();
    assert_eq!((uv.outside, uv.shared, uv.of.len()), (0, 0., 0));
    assert_eq!((r.bytes.images.len(), r.bytes.images[0].size, r.bytes.textures), (1, [256, 256], image.len()));

    // Another shape on the same squares gets the shadows of the first.
    let two = model(vec![part("a", block([2.; 3], [0.; 3])), part("b", block([1., 1., 3.], [5., 0., 0.]))]);
    let uv = receipt(&textured(&two, sides(), maps, vec![image.clone()])).uv.unwrap();
    assert_eq!((uv.shared, uv.of), (1., vec!["wood".to_owned()]));
    // Without shadows in the image it does no harm.
    let uv = receipt(&textured(&two, sides(), Maps { orm: None, ..maps }, vec![image.clone()])).uv.unwrap();
    assert_eq!((uv.shared, uv.of.len()), (0., 0));
    let moved = sides().into_iter().map(|t| t.map(|[u, v]| [u + 0.5, v])).collect();
    let uv = receipt(&textured(&one, moved, maps, vec![image])).uv.unwrap();
    assert_eq!((uv.outside, uv.of), (4, vec!["wood".to_owned()]));
}

#[test]
fn images_get_smaller_as_light_and_as_directions() {
    let check = picture(8, |x, y| if (x + y) % 2 == 0 { [255; 4] } else { [0, 0, 0, 255] });
    let lean = |x: f32| (Vec3::new(x, 0., 1.).normalize() * 127.5 + 127.5).to_array().map(|x| x.round() as u8);
    let bumps = picture(8, |x, _| { let [r, g, b] = lean(if x % 2 == 0 { 1. } else { -1. }); [r, g, b, 255] });
    let one = model(vec![part("a", block([1.; 3], [0.; 3]))]);
    let mut p = textured(&one, sides(), Maps { color: Some(0), normal: Some(1), orm: Some(2), ..Maps::default() }, vec![check.clone(), bumps, picture(2, |_, _| [9; 4])]);
    let done = p.shrink_images(4).unwrap();
    assert_eq!(done.iter().map(|d| (d.name.as_str(), d.from, d.to)).collect::<Vec<_>>(), [("wood baseColor", [8, 8], [4, 4]), ("wood normal", [8, 8], [4, 4])]);
    let read = |i: usize| {
        let mut r = png::Decoder::new(std::io::Cursor::new(&p.views[index(&p.doc["images"][i]["bufferView"]).unwrap()])).read_info().unwrap();
        let mut out = vec![0; r.output_buffer_size().unwrap()];
        r.next_frame(&mut out).unwrap();
        out
    };
    // Half the light is 188 to the eye, not 128.
    assert!(read(0).chunks(4).all(|c| c == [188, 188, 188, 255]), "{:?}", &read(0)[..4]);
    // Two slopes that cancel leave a flat place with a normal of full length.
    assert!(read(1).chunks(4).all(|c| c[0].abs_diff(128) <= 1 && c[2] == 255), "{:?}", &read(1)[..4]);
    sound(&p);
    // Nothing is larger than this, so nothing changes.
    let before = p.close().unwrap();
    assert!(p.shrink_images(4).unwrap().is_empty() && p.close().unwrap() == before);
}

#[test]
fn packed_images_keep_every_texel() {
    let picture = picture(64, |x, y| [(x * y) as u8, (x * 7 + y) as u8, (x ^ y) as u8, if x > 40 { 255 } else { (y * 4) as u8 }]);
    let mut deep = vec![];
    let mut e = png::Encoder::new(&mut deep, 16, 16);
    e.set_color(png::ColorType::Grayscale);
    e.set_depth(png::BitDepth::Sixteen);
    e.set_compression(png::Compression::NoCompression);
    e.write_header().unwrap().write_image_data(&(0..256u16).flat_map(|i| (i * 251).to_be_bytes()).collect::<Vec<_>>()).unwrap();
    let one = model(vec![part("a", block([1.; 3], [0.; 3]))]);
    let mut p = textured(&one, sides(), Maps { color: Some(0), orm: Some(1), ..Maps::default() }, vec![picture.clone(), deep.clone()]);
    p.repack_images();
    let view = |i: usize| p.views[index(&p.doc["images"][i]["bufferView"]).unwrap()].clone();
    let read = |bytes: &[u8]| {
        let mut r = png::Decoder::new(std::io::Cursor::new(bytes)).read_info().unwrap();
        let mut out = vec![0; r.output_buffer_size().unwrap()];
        r.next_frame(&mut out).unwrap();
        out
    };
    assert!(view(0).len() < picture.len(), "{} {}", view(0).len(), picture.len());
    assert_eq!(read(&view(0)), read(&picture));
    // Eight bits would lose half of this one.
    assert_eq!(view(1), deep);
}

#[test]
fn maps_of_normals_bring_tangents_along() {
    let flat = picture(2, |_, _| [128, 128, 255, 255]);
    let one = model(vec![part("a", block([1.; 3], [0.; 3]))]);
    let color = Maps { color: Some(0), ..Maps::default() };
    let mut p = textured(&one, sides(), color, vec![flat.clone()]);
    assert_eq!(p.add_tangents(false).unwrap(), 0);
    assert_eq!(p.add_tangents(true).unwrap(), 24);
    assert_eq!(p.add_tangents(true).unwrap(), 0, "they are there already");
    let mut p = textured(&one, sides(), Maps { normal: Some(0), ..color }, vec![flat]);
    assert_eq!(p.add_tangents(false).unwrap(), 24);
    sound(&p);
    let a = p.doc["meshes"][0]["primitives"][0]["attributes"].clone();
    let [at, n, t] = ["POSITION", "NORMAL", "TANGENT"].map(|k| p.table(&a[k]).unwrap());
    let uv = p.table(&a["TEXCOORD_0"]).unwrap();
    let (at, n, uv): (Vec<[f32; 3]>, Vec<[f32; 3]>, Vec<[f32; 2]>) = (at.rows().collect(), n.rows().collect(), uv.rows().collect());
    let t: Vec<[f32; 4]> = t.rows().collect();
    for tri in p.triangles(&p.doc["meshes"][0]["primitives"][0]).unwrap() {
        let [a, b, c] = tri.map(|i| i as usize);
        // Along the tangent the texture runs to the right and nowhere else.
        let (e, f) = (Vec3::from(at[b]) - Vec3::from(at[a]), Vec3::from(at[c]) - Vec3::from(at[a]));
        let d = |i: usize, k: usize| uv[i][k] - uv[a][k];
        let right = (e * d(c, 1) - f * d(b, 1)) / (d(b, 0) * d(c, 1) - d(c, 0) * d(b, 1));
        let up = -(f * d(b, 0) - e * d(c, 0)) / (d(b, 0) * d(c, 1) - d(c, 0) * d(b, 1));
        for i in [a, b, c] {
            let way = Vec3::new(t[i][0], t[i][1], t[i][2]);
            assert!(way.dot(right.normalize()) > 0.999, "{way} {right}");
            let side = Vec3::from(n[i]).cross(way) * t[i][3];
            assert!(side.dot(up.normalize()) > 0.999, "{side} {up}");
        }
    }
}
