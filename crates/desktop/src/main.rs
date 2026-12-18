mod bundle;
mod input;
mod levels;
mod pacing;
mod runtime;
use runtime::{FrameArgs, Runtime, Size};
use std::{path::PathBuf, sync::Arc, time::Instant};
use winit::{
    application::ApplicationHandler,
    dpi::LogicalSize,
    event::WindowEvent,
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop},
    window::{Window, WindowId},
};

struct App {
    content: PathBuf,
    capture: Option<PathBuf>,
    frames: u32,
    window: Option<Arc<Window>>,
    runtime: Option<Runtime>,
    camera: Option<serde_json::Value>,
    origin: Instant,
    sequence: u32,
}
fn size(window: &Window) -> Size {
    let s = window.inner_size();
    Size { width: s.width.max(64), height: s.height.max(48), resolve_width: s.width.max(64), resolve_height: s.height.max(48), scale: 0.88 }
}
impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() { return }
        let window = Arc::new(event_loop.create_window(Window::default_attributes().with_title("PsychoEngine").with_inner_size(LogicalSize::new(1280, 720))).unwrap());
        let bundle = bundle::Bundle::open(&self.content).unwrap();
        let (runtime, world) = Runtime::start(bundle, window.clone(), false, size(&window), |a, c| eprintln!("{a:.2} {c}")).unwrap();
        eprintln!("cameras {:?}", world.cameras);
        self.camera = world.cameras.first().map(|c| c.1.clone());
        self.runtime = Some(runtime);
        self.window = Some(window);
    }
    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::RedrawRequested => {
                let (Some(window), Some(rt)) = (&self.window, &mut self.runtime) else { return };
                self.sequence += 1;
                if self.sequence == self.frames { if let Some(v) = &mut rt.view { v.request_capture() } }
                let out = rt.frame(size(window), FrameArgs { time: self.origin.elapsed().as_secs_f64(), sequence: self.sequence, menu: true, camera: self.camera.clone(), cut: self.sequence == 1, rebuild: self.sequence == 1, ..Default::default() });
                match out { Ok(Some(_)) => {}, Ok(None) => eprintln!("skip"), Err(e) => { eprintln!("error {e}"); event_loop.exit() } }
                for e in rt.take_events() { if let runtime::Event::Notice { text, reason } = e { eprintln!("notice {text} {reason}") } }
                if let Some(v) = &mut rt.view {
                    v.pump();
                    if let Ok(Some(image)) = v.take_capture() {
                        if let Some(path) = &self.capture {
                            let mut e = png::Encoder::new(std::io::BufWriter::new(std::fs::File::create(path).unwrap()), image.width, image.height);
                            e.set_color(png::ColorType::Rgba);
                            e.write_header().unwrap().write_image_data(&image.rgba).unwrap();
                            eprintln!("captured {}x{}", image.width, image.height);
                        }
                        event_loop.exit();
                    }
                }
            }
            _ => {}
        }
    }
    fn about_to_wait(&mut self, _: &ActiveEventLoop) {
        if let Some(w) = &self.window { w.request_redraw() }
    }
}
fn main() {
    let args: Vec<String> = std::env::args().collect();
    let content = bundle::locate(Some(std::path::Path::new(&args[1]))).unwrap();
    let event_loop = EventLoop::new().unwrap();
    event_loop.set_control_flow(ControlFlow::Poll);
    let mut app = App { content, capture: args.get(2).map(PathBuf::from), frames: args.get(3).and_then(|s| s.parse().ok()).unwrap_or(120), window: None, runtime: None, camera: None, origin: Instant::now(), sequence: 0 };
    event_loop.run_app(&mut app).unwrap();
}
