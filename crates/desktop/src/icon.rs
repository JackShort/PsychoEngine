//! The program's icon: the game's own when the export carries one in
//! `desktop/icon.png`, otherwise the PsychoEngine seal built into the player.
//! Windows and X11 take it as the window icon. macOS shows it in the Dock.
//! Wayland takes window icons from desktop entries only, so it is unused there.
use crate::bundle::{Bundle, Res};
use std::io::Cursor;
use winit::window::{Icon, WindowAttributes};

/// The file an export may add beside the game's cooked files.
pub const FILE: &str = "desktop/icon.png";
const SEAL: &[u8] = include_bytes!("../../../assets/favicons/icon-512.png");

pub struct Chosen {
    /// The encoded image, which only the macOS Dock takes.
    pub png: Vec<u8>,
    /// `game` or `default`.
    pub source: &'static str,
    pub width: u32,
    pub height: u32,
    rgba: Vec<u8>,
}
fn decode(png: &[u8]) -> Res<(u32, u32, Vec<u8>)> {
    let mut decoder = png::Decoder::new(Cursor::new(png));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().map_err(|e| e.to_string())?;
    let mut data = vec![0; reader.output_buffer_size().ok_or("icon too large")?];
    let info = reader.next_frame(&mut data).map_err(|e| e.to_string())?;
    let (w, h) = (info.width, info.height);
    if w.min(h) < 16 || w.max(h) > 4096 {
        return Err("an icon is 16 to 4096 pixels on a side".into());
    }
    let pixels = (w * h) as usize;
    let rgba = match info.color_type {
        png::ColorType::Rgba => data[..pixels * 4].to_vec(),
        png::ColorType::Rgb => data[..pixels * 3].chunks(3).flat_map(|p| [p[0], p[1], p[2], 255]).collect(),
        png::ColorType::GrayscaleAlpha => data[..pixels * 2].chunks(2).flat_map(|p| [p[0], p[0], p[0], p[1]]).collect(),
        png::ColorType::Grayscale => data[..pixels].iter().flat_map(|&g| [g, g, g, 255]).collect(),
        png::ColorType::Indexed => return Err("unexpanded palette".into()),
    };
    Ok((w, h, rgba))
}
/// The game's icon if it has a readable one, else the seal. A broken game
/// icon is reported and replaced, never fatal.
pub fn choose(bundle: &Bundle) -> Chosen {
    if bundle.has(FILE) {
        match bundle.read(FILE).and_then(|png| decode(&png).map(|d| (png, d))) {
            Ok((png, (width, height, rgba))) => return Chosen { png, source: "game", width, height, rgba },
            Err(reason) => render::journal::say(&format!("icon: {reason}. Using the default icon.")),
        }
    }
    let (width, height, rgba) = decode(SEAL).expect("built-in icon");
    Chosen { png: SEAL.to_vec(), source: "default", width, height, rgba }
}
/// macOS draws an icon's artwork in 824 of its 1024 pixels, with a clear
/// margin around it. Windows and X11 icons fill their square.
const GRID: f64 = 824. / 1024.;
/// True when the outer band of a square icon is fully transparent, so the
/// artwork already leaves the margin macOS expects.
pub fn margined(side: u32, rgba: &[u8]) -> bool {
    let band = (side as f64 * (1. - GRID) / 2. * 0.8).floor().max(1.) as u32;
    (0..side).all(|y| (0..side).all(|x| (x >= band && x < side - band && y >= band && y < side - band) || rgba[((y * side + x) * 4 + 3) as usize] == 0))
}
/// A square icon centred on the macOS grid, on a larger transparent canvas.
/// The image keeps its pixels; the Dock scales the result.
pub fn on_grid(side: u32, rgba: &[u8]) -> (u32, Vec<u8>) {
    let canvas = (side as f64 / GRID).round() as u32;
    let offset = (canvas - side) / 2;
    let mut out = vec![0u8; (canvas * canvas * 4) as usize];
    for y in 0..side {
        let from = (y * side * 4) as usize;
        let to = (((y + offset) * canvas + offset) * 4) as usize;
        out[to..to + side as usize * 4].copy_from_slice(&rgba[from..from + side as usize * 4]);
    }
    (canvas, out)
}
impl Chosen {
    /// Width, height and RGBA with straight alpha.
    pub fn image(&self) -> (u32, u32, Vec<u8>) {
        (self.width, self.height, self.rgba.clone())
    }
    /// The image the Dock shows: the icon itself when it already has the
    /// macOS margin, otherwise the icon placed on the grid.
    pub fn dock_png(&self) -> Vec<u8> {
        if self.width != self.height || margined(self.width, &self.rgba) {
            return self.png.clone();
        }
        let (side, rgba) = on_grid(self.width, &self.rgba);
        let mut out = vec![];
        let mut encoder = png::Encoder::new(&mut out, side, side);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        match encoder.write_header().and_then(|mut w| w.write_image_data(&rgba)) {
            Ok(()) => out,
            Err(_) => self.png.clone(),
        }
    }
    pub fn attributes(&self, attributes: WindowAttributes) -> WindowAttributes {
        let icon = || Icon::from_rgba(self.rgba.clone(), self.width, self.height).ok();
        // Windows draws the title bar from the small icon and the taskbar from the large one.
        #[cfg(target_os = "windows")]
        let attributes = winit::platform::windows::WindowAttributesExtWindows::with_taskbar_icon(attributes, icon());
        attributes.with_window_icon(icon())
    }
    /// The Dock and application switcher icon. Inside an application bundle
    /// macOS already shows the bundle's icon. Setting it again is harmless.
    #[cfg(target_os = "macos")]
    pub fn show(&self) {
        use objc2::ClassType;
        use objc2_app_kit::{NSApplication, NSImage};
        use objc2_foundation::{MainThreadMarker, NSData};
        let Some(main) = MainThreadMarker::new() else { return };
        let data = NSData::with_bytes(&self.dock_png());
        if let Some(image) = NSImage::initWithData(NSImage::alloc(), &data) {
            // SAFETY: called on the main thread with a valid image.
            unsafe { NSApplication::sharedApplication(main).setApplicationIconImage(Some(&image)) }
        }
    }
    #[cfg(not(target_os = "macos"))]
    pub fn show(&self) {}
}

#[cfg(test)]
fn png_of(side: u32, rgba: &[u8]) -> Vec<u8> {
    let mut out = vec![];
    let mut encoder = png::Encoder::new(&mut out, side, side);
    encoder.set_color(png::ColorType::Rgba);
    encoder.write_header().and_then(|mut w| w.write_image_data(rgba)).unwrap();
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn seal_decodes() {
        let (w, h, rgba) = super::decode(super::SEAL).unwrap();
        assert_eq!((w, h, rgba.len()), (512, 512, 512 * 512 * 4));
    }
    #[test]
    fn dock_icon_keeps_the_macos_margin() {
        let (_, _, rgba) = super::decode(super::SEAL).unwrap();
        // The seal fills its square, so the Dock gets it on the grid.
        assert!(!super::margined(512, &rgba));
        let (side, grid) = super::on_grid(512, &rgba);
        assert_eq!(side, 636);
        assert!(super::margined(side, &grid));
        let at = |x: u32, y: u32| grid[((y * side + x) * 4 + 3) as usize];
        assert_eq!((at(0, 0), at(61, 318), at(318, 61)), (0, 0, 0));
        assert_eq!(at(318, 318), 255);
        // An icon that already has the margin is left as it is.
        let png = super::png_of(side, &grid);
        let chosen = super::Chosen { rgba: grid.clone(), png: png.clone(), source: "game", width: side, height: side };
        assert_eq!(chosen.dock_png(), png);
    }
}
