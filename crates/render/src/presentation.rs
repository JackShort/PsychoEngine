//! Shared spatial and planar display targets. Always try the real window
//! first, including on the first draw after a period of occlusion.
use super::{Device, JsResult, Queue, err, w};

#[derive(Default)]
pub(super) struct Presentation {
    #[cfg(not(target_arch = "wasm32"))]
    covered: Covered,
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) occluded_frames: u32,
    #[cfg(not(target_arch = "wasm32"))]
    in_flight: InFlight,
    /// The scene of the frame, if it was handed over ahead of the rest.
    #[cfg(not(target_arch = "wasm32"))]
    scene: Option<w::SubmissionIndex>,
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) handoff: Handoff,
    /// The window gave its image last time, so it can be asked late.
    #[cfg(not(target_arch = "wasm32"))]
    prompt: bool,
}

/// Milliseconds the calling thread spent in each display step of one draw.
/// A step the draw did not reach is `None`, which is not the same as zero.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Handoff {
    pub acquire: Option<f64>,
    pub submit: Option<f64>,
    pub present: Option<f64>,
    /// Drawn on a private target while the window was covered. Acquiring then
    /// waits for the GPU, and nothing is presented.
    pub offscreen: bool,
}
#[cfg(not(target_arch = "wasm32"))]
fn since(start: std::time::Instant) -> f64 {
    start.elapsed().as_secs_f64() * 1000.
}

pub(super) enum DisplayFrame {
    Window(w::SurfaceTexture),
    #[cfg(not(target_arch = "wasm32"))]
    Covered(w::Texture),
    #[cfg(not(target_arch = "wasm32"))]
    Headless(w::Texture),
}

impl DisplayFrame {
    pub(super) fn texture(&self) -> &w::Texture {
        match self {
            Self::Window(frame) => &frame.texture,
            #[cfg(not(target_arch = "wasm32"))]
            Self::Covered(texture) | Self::Headless(texture) => texture,
        }
    }
}

impl Presentation {
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn set_render_when_occluded(&mut self, enabled: bool) {
        if !enabled && self.covered.enabled {
            self.covered = Covered::default();
        }
        self.covered.enabled = enabled;
    }

    /// Whether a picture may ask for the image of the window when all else of
    /// it is handed over. A window that gave none last time is asked first, as
    /// the picture would be drawn for nothing.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn late(&self) -> bool {
        self.prompt
    }

    /// Start a draw that asks late: wait until the graphics card has room for
    /// one more picture. False if it takes too long.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn begin(&mut self, device: &Device, config: &w::SurfaceConfiguration) -> bool {
        let start = std::time::Instant::now();
        self.scene = None;
        let room = self.in_flight.wait(device, config, Some(std::time::Duration::from_secs(1)));
        self.handoff = Handoff { acquire: Some(since(start)), ..Default::default() };
        // What is wrong with the device, the window says later.
        !matches!(room, Err(w::PollError::Timeout))
    }

    /// Hand over the scene of a draw that asks late. Scaling and grading it, the graphics card
    /// already works on the next scene. To have that in time, the next draw but one begins once
    /// this scene is done, rather than the whole picture.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn submit_scene(&mut self, submit: impl FnOnce() -> Option<w::SubmissionIndex>) {
        self.scene = self.submit(submit);
    }

    /// Ask for the image of the window after `begin`.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn ask(&mut self, output: &w::Surface<'static>, device: &Device, config: &w::SurfaceConfiguration) -> JsResult<Option<DisplayFrame>> {
        let start = std::time::Instant::now();
        let frame = self.target(Some(output), device, config);
        let offscreen = matches!(frame, Ok(Some(DisplayFrame::Covered(_) | DisplayFrame::Headless(_))));
        self.handoff = Handoff { acquire: Some(self.handoff.acquire.unwrap_or(0.) + since(start)), offscreen, ..self.handoff };
        self.prompt = matches!(frame, Ok(Some(DisplayFrame::Window(_))));
        frame
    }

    /// Every other live draw starts here, so this also starts its [`Handoff`].
    pub(super) fn acquire(
        &mut self,
        output: Option<&w::Surface<'static>>,
        device: &Device,
        config: &w::SurfaceConfiguration,
    ) -> JsResult<Option<DisplayFrame>> {
        #[cfg(not(target_arch = "wasm32"))]
        let start = std::time::Instant::now();
        let frame = self.target(output, device, config);
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.scene = None;
            self.handoff = Handoff {
                acquire: Some(since(start)),
                offscreen: matches!(
                    frame,
                    Ok(Some(DisplayFrame::Covered(_) | DisplayFrame::Headless(_)))
                ),
                ..Default::default()
            };
            self.prompt = matches!(frame, Ok(Some(DisplayFrame::Window(_))));
        }
        frame
    }

    fn target(
        &mut self,
        output: Option<&w::Surface<'static>>,
        device: &Device,
        config: &w::SurfaceConfiguration,
    ) -> JsResult<Option<DisplayFrame>> {
        let Some(output) = output else {
            #[cfg(not(target_arch = "wasm32"))]
            {
                // Without a timeout, so slow software adapters never silently
                // drop frames.
                self.in_flight.wait(device, config, None).map_err(err)?;
                return Ok(Some(self.covered.headless(device, config)));
            }
            #[cfg(target_arch = "wasm32")]
            {
                let _ = (device, config);
                return Err(err("headless presentation is not supported on wasm32"));
            }
        };
        use w::CurrentSurfaceTexture::*;
        // The images of a window do not limit the frames in flight while macOS
        // has not shown it yet. Frames would queue behind a slow first one, and
        // the first acquire that blocks would wait for all of them.
        #[cfg(not(target_arch = "wasm32"))]
        match self.in_flight.wait(device, config, Some(std::time::Duration::from_secs(1))) {
            Ok(_) => {}
            Err(w::PollError::Timeout) => return Ok(None),
            // The surface below says what is wrong with the device.
            Err(_) if !self.covered.enabled => {}
            Err(reason) => return Err(err(reason)),
        }
        let current = output.get_current_texture();
        #[cfg(not(target_arch = "wasm32"))]
        if self.covered.accepts(&current) {
            return Ok(Some(self.covered.window(device, config)));
        }
        match current {
            Success(frame) | Suboptimal(frame) => {
                #[cfg(not(target_arch = "wasm32"))]
                if self.covered.enabled {
                    self.covered.texture = None;
                }
                Ok(Some(DisplayFrame::Window(frame)))
            }
            Outdated => {
                output.configure(device, config);
                Ok(None)
            }
            Occluded | Timeout => Ok(None),
            _ => Err(err("device_lost: surface could not be presented")),
        }
    }

    /// Submit some of the frame's own command buffers, and take the time.
    pub(super) fn submit(
        &mut self,
        submit: impl FnOnce() -> Option<w::SubmissionIndex>,
    ) -> Option<w::SubmissionIndex> {
        #[cfg(not(target_arch = "wasm32"))]
        let start = std::time::Instant::now();
        let submission = submit();
        #[cfg(not(target_arch = "wasm32"))]
        {
            *self.handoff.submit.get_or_insert(0.) += since(start);
        }
        submission
    }

    pub(super) fn finish(
        &mut self,
        frame: DisplayFrame,
        queue: &Queue,
        _submission: Option<w::SubmissionIndex>,
    ) -> JsResult<()> {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(submission) = _submission {
            self.in_flight.0.push_back(self.scene.take().unwrap_or(submission));
        } else if !matches!(frame, DisplayFrame::Window(_)) {
            return Err(err("device_lost: offscreen frame submission failed"));
        }
        match frame {
            DisplayFrame::Window(surface) => {
                #[cfg(not(target_arch = "wasm32"))]
                let start = std::time::Instant::now();
                queue.present(surface);
                #[cfg(not(target_arch = "wasm32"))]
                {
                    self.handoff.present = Some(since(start));
                }
            }
            #[cfg(not(target_arch = "wasm32"))]
            DisplayFrame::Covered(_) => self.occluded_frames = self.occluded_frames.saturating_add(1),
            #[cfg(not(target_arch = "wasm32"))]
            DisplayFrame::Headless(_) => {}
        }
        Ok(())
    }
}

/// Submissions of the frames that the GPU may still be working on. For a frame in two parts it
/// is that of the scene.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Default)]
struct InFlight(std::collections::VecDeque<w::SubmissionIndex>);

#[cfg(not(target_arch = "wasm32"))]
impl InFlight {
    /// Wait until the next frame is within the swapchain's own limit.
    fn wait(&mut self, device: &Device, config: &w::SurfaceConfiguration, timeout: Option<std::time::Duration>) -> Result<(), w::PollError> {
        while self.0.len() >= config.desired_maximum_frame_latency.max(1) as usize {
            device.poll(w::PollType::Wait { submission_index: self.0.front().cloned(), timeout })?;
            self.0.pop_front();
        }
        Ok(())
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Default)]
struct Covered {
    enabled: bool,
    texture: Option<w::Texture>,
}

#[cfg(not(target_arch = "wasm32"))]
impl Covered {
    fn accepts(&self, current: &w::CurrentSurfaceTexture) -> bool {
        self.enabled && matches!(current, w::CurrentSurfaceTexture::Occluded)
    }

    fn window(&mut self, device: &Device, config: &w::SurfaceConfiguration) -> DisplayFrame {
        DisplayFrame::Covered(self.target(device, Self::descriptor(config)))
    }

    fn headless(&mut self, device: &Device, config: &w::SurfaceConfiguration) -> DisplayFrame {
        DisplayFrame::Headless(self.target(device, Self::descriptor_labeled(config, "headless display")))
    }

    fn target(&mut self, device: &Device, desc: w::TextureDescriptor<'_>) -> w::Texture {
        if self.texture.as_ref().is_some_and(|tex| {
            tex.size() != desc.size || tex.format() != desc.format || tex.usage() != desc.usage
        }) {
            self.texture = None;
        }
        self.texture.get_or_insert_with(|| device.create_texture(&desc)).clone()
    }

    fn descriptor(config: &w::SurfaceConfiguration) -> w::TextureDescriptor<'_> {
        Self::descriptor_labeled(config, "occluded scripted display")
    }

    fn descriptor_labeled<'a>(
        config: &'a w::SurfaceConfiguration,
        label: &'static str,
    ) -> w::TextureDescriptor<'a> {
        w::TextureDescriptor {
            label: Some(label),
            size: w::Extent3d {
                width: config.width,
                height: config.height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: w::TextureDimension::D2,
            format: config.format,
            usage: config.usage,
            view_formats: &config.view_formats,
            texture_binding_view_dimension: None,
        }
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;

    #[test]
    fn fallback_requires_explicit_opt_in_and_occlusion() {
        use w::CurrentSurfaceTexture::*;
        let mut presentation = Presentation::default();
        assert!(!presentation.covered.accepts(&Occluded));
        presentation.set_render_when_occluded(true);
        assert!(presentation.covered.accepts(&Occluded));
        for current in [Timeout, Outdated, Lost, Validation] {
            assert!(!presentation.covered.accepts(&current));
        }
        presentation.set_render_when_occluded(false);
        assert!(!presentation.covered.accepts(&Occluded));
        assert_eq!(presentation.occluded_frames, 0);
    }

    #[test]
    fn covered_display_matches_resized_sdr_and_hdr_capture_targets() {
        let mut config = w::SurfaceConfiguration {
            width: 1279,
            height: 719,
            format: w::TextureFormat::Bgra8Unorm,
            usage: w::TextureUsages::RENDER_ATTACHMENT | w::TextureUsages::COPY_SRC,
            view_formats: vec![],
            color_space: w::SurfaceColorSpace::Auto,
            present_mode: w::PresentMode::Fifo,
            desired_maximum_frame_latency: 2,
            alpha_mode: w::CompositeAlphaMode::Auto,
        };
        let sdr = Covered::descriptor(&config);
        assert_eq!((sdr.size.width, sdr.size.height), (1279, 719));
        assert_eq!(sdr.format, w::TextureFormat::Bgra8Unorm);
        assert_eq!(sdr.usage, config.usage);
        assert_eq!(
            (
                sdr.sample_count,
                sdr.mip_level_count,
                sdr.size.depth_or_array_layers
            ),
            (1, 1, 1)
        );
        config.width = 2048;
        config.height = 1080;
        config.format = w::TextureFormat::Rgba16Float;
        config.color_space = w::SurfaceColorSpace::ExtendedSrgbLinear;
        let hdr = Covered::descriptor(&config);
        assert_eq!((hdr.size.width, hdr.size.height), (2048, 1080));
        assert_eq!(hdr.format, w::TextureFormat::Rgba16Float);
        assert_eq!(hdr.usage, config.usage);
    }
}
