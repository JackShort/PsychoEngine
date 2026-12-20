//! Display output. The frame goes to an SDR surface, or to an
//! extended-range one where the platform offers it and the display can show
//! highlights above SDR white.
//!
//! Both modes write sRGB-encoded values, so the present pass, UI and debug
//! overlays need no second variant: SDR white is 1 in either. An HDR
//! surface is `Rgba16Float` with the extended sRGB color space (Metal EDR on
//! the desktop, `toneMapping: "extended"` on a canvas). Only the display
//! transform changes: `world::grading::Transform::with_headroom` lets
//! highlights reach the display's headroom instead of white.
use serde_json::{Value, json};
use wgpu as w;

/// What the host asked for. Without a request the renderer keeps SDR, as
/// it always presented, so a caller that predates this setting is unchanged.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Request {
    /// HDR where the surface offers it and the display reports a high range.
    Auto,
    #[default]
    Sdr,
    /// HDR wherever the surface offers it, whatever the display reports.
    Hdr,
}
impl Request {
    pub fn parse(text: Option<&str>) -> Result<Self, String> {
        Ok(match text {
            None | Some("sdr") => Self::Sdr,
            Some("auto") => Self::Auto,
            Some("hdr") => Self::Hdr,
            Some(other) => return Err(format!("unknown output {other}: expected auto, sdr or hdr")),
        })
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Sdr => "sdr",
            Self::Hdr => "hdr",
        }
    }
}

/// The highlight multiple a browser canvas is tone mapped for. The web
/// reports no headroom, only whether the display has a high range: three
/// times SDR white suits a 600 nit panel with white at 200 nits, and a
/// display with less clips the brightest highlights rather than the image.
pub const WEB_HEADROOM: f32 = 3.;
/// Frames between two native headroom queries. The headroom follows the
/// brightness slider, ambient light and which display holds the window.
const REFRESH: u32 = 30;
/// Share of the remaining distance the live headroom moves each frame, so a
/// display change eases in over about half a second.
const EASE: f32 = 0.1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// The platform measured it.
    Display,
    /// The host's setting.
    Setting,
    /// No figure was available. See [`WEB_HEADROOM`].
    Assumed,
}
impl Source {
    fn name(self) -> &'static str {
        match self {
            Self::Display => "display",
            Self::Setting => "setting",
            Self::Assumed => "assumed",
        }
    }
}

/// Whether the display can show a high range: the host's hint first (a
/// worker cannot query media features), then what the platform reports.
/// `None` when nothing is known.
pub fn display_range(hint: Option<bool>, info: &w::DisplayHdrInfo) -> Option<bool> {
    if hint.is_some() {
        return hint;
    }
    if let Some(potential) = info.headroom.and_then(|h| h.potential.or(h.current)) {
        return Some(potential > 1.);
    }
    if let Some(high) = info.coarse.and_then(|c| c.high_dynamic_range) {
        return Some(high);
    }
    info.luminance
        .and_then(|l| l.max_nits.zip(l.sdr_white_nits))
        .filter(|(_, white)| *white > 0.)
        .map(|(peak, white)| peak > white)
}

/// The mode a request resolves to and why. Pure, so it is tested without a
/// surface.
pub fn choose(request: Request, extended: bool, range: Option<bool>) -> (bool, &'static str) {
    match (request, extended, range) {
        (Request::Sdr, _, _) => (false, "requested"),
        (_, false, _) => (false, "the surface has no extended-range format"),
        (Request::Hdr, true, _) => (true, "requested"),
        (Request::Auto, true, Some(true)) => (true, "the display reports a high dynamic range"),
        (Request::Auto, true, Some(false)) => (false, "the display reports a standard range"),
        (Request::Auto, true, None) => (false, "the display's range is unknown"),
    }
}

pub struct Output {
    request: Request,
    hdr: bool,
    reason: &'static str,
    range: Option<bool>,
    format: w::TextureFormat,
    /// The value the display transform uses: 1 means no room above white.
    headroom: f32,
    /// Where the live value is easing to.
    target: f32,
    source: Source,
    /// Native only: the adapter the display is queried through.
    adapter: Option<w::Adapter>,
    frames: u32,
}

impl Output {
    /// Pick the mode for `surface` and set `config` to match. `headroom`
    /// is the host's fixed figure, if it gave one.
    pub fn configure(
        surface: &w::Surface<'static>,
        adapter: &w::Adapter,
        config: &mut w::SurfaceConfiguration,
        request: Request,
        hint: Option<bool>,
        headroom: Option<f32>,
    ) -> Self {
        let caps = surface.get_capabilities(adapter);
        let extended = caps
            .color_spaces(w::TextureFormat::Rgba16Float)
            .contains(w::SurfaceColorSpaces::EXTENDED_SRGB);
        // Only an output that may go HDR asks the display: on the desktop
        // that query goes to the window system.
        let info = if request == Request::Sdr || !extended {
            w::DisplayHdrInfo::default()
        } else {
            surface.display_hdr_info(adapter)
        };
        let range = display_range(hint, &info);
        let (hdr, reason) = choose(request, extended, range);
        if hdr {
            config.format = w::TextureFormat::Rgba16Float;
            config.color_space = w::SurfaceColorSpace::ExtendedSrgb;
            // Lets a test read the frame it was shown. Free on an
            // extended surface, which no platform scans out directly. A
            // canvas takes it although the web backend lists only
            // rendering.
            if caps.usages.contains(w::TextureUsages::COPY_SRC) || cfg!(target_arch = "wasm32") {
                config.usage |= w::TextureUsages::COPY_SRC;
            }
        }
        let measured = info.tone_map_headroom().filter(|h| h.is_finite() && *h >= 1.);
        let (value, source) = match (headroom, measured) {
            (Some(h), _) => (h, Source::Setting),
            (None, Some(h)) => (h, Source::Display),
            (None, None) => (WEB_HEADROOM, Source::Assumed),
        };
        let value = value.clamp(1., world::grading::MAX_HEADROOM);
        Self {
            request,
            hdr,
            reason,
            range,
            format: config.format,
            headroom: value,
            target: value,
            source,
            adapter: (hdr && source != Source::Setting && cfg!(not(target_arch = "wasm32"))).then(|| adapter.clone()),
            frames: 0,
        }
    }
    pub fn hdr(&self) -> bool {
        self.hdr
    }
    /// The headroom for this frame's display transform: 0 keeps SDR. A
    /// stereo frame reaches the headset through an 8-bit copy, so it keeps
    /// the SDR picture on an HDR surface.
    pub fn headroom(&self, stereo: bool) -> f32 {
        if self.hdr && !stereo { self.headroom } else { 0. }
    }
    /// Once per presented frame: re-read the display now and then and ease
    /// toward what it reports. Off the main thread the platform reports
    /// nothing and the last figure stays.
    pub fn refresh(&mut self, surface: &w::Surface<'static>) {
        let mut reported = None;
        if let Some(adapter) = &self.adapter {
            if self.frames % REFRESH == 0 {
                reported = surface.display_hdr_info(adapter).tone_map_headroom();
            }
            self.frames = self.frames.wrapping_add(1);
        }
        self.follow(reported);
    }
    /// One frame's step toward the figure the display reported, if any.
    /// A window moved to an SDR display reports 1: the transform eases
    /// back to the SDR picture on the same extended surface.
    fn follow(&mut self, reported: Option<f32>) {
        if let Some(h) = reported.filter(|h| h.is_finite()) {
            self.target = h.clamp(1., world::grading::MAX_HEADROOM);
            self.source = Source::Display;
        }
        self.headroom += (self.target - self.headroom) * EASE;
        if (self.target - self.headroom).abs() < 1e-3 {
            self.headroom = self.target;
        }
    }
    pub fn report(&self) -> Value {
        json!({
            "requested": self.request.name(),
            "mode": if self.hdr { "hdr" } else { "sdr" },
            "reason": self.reason,
            "displayRange": match self.range { Some(true) => "high", Some(false) => "standard", None => "unknown" },
            "format": format!("{:?}", self.format),
            "colorSpace": if self.hdr { "extended-srgb" } else { "srgb" },
            "headroom": if self.hdr { self.headroom } else { 1. },
            "targetHeadroom": if self.hdr { self.target } else { 1. },
            "headroomSource": if self.hdr { self.source.name() } else { "none" },
        })
    }
}

impl Output {
    /// The report with the live surface's bytes and the present pass's GPU
    /// time. The present pass is row 9 of the public timestamp trace.
    pub(crate) fn status(&self, config: &w::SurfaceConfiguration, clock: Option<&crate::timing::Timer>) -> Value {
        let mut report = self.report();
        // One image; the platform keeps two or three.
        report["surfaceBytes"] = json!(u64::from(config.width) * u64::from(config.height) * u64::from(texel_bytes(config.format)));
        report["timing"] = match clock.and_then(|c| c.recent_pass(9)) {
            Some((frame, ms)) => json!({"frame": frame, "presentMs": ms, "source": "timestamp-query"}),
            None => json!({"unavailable": "No completed timestamp batch for an interactive frame."}),
        };
        report
    }
}

/// Bytes per texel of a surface format the renderer presents to.
pub fn texel_bytes(format: w::TextureFormat) -> u32 {
    if format == w::TextureFormat::Rgba16Float { 8 } else { 4 }
}

/// Encoded RGB of a copied surface, top row first, three floats a pixel.
/// SDR white is 1. An extended surface keeps what lies above it.
pub fn decode(data: &[u8], width: u32, pitch: u32, format: w::TextureFormat) -> Vec<f32> {
    let size = texel_bytes(format) as usize;
    let swap = matches!(format, w::TextureFormat::Bgra8Unorm | w::TextureFormat::Bgra8UnormSrgb);
    let mut out = Vec::with_capacity(data.len() / pitch.max(1) as usize * width as usize * 3);
    for row in data.chunks_exact(pitch as usize) {
        for px in row[..width as usize * size].chunks_exact(size) {
            if size == 8 {
                out.extend(px[..6].chunks_exact(2).map(|h| half::f16::from_le_bytes([h[0], h[1]]).to_f32()));
            } else {
                let rgb = if swap { [px[2], px[1], px[0]] } else { [px[0], px[1], px[2]] };
                out.extend(rgb.map(|v| v as f32 / 255.));
            }
        }
    }
    out
}

/// One presented frame copied before it reaches the display: the copy
/// both platforms share. The surface needs `COPY_SRC`.
#[derive(Default)]
pub struct Presented {
    pending: bool,
    frame: Option<(w::Buffer, u32, u32, u32, w::TextureFormat)>,
}
impl Presented {
    pub fn arm(&mut self) {
        self.pending = true;
        self.frame = None;
    }
    pub fn copy(&mut self, device: &w::Device, queue: &w::Queue, texture: &w::Texture) {
        if !std::mem::take(&mut self.pending) || !texture.usage().contains(w::TextureUsages::COPY_SRC) {
            return;
        }
        let (width, height, format) = (texture.width(), texture.height(), texture.format());
        let pitch = (width * texel_bytes(format)).next_multiple_of(w::COPY_BYTES_PER_ROW_ALIGNMENT);
        let buffer = device.create_buffer(&w::BufferDescriptor {
            label: Some("presented frame"),
            size: (pitch * height) as u64,
            usage: w::BufferUsages::COPY_DST | w::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut cmd = device.create_command_encoder(&Default::default());
        cmd.copy_texture_to_buffer(
            texture.as_image_copy(),
            w::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: w::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(pitch), rows_per_image: None },
            },
            w::Extent3d { width, height, depth_or_array_layers: 1 },
        );
        queue.submit([cmd.finish()]);
        self.frame = Some((buffer, width, height, pitch, format));
    }
    /// The copied frame: buffer, width, height, row pitch and format.
    pub fn take(&mut self) -> Option<(w::Buffer, u32, u32, u32, w::TextureFormat)> {
        self.frame.take()
    }
}

/// What an extended frame holds above SDR white, for a report beside a
/// capture. Values are linear multiples of SDR white.
pub fn highlights(encoded: &[f32]) -> Value {
    let linear = |e: f32| if e <= 0.04045 { e / 12.92 } else { ((e + 0.055) / 1.055).powf(2.4) };
    let (mut peak, mut above, mut count) = (0f32, 0usize, 0usize);
    let marks = [1.5f32, 2., 3., 4., 8.];
    let mut over = [0usize; 5];
    for px in encoded.chunks_exact(3) {
        let v = linear(px[0].max(px[1]).max(px[2]));
        peak = peak.max(v);
        above += (v > 1.002) as usize;
        for (n, m) in over.iter_mut().zip(marks) {
            *n += (v > m) as usize;
        }
        count += 1;
    }
    let share = |n: usize| n as f64 / count.max(1) as f64;
    json!({"pixels":count,"peak":peak,"aboveWhite":share(above),
        "above":marks.iter().zip(over).map(|(m,n)|json!({"multiple":m,"share":share(n)})).collect::<Vec<_>>()})
}

#[cfg(test)]
mod tests {
    use super::*;

    fn extended(headroom: f32) -> Output {
        Output {
            request: Request::Auto,
            hdr: true,
            reason: "",
            range: Some(true),
            format: w::TextureFormat::Rgba16Float,
            headroom,
            target: headroom,
            source: Source::Display,
            adapter: None,
            frames: 0,
        }
    }

    /// Re-read every REFRESH frames, as `refresh` does, until the live
    /// figure reaches `to`. The frames that took.
    fn settle(out: &mut Output, to: f32) -> u32 {
        let mut frame = 0;
        while out.headroom != to {
            out.follow((frame % REFRESH == 0).then_some(to));
            frame += 1;
            assert!(frame < 1000, "{} never reached {to}", out.headroom);
        }
        frame
    }

    #[test]
    fn a_window_moved_to_an_sdr_display_eases_back_to_the_sdr_picture_and_returns() {
        let grade = world::grading::Grade::default().compile();
        let sdr = grade.with_headroom(0.).params;
        let mut out = extended(10.75);
        assert_ne!(grade.with_headroom(out.headroom(false)).params, sdr);
        // An SDR display reports no room above white.
        let frames = settle(&mut out, 1.);
        assert!((60..=100).contains(&frames), "{frames} frames to SDR");
        assert_eq!(out.headroom(false), 1.);
        assert_eq!(grade.with_headroom(out.headroom(false)).params, sdr, "the SDR transform, bit for bit");
        // On the way the picture only darkens toward SDR: no frame jumps.
        let mut out = extended(10.75);
        let mut prior = f32::INFINITY;
        for frame in 0..100 {
            out.follow((frame % REFRESH == 0).then_some(1.));
            let h = out.headroom(false);
            let peak = grade.with_headroom(h).apply(glam::Vec3::splat(200.), 1., 0.).x;
            // The SDR path saturates in screen.wgsl before the surface.
            let peak = if h > 1. { peak } else { peak.min(1.) };
            assert!(peak <= prior + 1e-5 && peak >= 1. - 1e-5, "frame {frame}: {peak}");
            prior = peak;
        }
        // Back on the XDR panel the figure rises again; the mode never changed.
        settle(&mut out, 10.75);
        assert!(out.hdr() && out.report()["mode"] == "hdr");
        assert_eq!(out.report()["headroom"], json!(10.75f32));
        // A report that is not a number keeps the last figure.
        out.follow(Some(f32::NAN));
        assert_eq!(out.target, 10.75);
    }

    #[test]
    fn a_missing_request_keeps_sdr_and_only_a_capable_surface_goes_hdr() {
        assert_eq!(Request::parse(None).unwrap(), Request::Sdr);
        assert_eq!(Request::parse(Some("auto")).unwrap(), Request::Auto);
        assert!(Request::parse(Some("pq")).is_err());
        for range in [None, Some(true), Some(false)] {
            assert_eq!(choose(Request::Sdr, true, range).0, false);
            assert_eq!(choose(Request::Hdr, false, range).0, false);
            assert_eq!(choose(Request::Auto, false, range).0, false);
            assert_eq!(choose(Request::Hdr, true, range).0, true);
        }
        assert_eq!(choose(Request::Auto, true, Some(true)).0, true);
        assert_eq!(choose(Request::Auto, true, Some(false)).0, false);
        // Unknown is not HDR: a wrong guess would clip on an SDR display.
        assert_eq!(choose(Request::Auto, true, None).0, false);
    }

    #[test]
    fn the_hosts_hint_wins_then_apple_headroom_then_the_coarse_range_then_nits() {
        let none = w::DisplayHdrInfo::default();
        assert_eq!(display_range(None, &none), None);
        assert_eq!(display_range(Some(true), &none), Some(true));
        let apple = w::DisplayHdrInfo {
            headroom: Some(w::DisplayHeadroom { current: Some(1.), potential: Some(16.), reference: None }),
            coarse: Some(w::DisplayCoarseRange { high_dynamic_range: Some(false), gamut: None }),
            ..Default::default()
        };
        assert_eq!(display_range(None, &apple), Some(true));
        assert_eq!(display_range(Some(false), &apple), Some(false));
        let windows = w::DisplayHdrInfo {
            luminance: Some(w::DisplayLuminance { max_nits: Some(600.), max_full_frame_nits: None, min_nits: None, sdr_white_nits: Some(240.) }),
            ..Default::default()
        };
        assert_eq!(display_range(None, &windows), Some(true));
        let sdr = w::DisplayHdrInfo {
            coarse: Some(w::DisplayCoarseRange { high_dynamic_range: Some(false), gamut: None }),
            ..Default::default()
        };
        assert_eq!(display_range(None, &sdr), Some(false));
    }

    #[test]
    fn decoding_keeps_extended_values_and_swaps_bgra() {
        let pitch = 256;
        let mut f16 = vec![0u8; pitch as usize];
        for (i, v) in [1.825f32, 0.5, 0., 1.].into_iter().enumerate() {
            f16[i * 2..i * 2 + 2].copy_from_slice(&half::f16::from_f32(v).to_le_bytes());
        }
        let rgb = decode(&f16, 1, pitch, w::TextureFormat::Rgba16Float);
        assert!((rgb[0] - 1.825).abs() < 2e-3 && rgb[1] == 0.5 && rgb[2] == 0.);
        let mut bgra = vec![0u8; pitch as usize];
        bgra[..4].copy_from_slice(&[10, 20, 255, 255]);
        assert_eq!(decode(&bgra, 1, pitch, w::TextureFormat::Bgra8Unorm), vec![1., 20. / 255., 10. / 255.]);
        let report = highlights(&rgb);
        assert!((report["peak"].as_f64().unwrap() - 4.).abs() < 0.02);
        assert_eq!(report["aboveWhite"], 1.);
    }
}
