//! A graphics device, its compute kernels and the way back to memory.
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicU32, Ordering::Relaxed},
};
use render::broken_off;
use wgpu as w;

pub type Res<T> = Result<T, String>;

pub struct Gpu {
    pub name: String,
    pub backend: String,
    pub device: w::Device,
    pub queue: w::Queue,
    /// The first thing that went wrong on the device.
    fault: Arc<Mutex<Option<String>>>,
    /// How much of its work was lost at the last look, and whether that was
    /// since `whole` began.
    lost: AtomicU32,
    cut: AtomicBool,
    #[cfg(test)]
    pretend: AtomicU32,
}
/// Groups of cells in one piece of work, unless a single kernel has more. Long
/// pieces are the ones that a system breaks off.
const PIECE: u64 = 24_000;
const TRIES: u32 = 5;
/// Storage buffers that one of the kernels uses at once.
const BUFFERS: u32 = 13;

impl Gpu {
    pub fn new((info, device, queue): (w::AdapterInfo, w::Device, w::Queue)) -> Res<Self> {
        let have = device.limits().max_storage_buffers_per_shader_stage;
        if have < BUFFERS {
            return Err(format!("{} offers {have} storage buffers to a shader, and the simulator needs {BUFFERS}", info.name));
        }
        let fault = Arc::new(Mutex::new(None));
        let (errors, loss) = (fault.clone(), fault.clone());
        let first = |slot: &Mutex<Option<String>>, text: String| {
            slot.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert(text);
        };
        device.on_uncaptured_error(Arc::new(move |e: w::Error| first(&errors, e.to_string())));
        device.set_device_lost_callback(move |reason, message| first(&loss, format!("device_lost: {reason:?} {message}")));
        Ok(Self {
            name: info.name,
            backend: format!("{:?}", info.backend),
            device,
            queue,
            fault,
            lost: 0.into(),
            cut: false.into(),
            #[cfg(test)]
            pretend: 0.into(),
        })
    }
    /// A device of its own, for tests and examples. The authoring player hands
    /// over the one that the engine chose.
    pub fn open() -> Res<Self> {
        let instance = w::Instance::new(w::InstanceDescriptor::new_without_display_handle_from_env());
        let options = w::RequestAdapterOptions { power_preference: w::PowerPreference::HighPerformance, ..Default::default() };
        let adapter = ready(instance.request_adapter(&options)).map_err(|e| e.to_string())?;
        let want = w::DeviceDescriptor { label: Some("fluid studio"), required_limits: adapter.limits(), ..Default::default() };
        let (device, queue) = ready(broken_off::request_device(&adapter, &want)).map_err(|e| e.to_string())?;
        Self::new((adapter.get_info(), device, queue))
    }
    /// Errors of the device reach nobody unless somebody asks.
    pub fn check(&self) -> Res<()> {
        match &*self.fault.lock().unwrap_or_else(|e| e.into_inner()) {
            Some(text) => Err(text.clone()),
            None => Ok(()),
        }
    }
    /// Do something that ends with a `fetch`, and do it again from its start
    /// if the system broke it off.
    pub fn whole<T>(&self, mut what: impl FnMut() -> Res<T>) -> Res<T> {
        for n in 0..TRIES {
            self.cut.store(false, Relaxed);
            let done = what();
            if !self.cut.load(Relaxed) {
                return done;
            }
            broken_off::rest(n);
        }
        // Who called this one need not begin again as well.
        self.cut.store(false, Relaxed);
        Err(format!("{}, {TRIES} times in a row. Try again when less runs beside it, or with larger cells", broken_off::WHY))
    }
    /// Zeros, for shaders to read and write.
    pub fn buffer(&self, name: &str, bytes: u64) -> w::Buffer {
        use w::BufferUsages as U;
        self.device.create_buffer(&w::BufferDescriptor { label: Some(name), size: bytes.max(16), usage: U::STORAGE | U::COPY_SRC | U::COPY_DST, mapped_at_creation: false })
    }
    pub fn filled<T: bytemuck::Pod>(&self, name: &str, data: &[T]) -> w::Buffer {
        self.with(name, bytemuck::cast_slice(data), w::BufferUsages::STORAGE | w::BufferUsages::COPY_SRC | w::BufferUsages::COPY_DST)
    }
    pub fn uniform<T: bytemuck::Pod>(&self, data: &T) -> w::Buffer {
        self.with("settings", bytemuck::bytes_of(data), w::BufferUsages::UNIFORM)
    }
    fn with(&self, name: &str, data: &[u8], usage: w::BufferUsages) -> w::Buffer {
        let size = (data.len() as u64).next_multiple_of(16).max(16);
        let buffer = self.device.create_buffer(&w::BufferDescriptor { label: Some(name), size, usage, mapped_at_creation: true });
        if let Ok(mut to) = buffer.get_mapped_range_mut(..data.len() as u64) {
            to.copy_from_slice(data);
        }
        buffer.unmap();
        buffer
    }
    pub fn kernel(&self, name: &str, code: &str, entry: &str, uses: &str) -> Kernel {
        let module = self.device.create_shader_module(w::ShaderModuleDescriptor { label: Some(name), source: w::ShaderSource::Wgsl(code.into()) });
        // The device's own error does not say where.
        let said = ready(module.get_compilation_info());
        if let Some(m) = said.messages.iter().find(|m| m.message_type == w::CompilationMessageType::Error) {
            let line = m.location.map_or(0, |l| l.line_number);
            let text = code.lines().nth((line as usize).saturating_sub(1)).unwrap_or_default();
            self.fault.lock().unwrap_or_else(|e| e.into_inner()).replace(format!("the shader {name} does not compile: {} at line {line}: {text}", m.message));
        }
        self.kernel_of(&module, name, entry, uses)
    }
    /// `uses` has a letter for each binding: `u` settings, `r` a buffer to
    /// read, `w` one to write.
    pub fn kernel_of(&self, module: &w::ShaderModule, name: &str, entry: &str, uses: &str) -> Kernel {
        let entries: Vec<_> = uses
            .chars()
            .enumerate()
            .map(|(i, c)| w::BindGroupLayoutEntry {
                binding: i as u32,
                visibility: w::ShaderStages::COMPUTE,
                ty: w::BindingType::Buffer {
                    ty: if c == 'u' { w::BufferBindingType::Uniform } else { w::BufferBindingType::Storage { read_only: c == 'r' } },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            })
            .collect();
        let layout = self.device.create_bind_group_layout(&w::BindGroupLayoutDescriptor { label: Some(name), entries: &entries });
        let whole = self.device.create_pipeline_layout(&w::PipelineLayoutDescriptor { label: Some(name), bind_group_layouts: &[Some(&layout)], immediate_size: 0 });
        let pipeline = self.device.create_compute_pipeline(&w::ComputePipelineDescriptor {
            label: Some(name),
            layout: Some(&whole),
            module,
            entry_point: Some(entry),
            compilation_options: Default::default(),
            cache: None,
        });
        Kernel { pipeline, layout }
    }
    pub fn work(&self) -> Work<'_> {
        Work { gpu: self, encoder: self.device.create_command_encoder(&Default::default()), groups: 0 }
    }
    /// Bytes of a buffer, once everything before has run. An error if some of
    /// it did not.
    pub fn fetch(&self, from: &[(&w::Buffer, u64)]) -> Res<Vec<Vec<u8>>> {
        let mut encoder = self.device.create_command_encoder(&Default::default());
        let back: Vec<_> = from
            .iter()
            .map(|(b, size)| {
                let to = self.device.create_buffer(&w::BufferDescriptor { label: Some("back"), size: (*size).max(4), usage: w::BufferUsages::MAP_READ | w::BufferUsages::COPY_DST, mapped_at_creation: false });
                if *size > 0 {
                    encoder.copy_buffer_to_buffer(b, 0, &to, 0, *size);
                }
                to
            })
            .collect();
        self.queue.submit([encoder.finish()]);
        for b in &back {
            b.map_async(w::MapMode::Read, .., |_| ());
        }
        self.device.poll(w::PollType::wait_indefinitely()).map_err(|e| e.to_string())?;
        self.check()?;
        let read = |(b, (_, size)): (&w::Buffer, &(&w::Buffer, u64))| Ok(b.get_mapped_range(..*size).map_err(|e| e.to_string())?.to_vec());
        let out = back.iter().zip(from).map(read).collect();
        let lost = self.losses();
        if self.lost.swap(lost, Relaxed) != lost {
            self.cut.store(true, Relaxed);
        }
        if self.cut.load(Relaxed) { Err(broken_off::WHY.into()) } else { out }
    }
    fn losses(&self) -> u32 {
        let lost = broken_off::count(&self.device);
        #[cfg(test)]
        let lost = lost + self.pretend.load(Relaxed);
        lost
    }
    /// Wait until everything has run.
    pub fn finish(&self) -> Res<()> {
        self.device.poll(w::PollType::wait_indefinitely()).map_err(|e| e.to_string())?;
        self.check()
    }
}

pub struct Kernel {
    pipeline: w::ComputePipeline,
    layout: w::BindGroupLayout,
}
/// A list of kernels to run, one after another.
pub struct Work<'a> {
    gpu: &'a Gpu,
    pub encoder: w::CommandEncoder,
    groups: u64,
}
/// Bricks along x of a dispatch. The limit is 65,535 on every card.
pub const ROW: u32 = 32_768;
impl Work<'_> {
    pub fn run(&mut self, kernel: &Kernel, buffers: &[&w::Buffer], groups: [u32; 3]) {
        if groups.contains(&0) {
            return;
        }
        let more: u64 = groups.iter().map(|g| u64::from(*g)).product();
        if self.groups > 0 && self.groups + more > PIECE {
            let next = self.gpu.device.create_command_encoder(&Default::default());
            self.gpu.queue.submit([std::mem::replace(&mut self.encoder, next).finish()]);
            self.groups = 0;
        }
        self.groups += more;
        let entries: Vec<_> = buffers.iter().enumerate().map(|(i, b)| w::BindGroupEntry { binding: i as u32, resource: b.as_entire_binding() }).collect();
        let group = self.gpu.device.create_bind_group(&w::BindGroupDescriptor { label: None, layout: &kernel.layout, entries: &entries });
        let mut pass = self.encoder.begin_compute_pass(&Default::default());
        pass.set_pipeline(&kernel.pipeline);
        pass.set_bind_group(0, &group, &[]);
        pass.dispatch_workgroups(groups[0], groups[1], groups[2]);
    }
    /// Run over `count` bricks, each as two groups of 8 by 8 by 4 cells.
    pub fn bricks(&mut self, kernel: &Kernel, buffers: &[&w::Buffer], count: u32) {
        self.run(kernel, buffers, [count.min(ROW), count.div_ceil(ROW), 2]);
    }
    pub fn go(self) {
        self.gpu.queue.submit([self.encoder.finish()]);
    }
}

pub fn ready<T>(future: impl Future<Output = T>) -> T {
    let mut future = std::pin::pin!(future);
    let mut task = std::task::Context::from_waker(std::task::Waker::noop());
    loop {
        if let std::task::Poll::Ready(v) = future.as_mut().poll(&mut task) {
            return v;
        }
        std::thread::yield_now();
    }
}

#[cfg(test)]
#[path = "device_tests.rs"]
mod tests;
