//! Keep what DXC compiles for Direct3D 12 on disk.
//!
//! DXC takes seconds of processor time for each forward shader, and neither
//! Windows nor wgpu keeps its output: only the driver's step after it is
//! cached. wgpu loads DXC from a DLL it is given by path. The player gives it
//! its own executable, which exports `DxcCreateInstance` (see the desktop
//! crate's build.rs), so wgpu gets the compiler below. That one answers from
//! the disk, or asks the real `dxcompiler.dll`.
//!
//! A file is named by a digest of the compiler, its arguments and the HLSL,
//! and starts with a digest of its contents. Any other file is ignored and
//! replaced. `PSYCHOENGINE_SHADER_CACHE` names another folder, or is `off`.
use std::{
    cell::Cell,
    ffi::c_void,
    path::{Path, PathBuf},
    sync::{
        OnceLock,
        atomic::{AtomicU32, AtomicU64, Ordering},
    },
    time::{Duration, Instant, SystemTime},
};
use windows::Win32::{
    Foundation::{E_NOTIMPL, S_OK},
    Graphics::Direct3D::Dxc::*,
    System::LibraryLoader::{GetModuleFileNameW, GetModuleHandleW, GetProcAddress, LoadLibraryW},
};
use windows_core::{BOOL, GUID, HRESULT, Interface, OutRef, PCSTR, PCWSTR, Ref, Result, implement, s, w};

/// All games share the folder: most shaders are the engine's.
const LIMIT: u64 = 256 << 20;
const DIGEST: usize = 32;
type Create = unsafe extern "system" fn(*const GUID, *const GUID, *mut *mut c_void) -> HRESULT;

/// Cumulative DXIL disk-cache counters and durations in microseconds.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DxilStats {
    pub hits: u64,
    pub misses: u64,
    pub unsigned_skipped: u64,
    pub compile_us: u64,
    pub read_us: u64,
}
impl DxilStats {
    pub fn compile_ms(&self) -> f64 {
        self.compile_us as f64 / 1000.0
    }
    pub fn read_ms(&self) -> f64 {
        self.read_us as f64 / 1000.0
    }
}

static HITS: AtomicU64 = AtomicU64::new(0);
static MISSES: AtomicU64 = AtomicU64::new(0);
static UNSIGNED_SKIPPED: AtomicU64 = AtomicU64::new(0);
static COMPILE_US: AtomicU64 = AtomicU64::new(0);
static READ_US: AtomicU64 = AtomicU64::new(0);

thread_local! {
    static THREAD_STATS: Cell<DxilStats> = const {
        Cell::new(DxilStats {
            hits: 0,
            misses: 0,
            unsigned_skipped: 0,
            compile_us: 0,
            read_us: 0,
        })
    };
}

fn duration_us(elapsed: Duration) -> u64 {
    u64::try_from(elapsed.as_micros()).unwrap_or(u64::MAX)
}

fn record_hit(read_us: u64) {
    HITS.fetch_add(1, Ordering::Relaxed);
    READ_US.fetch_add(read_us, Ordering::Relaxed);
    THREAD_STATS.with(|stats| {
        let mut current = stats.get();
        current.hits = current.hits.saturating_add(1);
        current.read_us = current.read_us.saturating_add(read_us);
        stats.set(current);
    });
}

fn record_miss(compile_us: u64) {
    MISSES.fetch_add(1, Ordering::Relaxed);
    COMPILE_US.fetch_add(compile_us, Ordering::Relaxed);
    THREAD_STATS.with(|stats| {
        let mut current = stats.get();
        current.misses = current.misses.saturating_add(1);
        current.compile_us = current.compile_us.saturating_add(compile_us);
        stats.set(current);
    });
}

fn record_unsigned_skipped() {
    UNSIGNED_SKIPPED.fetch_add(1, Ordering::Relaxed);
    THREAD_STATS.with(|stats| {
        let mut current = stats.get();
        current.unsigned_skipped = current.unsigned_skipped.saturating_add(1);
        stats.set(current);
    });
}

/// Process-wide DXIL disk-cache totals.
pub fn global_stats() -> DxilStats {
    DxilStats {
        hits: HITS.load(Ordering::Relaxed),
        misses: MISSES.load(Ordering::Relaxed),
        unsigned_skipped: UNSIGNED_SKIPPED.load(Ordering::Relaxed),
        compile_us: COMPILE_US.load(Ordering::Relaxed),
        read_us: READ_US.load(Ordering::Relaxed),
    }
}

/// Cumulative DXIL disk-cache telemetry on the calling thread.
pub fn thread_snapshot() -> DxilStats {
    THREAD_STATS.with(Cell::get)
}

/// Saturating difference `after - before` between two DXIL telemetry snapshots.
pub fn stats_delta(before: DxilStats, after: DxilStats) -> DxilStats {
    DxilStats {
        hits: after.hits.saturating_sub(before.hits),
        misses: after.misses.saturating_sub(before.misses),
        unsigned_skipped: after.unsigned_skipped.saturating_sub(before.unsigned_skipped),
        compile_us: after.compile_us.saturating_sub(before.compile_us),
        read_us: after.read_us.saturating_sub(before.read_us),
    }
}

struct Dxc {
    create: Create,
    /// Tells builds of the compiler apart.
    build: String,
}
/// The real compiler, loaded once from beside the player or the DLL search path.
fn dxc() -> std::result::Result<&'static Dxc, &'static str> {
    static DXC: OnceLock<std::result::Result<Dxc, &'static str>> = OnceLock::new();
    DXC.get_or_init(|| {
        // SAFETY: The name is a string, the DLL is never unloaded, and
        // DxcCreateInstance has this signature in every DXC.
        unsafe {
            let library = LoadLibraryW(w!("dxcompiler.dll")).map_err(|_| "dxcompiler.dll is not beside the player")?;
            let create = GetProcAddress(library, s!("DxcCreateInstance")).ok_or("dxcompiler.dll is not the shader compiler")?;
            let create: Create = std::mem::transmute(create);
            let compiler: IDxcCompiler3 = instance(create, &CLSID_DxcCompiler).map_err(|_| "dxcompiler.dll is older than version 1.6")?;
            let (mut major, mut minor) = (0, 0);
            if let Ok(info) = compiler.cast::<IDxcVersionInfo>() {
                let _ = info.GetVersion(&mut major, &mut minor);
            }
            let mut name = vec![0; 32768];
            let length = GetModuleFileNameW(Some(library.into()), &mut name) as usize;
            let file = std::fs::metadata(String::from_utf16_lossy(&name[..length])).ok();
            let stamp = file.map(|f| (f.len(), f.modified().ok().and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())));
            Ok(Dxc { create, build: format!("{major}.{minor} {stamp:?}") })
        }
    })
    .as_ref()
    .map_err(|reason| *reason)
}
unsafe fn instance<T: Interface>(create: Create, class: &GUID) -> Result<T> {
    let mut made = std::ptr::null_mut();
    unsafe {
        create(class, &T::IID, &mut made).ok()?;
        Ok(T::from_raw(made))
    }
}
/// Why DXC cannot be used, if so. wgpu then compiles with FXC.
pub fn missing() -> Option<&'static str> {
    dxc().err()
}
/// What wgpu should load in place of `dxcompiler.dll`: this executable, if
/// it exports the function below and has a compiler to pass on to.
pub fn library() -> Option<PathBuf> {
    folder()?;
    dxc().ok()?;
    // SAFETY: No name means this executable, which stays loaded.
    unsafe { GetProcAddress(GetModuleHandleW(None).ok()?, s!("DxcCreateInstance")) }?;
    std::env::current_exe().ok()
}
fn folder() -> Option<&'static Path> {
    static FOLDER: OnceLock<Option<PathBuf>> = OnceLock::new();
    FOLDER
        .get_or_init(|| {
            let folder = match std::env::var_os("PSYCHOENGINE_SHADER_CACHE").filter(|v| !v.is_empty()) {
                Some(choice) if choice.eq_ignore_ascii_case("off") => return None,
                Some(choice) => choice.into(),
                None => Path::new(&std::env::var_os("LOCALAPPDATA")?).join("PsychoEngine/shader-cache"),
            };
            std::fs::create_dir_all(&folder).ok()?;
            let old = folder.clone();
            let _ = std::thread::Builder::new().spawn(move || trim(&old, LIMIT));
            Some(folder)
        })
        .as_deref()
}
/// Remove the files unused for longest until the rest fit in `limit`.
fn trim(folder: &Path, limit: u64) {
    let mut files: Vec<_> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|f| f.path().extension().is_some_and(|e| e == "dxil" || e == "part"))
        .filter_map(|f| f.metadata().ok().and_then(|m| Some((m.modified().ok()?, m.len(), f.path()))))
        .collect();
    files.sort();
    let mut total: u64 = files.iter().map(|f| f.1).sum();
    for (_, bytes, path) in files {
        if total <= limit {
            break;
        }
        if std::fs::remove_file(path).is_ok() {
            total -= bytes;
        }
    }
}

fn read(path: &Path) -> Option<Vec<u8>> {
    let mut data = std::fs::read(path).ok()?;
    if data.len() <= DIGEST || blake3::hash(&data[DIGEST..]).as_bytes() != &data[..DIGEST] {
        return None;
    }
    // `trim` goes by the last use, to the day.
    let now = SystemTime::now();
    let used = std::fs::metadata(path).and_then(|m| m.modified()).ok();
    if used.and_then(|t| now.duration_since(t).ok()).is_some_and(|age| age > Duration::from_secs(86400)) {
        let _ = std::fs::File::options().write(true).open(path).and_then(|f| f.set_modified(now));
    }
    data.drain(..DIGEST);
    Some(data)
}
/// Several threads and players write here, so a file appears complete or not at all.
fn write(path: &Path, dxil: &[u8]) {
    static COUNT: AtomicU32 = AtomicU32::new(0);
    // Without its signature Direct3D 12 refuses a shader, so it is not worth
    // keeping: the container's own digest stays zero.
    if dxil.len() < 20 || &dxil[..4] != b"DXBC" || dxil[4..20] == [0; 16] {
        record_unsigned_skipped();
        return;
    }
    let part = path.with_extension(format!("{}-{}.part", std::process::id(), COUNT.fetch_add(1, Ordering::Relaxed)));
    let whole = [blake3::hash(dxil).as_bytes(), dxil].concat();
    if std::fs::write(&part, whole).and_then(|()| std::fs::rename(&part, path)).is_err() {
        let _ = std::fs::remove_file(&part);
    }
}

/// Called by wgpu through its handle to this executable.
///
/// # Safety
/// As for DXC's own function: the first two point to GUIDs, the last to a pointer.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn DxcCreateInstance(class: *const GUID, interface: *const GUID, made: *mut *mut c_void) -> HRESULT {
    let Ok(dxc) = dxc() else { return E_NOTIMPL };
    // SAFETY: The caller's pointers are passed on, or read as it promises.
    unsafe {
        let Some(folder) = folder().filter(|_| *class == CLSID_DxcCompiler && *interface == IDxcCompiler3::IID) else {
            return (dxc.create)(class, interface, made);
        };
        match instance(dxc.create, &CLSID_DxcCompiler) {
            Ok(inner) => IDxcCompiler3::from(Compiler { inner, build: dxc.build.clone(), folder: folder.into() }).query(interface, made),
            Err(e) => e.code(),
        }
    }
}

#[implement(IDxcCompiler3, IDxcVersionInfo)]
struct Compiler {
    inner: IDxcCompiler3,
    build: String,
    folder: PathBuf,
}
impl IDxcCompiler3_Impl for Compiler_Impl {
    fn Compile(&self, source: *const DxcBuffer, arguments: *const PCWSTR, count: u32, include: Ref<IDxcIncludeHandler>, interface: *const GUID, result: *mut *mut c_void) -> Result<()> {
        // SAFETY: The caller gives a buffer, `count` strings and a place for
        // the result, as DXC's own Compile asks.
        unsafe {
            let arguments = if count == 0 { &[][..] } else { std::slice::from_raw_parts(arguments, count as usize) };
            let text = std::slice::from_raw_parts((*source).Ptr.cast::<u8>(), (*source).Size);
            let mut key = blake3::Hasher::new();
            for part in [self.build.as_bytes(), &(*source).Encoding.to_le_bytes(), &count.to_le_bytes()] {
                key.update(part);
            }
            for argument in arguments {
                key.update(bytemuck::cast_slice(argument.as_wide())).update(&[0; 2]);
            }
            let path = self.folder.join(format!("{}.dxil", key.update(text).finalize().to_hex()));
            let read_start = Instant::now();
            if let Some(dxil) = read(&path) {
                record_hit(duration_us(read_start.elapsed()));
                return IDxcResult::from(Found(IDxcBlobUtf8::from(Bytes(dxil)))).query(interface, result).ok();
            }
            let compile_start = Instant::now();
            let compiled: Result<IDxcResult> = self.inner.Compile(source, Some(arguments), include.as_ref());
            record_miss(duration_us(compile_start.elapsed()));
            let made = compiled?;
            if made.GetStatus()?.is_ok() {
                let mut object: Option<IDxcBlob> = None;
                made.GetOutput(DXC_OUT_OBJECT, &mut None, &mut object)?;
                if let Some(object) = object {
                    write(&path, std::slice::from_raw_parts(object.GetBufferPointer().cast(), object.GetBufferSize()));
                }
            }
            made.query(interface, result).ok()
        }
    }
    fn Disassemble(&self, _: *const DxcBuffer, _: *const GUID, _: *mut *mut c_void) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
}
impl IDxcVersionInfo_Impl for Compiler_Impl {
    fn GetVersion(&self, major: *mut u32, minor: *mut u32) -> Result<()> {
        // SAFETY: The caller's pointers go to the real compiler.
        unsafe { self.inner.cast::<IDxcVersionInfo>()?.GetVersion(major, minor) }
    }
    fn GetFlags(&self) -> Result<u32> {
        // SAFETY: It takes nothing.
        unsafe { self.inner.cast::<IDxcVersionInfo>()?.GetFlags() }
    }
}

/// The result of a compile that is on disk: the shader, and no errors.
#[implement(IDxcResult)]
struct Found(IDxcBlobUtf8);
impl IDxcOperationResult_Impl for Found_Impl {
    fn GetStatus(&self) -> Result<HRESULT> {
        Ok(S_OK)
    }
    fn GetResult(&self) -> Result<IDxcBlob> {
        self.0.cast()
    }
    fn GetErrorBuffer(&self) -> Result<IDxcBlobEncoding> {
        IDxcBlobUtf8::from(Bytes(vec![])).cast()
    }
}
impl IDxcResult_Impl for Found_Impl {
    fn HasOutput(&self, kind: DXC_OUT_KIND) -> BOOL {
        (kind == DXC_OUT_OBJECT || kind == DXC_OUT_ERRORS).into()
    }
    fn GetOutput(&self, kind: DXC_OUT_KIND, interface: *const GUID, object: *mut *mut c_void, name: OutRef<IDxcBlobUtf16>) -> Result<()> {
        let _ = name.write(None);
        let blob = match kind {
            DXC_OUT_OBJECT => self.0.clone(),
            DXC_OUT_ERRORS => IDxcBlobUtf8::from(Bytes(vec![])),
            _ => return Err(E_NOTIMPL.into()),
        };
        // SAFETY: The caller asks for an interface at a place it owns.
        unsafe { blob.query(interface, object).ok() }
    }
    fn GetNumOutputs(&self) -> u32 {
        2
    }
    fn GetOutputByIndex(&self, index: u32) -> DXC_OUT_KIND {
        if index == 0 { DXC_OUT_OBJECT } else { DXC_OUT_ERRORS }
    }
    fn PrimaryOutput(&self) -> DXC_OUT_KIND {
        DXC_OUT_OBJECT
    }
}
#[implement(IDxcBlobUtf8)]
struct Bytes(Vec<u8>);
impl IDxcBlob_Impl for Bytes_Impl {
    fn GetBufferPointer(&self) -> *mut c_void {
        self.0.as_ptr() as *mut c_void
    }
    fn GetBufferSize(&self) -> usize {
        self.0.len()
    }
}
impl IDxcBlobEncoding_Impl for Bytes_Impl {
    fn GetEncoding(&self, _: *mut BOOL, _: *mut DXC_CP) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
}
impl IDxcBlobUtf8_Impl for Bytes_Impl {
    fn GetStringPointer(&self) -> PCSTR {
        PCSTR(self.0.as_ptr())
    }
    fn GetStringLength(&self) -> usize {
        self.0.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("psychoengine-dxil-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        folder
    }
    fn files(folder: &Path) -> Vec<PathBuf> {
        std::fs::read_dir(folder).unwrap().map(|f| f.unwrap().path()).collect()
    }
    /// Compile as wgpu does, and return the shader or the errors.
    fn compile(compiler: &IDxcCompiler3, code: &str) -> std::result::Result<Vec<u8>, String> {
        let buffer = DxcBuffer { Ptr: code.as_ptr().cast(), Size: code.len(), Encoding: DXC_CP_UTF8.0 };
        unsafe {
            let made: IDxcResult = compiler.Compile(&buffer, Some(&[w!("-E"), w!("main"), w!("-T"), w!("cs_6_0")]), None).unwrap();
            let mut errors: Option<IDxcBlobUtf8> = None;
            made.GetOutput(DXC_OUT_ERRORS, &mut None, &mut errors).unwrap();
            let errors = errors.unwrap();
            if errors.GetStringLength() != 0 {
                return Err(String::from_utf8_lossy(std::slice::from_raw_parts(errors.GetStringPointer().0, errors.GetStringLength())).into());
            }
            let mut object: Option<IDxcBlob> = None;
            made.GetOutput(DXC_OUT_OBJECT, &mut None, &mut object).unwrap();
            let object = object.unwrap();
            Ok(std::slice::from_raw_parts(object.GetBufferPointer().cast::<u8>(), object.GetBufferSize()).to_vec())
        }
    }
    #[test]
    fn a_compiled_shader_comes_back_from_disk_and_a_damaged_one_is_replaced() {
        // Only where DXC is on the search path: Windows does not have it.
        let Ok(dxc) = dxc() else { return };
        let folder = temp("compile");
        let inner = unsafe { instance::<IDxcCompiler3>(dxc.create, &CLSID_DxcCompiler) }.unwrap();
        let compiler: IDxcCompiler3 = Compiler { inner, build: "test".into(), folder: folder.clone() }.into();
        let code = "RWStructuredBuffer<uint> o:register(u0); [numthreads(1,1,1)] void main(){o[0]=7;}";
        let first = compile(&compiler, code).unwrap();
        assert!(compile(&compiler, "nonsense").is_err());
        // Without dxil.dll the shader is unsigned, and is not kept.
        if first[4..20] != [0; 16] {
            let [file] = &files(&folder)[..] else { panic!("one shader compiled") };
            let kept = std::fs::read(file).unwrap();
            assert_eq!(kept[DIGEST..], first);
            // Prove the next one is read, by keeping something else in its place.
            write(file, b"DXBC0123456789abcdef-kept");
            let before_hit = thread_snapshot();
            assert_eq!(compile(&compiler, code).unwrap(), b"DXBC0123456789abcdef-kept");
            let hit_delta = stats_delta(before_hit, thread_snapshot());
            assert_eq!((hit_delta.hits, hit_delta.misses), (1, 0));
            std::fs::write(file, &kept[..kept.len() - 1]).unwrap();
            let before_miss = thread_snapshot();
            assert_eq!(compile(&compiler, code).unwrap(), first);
            let miss_delta = stats_delta(before_miss, thread_snapshot());
            assert_eq!((miss_delta.hits, miss_delta.misses), (0, 1));
            assert_eq!(std::fs::read(file).unwrap(), kept);
        }
        std::fs::remove_dir_all(folder).unwrap();
    }
    #[test]
    fn unsigned_shaders_are_not_kept_and_the_oldest_files_go_first() {
        let folder = temp("trim");
        let before = thread_snapshot();
        write(&folder.join("unsigned.dxil"), &[b"DXBC".as_slice(), &[0; 60]].concat());
        let delta = stats_delta(before, thread_snapshot());
        assert_eq!(delta.unsigned_skipped, 1);
        assert!(global_stats().unsigned_skipped >= 1);
        assert!(files(&folder).is_empty());
        for (age, name) in ["new", "old"].iter().enumerate() {
            let path = folder.join(name).with_extension("dxil");
            write(&path, &[b"DXBC".as_slice(), &[7; 60]].concat());
            let time = SystemTime::now() - Duration::from_secs(1000 * age as u64);
            std::fs::File::options().write(true).open(&path).unwrap().set_modified(time).unwrap();
        }
        trim(&folder, 200);
        assert_eq!(files(&folder).len(), 2);
        trim(&folder, 100);
        assert_eq!(files(&folder), [folder.join("new.dxil")]);
        assert_eq!(read(&folder.join("new.dxil")).unwrap().len(), 64);
        std::fs::remove_dir_all(folder).unwrap();
    }
    #[test]
    fn stats_delta_and_millisecond_conversions() {
        let before = DxilStats { hits: 2, misses: 5, unsigned_skipped: 1, compile_us: 12_500, read_us: 750 };
        let after = DxilStats { hits: 4, misses: 6, unsigned_skipped: 1, compile_us: 15_000, read_us: 1_250 };
        let delta = stats_delta(before, after);
        assert_eq!(delta, DxilStats { hits: 2, misses: 1, unsigned_skipped: 0, compile_us: 2_500, read_us: 500 });
        assert_eq!(delta.compile_ms(), 2.5);
        assert_eq!(delta.read_ms(), 0.5);
        assert_eq!(stats_delta(after, before), DxilStats::default());
    }
}
