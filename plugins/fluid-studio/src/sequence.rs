//! Convert retained Studio frames into a single, camera-independent asset.
//! Work on one solver frame at a time. Keep a common exposure and transform
//! throughout, even when a frame uses a smaller region of the domain.
use crate::{
    order::{self, Range},
    resample::{Grid, Settings},
    volume::Volume,
};
use std::{fs, path::Path};
use world::gas::{Clip, Info};

pub struct Sequence<'a> {
    pub frames: &'a [u32],
    pub seconds: f32,
    pub ease: f32,
    pub looped: bool,
    pub bounds: Range,
    pub settings: Settings,
}

impl Sequence<'_> {
    pub fn cook(
        &self,
        root: &Path,
        mut progress: impl FnMut(usize, usize) -> Result<(), String>,
    ) -> Result<Clip, String> {
        self.cook_with(
            |frame| {
                let path = root.join(order::volume(frame));
                let data = fs::read(&path).map_err(|e| format!("read frame {frame}: {e}"))?;
                let volume = Volume::read(&data)
                    .ok_or_else(|| format!("invalid simulated frame {frame}"))?;
                Ok(volume)
            },
            &mut progress,
        )
    }
    /// Cook directly from a compressed or in-memory solver recording. Read
    /// is called once per distinct adjacent frame on each of the two passes.
    pub fn cook_with(
        &self,
        mut read: impl FnMut(u32) -> Result<Volume, String>,
        progress: impl FnMut(usize, usize) -> Result<(), String>,
    ) -> Result<Clip, String> {
        self.build(|frame, grid| grid.capture(&read(frame)?), progress)
    }
    pub(crate) fn filtered(
        &self,
        root: &Path,
        progress: impl FnMut(usize, usize) -> Result<(), String>,
    ) -> Result<Clip, String> {
        self.build(
            |frame, grid| {
                crate::resample::Filtered::read(&root.join(order::sample(frame)), grid.edge)
            },
            progress,
        )
    }
    fn build(
        &self,
        mut read: impl FnMut(u32, &Grid) -> Result<crate::resample::Filtered, String>,
        mut progress: impl FnMut(usize, usize) -> Result<(), String>,
    ) -> Result<Clip, String> {
        let mut settings = self.settings;
        let grid = Grid::fit(self.bounds, settings)?;
        let mut info = Info {
            edge: grid.edge,
            frames: u32::try_from(self.frames.len()).map_err(|_| "too many frames")?,
            origin: grid.origin,
            extent: grid.extent,
            seconds: self.seconds,
            ease: self.ease,
            looped: self.looped,
            extinction: grid.extinction,
            emission: grid.emission,
            smoke: grid.smoke,
            heat: settings.heat,
            crops: vec![],
        };
        let bytes = info.raw_len()?;
        let mut density = 0_f32;
        let mut fire = 0_f32;
        let count = self.frames.len();
        let mut crops = vec![[0., 0., 0., 1.]; count];
        // Do not store the full simulation or large floating-point staging arrays.
        // Choosing the range from a single frame loses both dense cores and thin tails.
        for (i, &frame) in self.frames.iter().enumerate() {
            progress(i, 2 * count)?;
            if i > 0 && self.frames[i - 1] == frame {
                crops[i] = crops[i - 1];
                continue;
            }
            let sample = read(frame, &grid)?;
            crops[i] = sample.crop;
            let (peak, radiance) = sample.levels();
            density = density.max(peak);
            fire = fire.max(radiance);
        }
        settings.density_range = (density * 1.01).max(0.0001);
        settings.emission_range = (fire * 1.01).max(0.0001);
        let grid = Grid::fit(self.bounds, settings)?;
        info.extinction = grid.extinction;
        info.emission = grid.emission
            * if settings.heat.is_some() {
                settings.density
            } else {
                1.
            };
        info.raw_len()?;
        let mut voxels = Vec::with_capacity(bytes);
        let stride = bytes / count;
        let mut seen = false;
        for (i, &frame) in self.frames.iter().enumerate() {
            progress(count + i, 2 * count)?;
            if i > 0 && self.frames[i - 1] == frame {
                voxels.extend_from_within(voxels.len() - stride..);
                continue;
            }
            let (part, stats) = grid.cropped(crops[i]).pack(&read(frame, &grid)?)?;
            seen |= stats.occupied.is_some();
            voxels.extend_from_slice(&part);
        }
        progress(2 * count, 2 * count)?;
        if !seen {
            return Err("no visible smoke or fire in the selected frames".into());
        }
        if crops.iter().any(|c| c[3] < 1.) {
            info.crops = crops;
            info.raw_len()?;
        }
        Ok(Clip { info, voxels })
    }
}
#[cfg(test)]
mod retained_tests {
    use super::*;
    use crate::{doc::Look, volume::CELLS};
    use half::f16;
    use std::{env, path::PathBuf, process};
    use world::gas::Gas;

    // A retained file needs the bounds table and a full motion table, even
    // for stationary smoke. Use the worker's writer and cache naming scheme.
    struct Cache(PathBuf);
    impl Drop for Cache {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn retain(root: &Path, frame: u32, brick: i32, gas: [f32; 4]) {
        let mut v = Volume {
            cell: 0.125,
            origin: [2., 0.5, -3.],
            time: frame as f32 / 8.,
            places: vec![[brick, 0, 0]],
            gas: vec![gas.map(f16::from_f32); CELLS],
            motion: vec![[f16::ZERO; 4]; CELLS],
            ..Volume::default()
        };
        v.bound();
        let mut file = fs::File::create(root.join(order::volume(frame))).unwrap();
        v.write(&mut file).unwrap();
    }

    #[test]
    fn retained_smoke_and_fire_reach_the_game_on_one_grid_and_one_scale() {
        let root = env::temp_dir().join(format!("pe-fluid-sequence-{}", process::id()));
        fs::create_dir(&root).unwrap();
        let cache = Cache(root);
        let root = &cache.0;
        retain(root, 2, -1, [0.25, 0., 0., 0.]);
        retain(root, 3, -1, [0., 2000., 0., 0.5]);
        retain(root, 4, -1, [0., 2000., 0., 1.]);
        retain(root, 6, 0, [2., 0., 0., 0.]);

        // An eased one-shot at 8 Hz repeats frame 3 and never reads frame 5.
        let look = Look {
            smoke: [0.125, 0.25, 0.5],
            ..Look::default()
        };
        let take = Sequence {
            frames: &[2, 3, 3, 4, 6],
            seconds: 0.5,
            ease: 2.,
            looped: false,
            bounds: ([1., 0.5, -3.], [3., 1.5, -2.]),
            settings: Settings::new(24, &look, 293.),
        };
        let mut progress = Vec::new();
        let clip = take
            .cook(root, |i, n| {
                progress.push((i, n));
                Ok(())
            })
            .unwrap();
        assert_eq!(progress, (0..=10).map(|i| (i, 10)).collect::<Vec<_>>());
        // The production job streams filtered cells. Its output must be
        // identical to baking retained simulator frames, even with repeats.
        let grid = Grid::fit(take.bounds, take.settings).unwrap();
        for &n in take.frames {
            let volume = Volume::read(&fs::read(root.join(order::volume(n))).unwrap()).unwrap();
            grid.capture(&volume)
                .unwrap()
                .write(&root.join(order::sample(n)))
                .unwrap();
        }
        let bytes = clip.encode().unwrap();
        assert_eq!(
            take.filtered(root, |_, _| Ok(()))
                .unwrap()
                .encode()
                .unwrap(),
            bytes
        );
        fs::write(root.join(order::sample(3)), [0; 20]).unwrap();
        assert!(take.filtered(root, |_, _| Ok(())).is_err());
        assert_eq!(Clip::header(&bytes).unwrap(), clip.info);
        let game = Clip::decode(&bytes).unwrap();
        assert_eq!(game.info, clip.info);
        assert!(game.voxels == clip.voxels);
        let info = &game.info;
        assert_eq!(
            (info.edge, info.frames, info.seconds, info.ease, info.looped),
            (24, 5, 0.5, 2., false)
        );
        assert_eq!(info.smoke, look.smoke);
        assert_eq!(info.origin.map(|lo| lo + info.extent * 0.5), [2., 1., -2.5]);
        assert!((info.extent - 2. * 24. / 21.).abs() < 1e-5);
        assert!((info.extinction - 2. * 1.01 * look.density).abs() < 1e-4);
        assert!(info.emission > take.settings.emission_range);

        let stride = 4 * 24usize.pow(3);
        let frames: Vec<_> = game.voxels.chunks_exact(stride).collect();
        assert_eq!(game.voxels.len(), 5 * stride);
        assert!(frames[1] == frames[2]);
        // Centres of the original left and right bricks, x varying fastest.
        let at = |i: usize, x: usize| -> [u8; 4] {
            let k = 4 * (x + 24 * (12 + 24 * 12));
            frames[i][k..k + 4].try_into().unwrap()
        };
        let thin = at(0, 6);
        let dense = at(4, 17);
        assert!(thin[1] > 0 && thin[2] == 0 && thin[3] == 0);
        assert_eq!((at(0, 17)[0], at(4, 6)[0]), (0, 0));
        for (pixel, rho) in [(thin, 0.25), (dense, 2.)] {
            let depth = f32::from(pixel[0]) / 255. * info.extinction;
            assert!((depth - rho * look.density).abs() <= info.extinction / 255.);
        }
        let dim = at(1, 6);
        let bright = at(3, 6);
        assert!(bright[2] > 240 && bright[3] > 0);
        assert!(u16::from(bright[2]).abs_diff(2 * u16::from(dim[2])) <= 1);
        let gas = Gas::default();
        assert_eq!(info.sample(&gas, 0.25), Some((3, 4, 0., 1.)));
        assert_eq!(info.sample(&gas, 0.5), None);

        // Reject a damaged retained file before publishing a partial take.
        let path = root.join(order::volume(3));
        let mut partial = fs::read(&path).unwrap();
        partial.pop();
        fs::write(path, partial).unwrap();
        let error = take.cook(root, |_, _| Ok(())).unwrap_err();
        assert!(error.contains("invalid simulated frame 3"), "{error}");

        retain(root, 7, 0, [0.; 4]);
        let clear = Sequence {
            frames: &[7],
            ..take
        };
        assert!(clear.cook(root, |_, _| Ok(())).is_err());
    }
}
