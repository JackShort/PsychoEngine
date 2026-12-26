//! Keep what DXC compiles for Direct3D 12 on disk.
//!
//! DXC takes seconds of processor time for each large shader, and neither
//! Windows nor wgpu keeps its output: only the driver's step after it is
//! cached. wgpu loads DXC from a DLL it is given by path. It is given the
//! program itself, which exports the `DxcCreateInstance` below. That one answers
//! from the disk, or asks the real `dxcompiler.dll`.
//!
//! A file is named by a digest of the compiler, its arguments and the HLSL,
//! and starts with a digest of its contents. Any other file is ignored and
//! replaced. `PSYCHOENGINE_SHADER_CACHE` names another folder, or is `off`.
use super::DxilStats;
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
use wgpu as wg;
use windows_core::{BOOL, GUID, HRESULT, Interface, OutRef, PCSTR, PCWSTR, Ref, Result, implement, s};

/// All games share the folder: most shaders are the engine's. It is not the one
/// of the players from before Venom.
const USUAL: &str = "PsychoEngine/dxil-cache";
const LIMIT: u64 = 256 << 20;
const DIGEST: usize = 32;
type Create = unsafe extern "system" fn(*const GUID, *const GUID, *mut *mut c_void) -> HRESULT;

/// Hits, misses, unsigned shaders that are not kept, and the microseconds of
/// compiling and of reading: the order of `PeWgpuDxilStats` in raw.blood.
static ALL: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];
thread_local! {
    static HERE: Cell<[u64; 5]> = const { Cell::new([0; 5]) };
}
const HIT: usize = 0;
const MISS: usize = 1;
const UNSIGNED: usize = 2;
const COMPILING: usize = 3;
const READING: usize = 4;

fn add(what: usize, n: u64) {
    ALL[what].fetch_add(n, Ordering::Relaxed);
    HERE.with(|here| {
        let mut all = here.get();
        all[what] += n;
        here.set(all);
    });
}
/// Since the program began, over all threads.
pub fn total() -> DxilStats {
    DxilStats(std::array::from_fn(|i| ALL[i].load(Ordering::Relaxed)))
}
/// The part of this thread.
pub fn here() -> DxilStats {
    DxilStats(HERE.with(Cell::get))
}

struct Dxc {
    create: Create,
    /// Tells builds of the compiler apart.
    build: String,
}
const USUAL_DLL: &str = "dxcompiler.dll";
/// Where the first context wants the real compiler from.
static WANTED: OnceLock<String> = OnceLock::new();
/// The real compiler, loaded once: the wanted one, or the one beside the program
/// or on the DLL search path.
fn dxc() -> std::result::Result<&'static Dxc, &'static str> {
    static DXC: OnceLock<std::result::Result<Dxc, &'static str>> = OnceLock::new();
    DXC.get_or_init(|| {
        let name = windows_core::HSTRING::from(WANTED.get().map_or(USUAL_DLL, String::as_str));
        // SAFETY: The name is a string, the DLL is never unloaded, and
        // DxcCreateInstance has this signature in every DXC.
        unsafe {
            let library = LoadLibraryW(&name).map_err(|_| "dxcompiler.dll is not beside the program")?;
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
/// How wgpu compiles for Direct3D 12: with DXC through the cache below. A
/// `WGPU_DX12_COMPILER` in the environment chooses for itself.
pub fn choose(path: Option<&str>, compiler: &mut wg::Dx12Compiler) {
    if wg::Dx12Compiler::from_env().is_some() {
        return;
    }
    let me = std::env::current_exe().ok();
    // This program is no compiler, and would ask itself for ever.
    let path = path.filter(|p| me.as_deref() != Some(Path::new(p)));
    let loaded = WANTED.get_or_init(|| path.unwrap_or(USUAL_DLL).into());
    if let Some(path) = path.filter(|p| p != loaded) {
        // Another compiler than the one that is loaded: without the cache.
        *compiler = wg::Dx12Compiler::DynamicDxc { dxc_path: path.into() };
        return;
    }
    *compiler = match (dxc(), me) {
        // It is enough for simple shaders. wgpu would stop at a DXC it cannot use.
        (Err(_), _) => wg::Dx12Compiler::Fxc,
        (_, Some(me)) if available() => wg::Dx12Compiler::DynamicDxc { dxc_path: me.to_string_lossy().into_owned() },
        _ => wg::Dx12Compiler::DynamicDxc { dxc_path: loaded.clone() },
    };
}
/// Whether compiled shaders are kept: there is a compiler and a folder, and the
/// program exports the function below.
pub fn available() -> bool {
    // SAFETY: No name means this executable, which stays loaded.
    dxc().is_ok() && folder().is_some() && unsafe { GetModuleHandleW(None).is_ok_and(|me| GetProcAddress(me, s!("DxcCreateInstance")).is_some()) }
}
fn folder() -> Option<&'static Path> {
    static FOLDER: OnceLock<Option<PathBuf>> = OnceLock::new();
    FOLDER
        .get_or_init(|| {
            let folder = match std::env::var_os("PSYCHOENGINE_SHADER_CACHE").filter(|v| !v.is_empty()) {
                Some(choice) if choice.eq_ignore_ascii_case("off") => return None,
                Some(choice) => choice.into(),
                None => Path::new(&std::env::var_os("LOCALAPPDATA")?).join(USUAL),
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
        add(UNSIGNED, 1);
        return;
    }
    let part = path.with_extension(format!("{}-{}.part", std::process::id(), COUNT.fetch_add(1, Ordering::Relaxed)));
    let whole = [blake3::hash(dxil).as_bytes(), dxil].concat();
    if std::fs::write(&part, whole).and_then(|()| std::fs::rename(&part, path)).is_err() {
        let _ = std::fs::remove_file(&part);
    }
}

// Asks the linker of the program to export the function below, as a static
// library cannot do it any other way. The section has no symbol, as LLD throws it
// away and would miss one.
std::arch::global_asm!(".section .drectve,\"yn\"", ".ascii \" /EXPORT:DxcCreateInstance \"", ".text");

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
                for unit in argument.as_wide() {
                    key.update(&unit.to_le_bytes());
                }
                key.update(&[0; 2]);
            }
            let path = self.folder.join(format!("{}.dxil", key.update(text).finalize().to_hex()));
            let read_start = Instant::now();
            if let Some(dxil) = read(&path) {
                add(HIT, 1);
                add(READING, read_start.elapsed().as_micros() as u64);
                return IDxcResult::from(Found(IDxcBlobUtf8::from(Bytes(dxil)))).query(interface, result).ok();
            }
            let compile_start = Instant::now();
            let compiled: Result<IDxcResult> = self.inner.Compile(source, Some(arguments), include.as_ref());
            add(MISS, 1);
            add(COMPILING, compile_start.elapsed().as_micros() as u64);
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
    use windows_core::w;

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
        let Ok(dxc) = dxc() else { return println!("skipped: dxcompiler.dll is not on the search path") };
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
            let before = here().0;
            assert_eq!(compile(&compiler, code).unwrap(), b"DXBC0123456789abcdef-kept");
            assert_eq!([here().0[HIT] - before[HIT], here().0[MISS] - before[MISS]], [1, 0]);
            std::fs::write(file, &kept[..kept.len() - 1]).unwrap();
            let before = here().0;
            assert_eq!(compile(&compiler, code).unwrap(), first);
            assert_eq!([here().0[HIT] - before[HIT], here().0[MISS] - before[MISS]], [0, 1]);
            assert_eq!(std::fs::read(file).unwrap(), kept);
        }
        std::fs::remove_dir_all(folder).unwrap();
    }
    #[test]
    fn unsigned_shaders_are_not_kept_and_the_oldest_files_go_first() {
        let folder = temp("trim");
        let before = here().0;
        write(&folder.join("unsigned.dxil"), &[b"DXBC".as_slice(), &[0; 60]].concat());
        assert_eq!(here().0[UNSIGNED] - before[UNSIGNED], 1);
        assert!(total().0[UNSIGNED] >= 1);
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
}
