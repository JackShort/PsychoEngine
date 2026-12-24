//! What a process that stays needs from Windows. It listens on a named pipe of its user, and
//! whoever creates the first instance of the name is the one that stays, so there is no lock.
//!
//! It runs from a copy of the program. Windows does not replace a file that runs, so a build or
//! an update of the engine would fail for as long as the process stays.
use crate::{checkpoint, transport::{pipe::{self, Listener, Stream, User}, protocol}};
use anyhow::{Context, Result, ensure};
use std::{
    env,
    ffi::{OsStr, OsString},
    fs::{self, File},
    io::{self, Write},
    mem,
    os::windows::{ffi::OsStrExt, io::AsRawHandle},
    path::{Path, PathBuf},
    ptr,
    time::Duration,
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE_FLAG_INHERIT, SetHandleInformation},
    Storage::FileSystem::{BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle},
    System::JobObjects::{
        IsProcessInJob, JOB_OBJECT_LIMIT_BREAKAWAY_OK, JOBOBJECT_BASIC_ACCOUNTING_INFORMATION,
        JOBOBJECT_BASIC_LIMIT_INFORMATION, JobObjectBasicAccountingInformation, JobObjectBasicLimitInformation,
        QueryInformationJobObject,
    },
    System::Threading::{
        CREATE_BREAKAWAY_FROM_JOB, CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW, CREATE_UNICODE_ENVIRONMENT,
        CreateProcessW, DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT, GetCurrentProcess,
        InitializeProcThreadAttributeList, PROC_THREAD_ATTRIBUTE_HANDLE_LIST, PROCESS_INFORMATION,
        STARTF_USESTDHANDLES, STARTUPINFOEXW, UpdateProcThreadAttribute,
    },
};

/// The copy has a name of its own, by which a user finds the process.
const PROGRAM: &str = "engine-resident.exe";

/// Who waits for an answer.
pub struct Caller(pipe::End);
impl Caller {
    pub(super) fn new(stream: &Stream) -> Option<Self> {
        stream.end().ok().map(Self)
    }
    pub fn gone(&self) -> io::Result<bool> {
        self.0.gone()
    }
}

/// What tells this program from any other, also from one that was built in its place.
fn identity(file: &File) -> Option<[u32; 7]> {
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { mem::zeroed() };
    let ok = unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } != 0;
    ok.then_some([
        info.dwVolumeSerialNumber, info.nFileIndexHigh, info.nFileIndexLow, info.nFileSizeHigh, info.nFileSizeLow,
        info.ftLastWriteTime.dwHighDateTime, info.ftLastWriteTime.dwLowDateTime,
    ])
}
/// Where the process of this user, program and environment listens. None for a command with
/// administrator rights: a process that kept them would do the work of commands without.
pub fn address(mut hash: blake3::Hasher) -> Option<PathBuf> {
    let user = User::current().ok()?;
    if user.elevated {
        return None;
    }
    hash.update(user.text().ok()?.as_bytes());
    for n in identity(checkpoint::pin()?)? {
        hash.update(&n.to_le_bytes());
    }
    Some(format!("{}pe-{}", protocol::PIPE_PREFIX, &hash.finalize().to_hex()[..16]).into())
}
pub(super) fn connect(at: &Path) -> Option<Stream> {
    pipe::dial(at).ok()
}
/// None if another process stays already.
pub fn claim(at: &Path) -> Result<Option<Listener>> {
    let listener = Listener::bind(at).ok();
    if listener.is_some() {
        let ours = env::current_exe()?;
        std::thread::spawn(move || {
            clean(&ours);
            leave_with_job();
        });
    }
    Ok(listener)
}
/// The pipe goes with its process.
pub fn found(_at: &Path) -> bool {
    true
}
pub fn leave(_at: &Path) {}
/// A stream of the pipe has its limits from the start.
pub fn limit(_stream: &mut Stream, _time: Duration) {}

fn folder() -> Option<PathBuf> {
    Some(PathBuf::from(env::var_os("LOCALAPPDATA")?).join("PsychoEngine").join("resident"))
}
/// A copy of this program for the process at `at`.
fn copy(at: &Path) -> Result<PathBuf> {
    let folder = folder().context("no folder for this user")?.join(at.file_name().context("no name")?);
    let to = folder.join(PROGRAM);
    if to.is_file() {
        return Ok(to);
    }
    fs::create_dir_all(&folder)?;
    let (ours, part) = (env::current_exe()?, folder.join(format!("{}.part", std::process::id())));
    let copied = (|| {
        fs::copy(&ours, &part)?;
        // Without this a computer that goes down now keeps the name and loses the contents.
        File::options().write(true).open(&part)?.sync_all()?;
        // A build may have put another program there since this one started.
        ensure!(checkpoint::pin().and_then(identity) == identity(&File::open(&ours)?), "the program was replaced");
        Ok(fs::rename(&part, &to)?)
    })();
    if copied.is_err() {
        let _ = fs::remove_file(&part);
    }
    // Another command may have been first.
    if to.is_file() { Ok(to) } else { copied.map(|()| to) }
}
/// Remove the copies of other programs, except those that run, and what a command that was
/// stopped left of its copy.
fn clean(ours: &Path) {
    let Some(all) = ours.parent().and_then(Path::parent) else { return };
    if folder().as_deref() != Some(all) {
        return;
    }
    for old in fs::read_dir(all).into_iter().flatten().flatten().map(|e| e.path()) {
        // Windows removes no file that runs or that somebody writes.
        for file in fs::read_dir(&old).into_iter().flatten().flatten().map(|e| e.path()) {
            if file != ours {
                let _ = fs::remove_file(file);
            }
        }
        // A folder with files in it stays.
        let _ = fs::remove_dir(&old);
    }
}

/// How many processes the job around this one holds. None if there is no job.
fn company() -> Option<u32> {
    let mut inside = 0;
    let mut job: JOBOBJECT_BASIC_ACCOUNTING_INFORMATION = unsafe { mem::zeroed() };
    let known = unsafe {
        IsProcessInJob(GetCurrentProcess(), ptr::null_mut(), &mut inside) != 0 && inside != 0
            && QueryInformationJobObject(ptr::null_mut(), JobObjectBasicAccountingInformation, (&raw mut job).cast(),
                size_of_val(&job) as u32, ptr::null_mut()) != 0
    };
    known.then_some(job.ActiveProcesses)
}
/// How the process gets out of the caller's job, or an error if it would stay there alone.
fn away() -> Result<u32> {
    let Some(company) = company() else { return Ok(0) };
    let mut job: JOBOBJECT_BASIC_LIMIT_INFORMATION = unsafe { mem::zeroed() };
    unsafe {
        QueryInformationJobObject(ptr::null_mut(), JobObjectBasicLimitInformation, (&raw mut job).cast(),
            size_of_val(&job) as u32, ptr::null_mut());
    }
    if job.LimitFlags & JOB_OBJECT_LIMIT_BREAKAWAY_OK != 0 {
        return Ok(CREATE_BREAKAWAY_FROM_JOB);
    }
    ensure!(company > 1, "nobody else is in the caller's job");
    Ok(0)
}
/// Some callers put a command in a job that nothing may leave, and wait until everything in it
/// has ended. So end as soon as only this process is left, with the host of its console.
fn leave_with_job() {
    while company().is_some_and(|n| n > 2) {
        std::thread::sleep(Duration::from_millis(200));
    }
    if company().is_some() {
        std::process::exit(0);
    }
}
fn wide(text: &OsStr) -> Vec<u16> {
    text.encode_wide().chain([0]).collect()
}
/// Start the copy without a window and hand it its first request. It gets that one handle of
/// this process, and no other: a shell that reads the output of a command waits until everyone
/// who holds it has gone.
pub fn start(at: &Path, first: &str) -> Result<()> {
    let away = away()?;
    let program = copy(at)?;
    // The copy cannot tell from its own place where the engine is.
    let home = OsString::from(crate::pack::root());
    let mut vars: Vec<_> = env::vars_os().filter(|(k, _)| !k.eq_ignore_ascii_case("ENGINE_HOME")).collect();
    vars.push(("ENGINE_HOME".into(), home));
    vars.sort_by_key(|(k, _)| k.to_ascii_uppercase());
    let mut block: Vec<u16> = vars.iter().flat_map(|(k, v)| k.encode_wide().chain([b'=' as u16]).chain(wide(v))).collect();
    block.push(0);
    let mut line = OsString::from("\"");
    line.push(&program);
    line.push("\" __resident ");
    line.push(at);
    let (name, mut line) = (wide(program.as_os_str()), wide(&line));
    let around = wide(program.parent().context("no folder")?.as_os_str());

    let (input, mut output) = io::pipe()?;
    let handle = input.as_raw_handle();
    unsafe {
        let mut size = 0;
        InitializeProcThreadAttributeList(ptr::null_mut(), 1, 0, &mut size);
        let mut list = vec![0usize; size.div_ceil(size_of::<usize>())];
        let list = list.as_mut_ptr().cast();
        let ready = SetHandleInformation(handle, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) != 0
            && InitializeProcThreadAttributeList(list, 1, 0, &mut size) != 0;
        if !ready {
            return Err(io::Error::last_os_error().into());
        }
        let mut info: STARTUPINFOEXW = mem::zeroed();
        info.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
        info.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        info.StartupInfo.hStdInput = handle;
        info.lpAttributeList = list;
        let mut child: PROCESS_INFORMATION = mem::zeroed();
        let mut started = UpdateProcThreadAttribute(list, 0, PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
            (&raw const handle).cast(), size_of_val(&handle), ptr::null_mut(), ptr::null()) != 0;
        let flags = CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP | CREATE_UNICODE_ENVIRONMENT | EXTENDED_STARTUPINFO_PRESENT | away;
        started = started
            && CreateProcessW(name.as_ptr(), line.as_mut_ptr(), ptr::null(), ptr::null(), 1, flags,
                block.as_ptr().cast(), around.as_ptr(), &info.StartupInfo, &mut child) != 0;
        let error = io::Error::last_os_error();
        DeleteProcThreadAttributeList(list);
        if !started {
            // It may be damaged. The next command makes a new one.
            let _ = fs::remove_file(&program);
            return Err(error).context("the process that stays could not start");
        }
        CloseHandle(child.hThread);
        CloseHandle(child.hProcess);
    }
    drop(input);
    Ok(writeln!(output, "{first}")?)
}
