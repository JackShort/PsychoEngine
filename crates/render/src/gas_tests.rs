use super::*;
use world::gas::{Clip, Info};

// Run the real Metal/Vulkan or DX12 pass. No ordinary emitters or films in the
// fixture. An opaque slab covers just the left half of the active volume.
#[test]
fn gas_inside_and_opaque_wall() {
    let info = Info {
        edge: 8,
        frames: 2,
        origin: [-2., 0., -2.],
        extent: 4.,
        seconds: 2.,
        ease: 1.,
        looped: true,
        extinction: 2.,
        emission: 6.,
        smoke: [0.24; 3],
        heat: None,
        crops: vec![],
    };
    let mut voxels = vec![0; info.raw_len().unwrap()];
    for z in 1..7 {
        for y in 1..7 {
            for x in 1..7 {
                voxels[4 * (x + 8 * y + 64 * z)..][..4].copy_from_slice(&[180, 0, 255, 0]);
            }
        }
    }
    let mut room = Room {
        gas: Some(Clip { info, voxels }.encode().unwrap()),
        ..Default::default()
    };
    room.boxes(
        paint([0.07; 3], [0.; 3]),
        &[
            (vec3(-1., 2., 2.5), vec3(1., 2., 0.12)),
            (vec3(0., 2., -4.), vec3(12., 8., 0.1)),
        ],
    );
    const W: usize = 256;
    const H: usize = 144;
    let env = json!({"fog":0.29,"atmosphere":{"volumes":[{"kind":"mist","id":"low","radii":[20,4,20],"center":[0,2,4],"albedo":[0.79,0.83,0.89],"density":0.026,"scale":8.0,"erosion":0.56}]}});
    let (mut game, mut player) = room.open_in([W as u32, H as u32], Some(env));
    for (i, z) in [6., 0., -2.6, 6.].into_iter().enumerate() {
        let options=json!({"eye":[0,2,z],"target":[0,2,-4],"fov":48,"strength":0,"jitter":i!=0,"seconds":if i==3{1.0}else{0.0},"exposure":1}).to_string();
        for _ in 0..4 {
            assert!(player.draw(&game, &options).unwrap());
        }
        player.request_capture();
        assert!(player.draw(&game, &options).unwrap());
        let pic = player.take_capture().unwrap().unwrap();
        let sample = |x: usize| {
            let k = (W * (H / 2) + x) * 4;
            let p = &pic.rgba[k..k + 3];
            p[0] as i32 - p[2] as i32
        };
        let (left, right) = (sample(W / 2 - 26), sample(W / 2 + 26));
        if let Ok(dir) = std::env::var("GLASS_PICTURES") {
            let mut out = format!("P6 {W} {H} 255\n").into_bytes();
            out.extend(pic.rgba.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]));
            std::fs::write(format!("{dir}/gas-{i}.ppm"), out).unwrap();
        }
        match i {
            0 => assert!(
                right > 24 && left < right / 2,
                "scene clipping {left} {right}"
            ),
            1 => assert!(left > 24 && right > 24, "inside {left} {right}"),
            _ => assert!(left < 24 && right < 24, "outside {left} {right}"),
        }
        let report: Value = serde_json::from_str(&player.report()).unwrap();
        assert_eq!(report["atmosphere"]["lighting"]["active"], true);
        assert_eq!(report["atmosphere"]["gas"]["clips"], 1);
        game.advance(1).unwrap();
    }
}
