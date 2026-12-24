#![cfg(windows)]
#![deny(clippy::all)]
//! The process that stays between single commands, as a user of Windows meets it.
//! `tests/e2e/sdk.py` compares its answers with those of commands that run by themselves.
use serde_json::{Value, json};
use std::{
    fs,
    io::{self, BufRead, BufReader, Read, Write},
    os::windows::io::AsRawHandle,
    path::PathBuf,
    process::{Command, Stdio},
    ptr, thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE_FLAG_INHERIT, SetHandleInformation},
    System::{
        JobObjects::{AssignProcessToJobObject, CreateJobObjectW},
        Pipes::GetNamedPipeServerProcessId,
        Threading::{OpenProcess, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE, TerminateProcess, WaitForSingleObject},
    },
};

/// An engine and a user's folder of its own, so that no other process is found or started.
struct Place {
    root: PathBuf,
    engine: PathBuf,
    session: Option<String>,
}
impl Place {
    fn new(label: &str) -> Self {
        let root = std::env::temp_dir().join(format!("pe-resident-{label}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let engine = root.join("engine.exe");
        fs::copy(env!("CARGO_BIN_EXE_engine"), &engine).unwrap();
        let mut place = Self { root, engine, session: None };
        let project = place.root.join("game");
        place.call("project.create", json!({"path":project,"template":"blank","requestKey":"new"}));
        let opened = place.call("session.open", json!({"project":project,"requestKey":"open"}));
        place.session = opened["session"].as_str().map(Into::into);
        place
    }
    fn command(&self, op: &str, args: Value) -> Command {
        let mut command = Command::new(&self.engine);
        command
            .env("ENGINE_STATE", self.root.join("state"))
            .env("ENGINE_HOME", concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
            .env("LOCALAPPDATA", self.root.join("local"))
            .env("ENGINE_RESIDENT", "1")
            .env_remove("ENGINE_SOCKET")
            .env_remove("ENGINE_SESSION");
        if let Some(id) = &self.session {
            command.args(["--session", id]);
        }
        command.arg(op);
        // No arguments here means that they come on standard input.
        if args.is_null() { command.args(["--args", "-"]) } else { command.arg(args.to_string()) };
        command
    }
    fn call(&self, op: &str, args: Value) -> Value {
        let out = self.command(op, args).output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success(), "{op}: {text}");
        serde_json::from_str(&text).unwrap()
    }
    fn step(&self, run: &Value, from: u64, ticks: u64) -> Value {
        self.call("run.step", json!({"run":run,"expectedTick":from,"ticks":ticks,"requestKey":format!("{from}+{ticks}")}))
    }
    /// The pipes that processes of this place could listen on. Each has a folder with its copy.
    fn pipes(&self) -> Vec<PathBuf> {
        let copies = fs::read_dir(self.root.join("local/PsychoEngine/resident")).into_iter().flatten().flatten();
        copies.map(|e| PathBuf::from(r"\\.\pipe\").join(e.file_name())).collect()
    }
    /// The number of the process that stays. Its first start can take longer than the command
    /// waits for it.
    fn resident(&self) -> u32 {
        let start = Instant::now();
        loop {
            if let Some(id) = self.found() {
                return id;
            }
            assert!(start.elapsed() < Duration::from_secs(20), "no process stayed");
            thread::sleep(Duration::from_millis(20));
        }
    }
    fn found(&self) -> Option<u32> {
        let found: Vec<_> = self.pipes().iter().filter_map(|at| {
            let pipe = fs::File::options().read(true).write(true).open(at).ok()?;
            let mut id = 0;
            (unsafe { GetNamedPipeServerProcessId(pipe.as_raw_handle(), &mut id) } != 0).then_some(id)
        }).collect();
        assert!(found.len() < 2, "{found:?}");
        found.first().copied()
    }
    fn end(&self) {
        let id = self.resident();
        unsafe {
            let process = OpenProcess(PROCESS_TERMINATE | PROCESS_SYNCHRONIZE, 0, id);
            assert!(!process.is_null());
            TerminateProcess(process, 1);
            WaitForSingleObject(process, 10_000);
            CloseHandle(process);
        }
    }
}
impl Drop for Place {
    fn drop(&mut self) {
        // It may still be on its way.
        for _ in 0..100 {
            if self.pipes().is_empty() || self.found().is_some() {
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }
        if self.found().is_some() {
            self.end();
        }
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[test]
fn a_process_stays_and_holds_nothing_of_its_caller() {
    let place = Place::new("stays");
    // A shell can leave handles open for every program that it starts.
    let (mut read, write) = io::pipe().unwrap();
    assert_ne!(unsafe { SetHandleInformation(write.as_raw_handle(), HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) }, 0);
    let run = place.call("run.start", json!({"seat":0,"requestKey":"run"}))["run"].clone();
    drop(write);
    let start = Instant::now();
    assert_eq!(read.read(&mut [0]).unwrap(), 0);
    assert!(start.elapsed() < Duration::from_secs(10), "the process that stays held a handle of its caller");
    let first = place.resident();
    assert_eq!(place.step(&run, 0, 5)["tick"], 5);
    assert_eq!(place.resident(), first);

    // A caller gets what it could do itself. One that names no state and no grants gets nothing.
    let ask = |more: Value| {
        let mut request = json!({"api":world::ENGINE_API,"id":1,"op":"run.inspect","args":{"session":place.session,"run":run},"actor":"local"});
        request.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        let mut pipe = fs::File::options().read(true).write(true).open(&place.pipes()[0]).unwrap();
        writeln!(pipe, "{request}").unwrap();
        let mut answer = String::new();
        BufReader::new(pipe).read_line(&mut answer).unwrap();
        serde_json::from_str::<Value>(&answer).unwrap()
    };
    let full = ask(json!({"grants":["read","execute"],"state":place.root.join("state")}));
    assert_eq!(full["result"]["tick"], 5, "{full}");
    let none = ask(json!({}));
    assert!(none["error"].is_object() && none.get("result").is_none(), "{none}");

    // The project's folder and the engine can go while it stays.
    fs::rename(place.root.join("game"), place.root.join("moved")).unwrap();
    fs::rename(place.root.join("moved"), place.root.join("game")).unwrap();
    fs::remove_file(&place.engine).unwrap();
    fs::copy(env!("CARGO_BIN_EXE_engine"), &place.engine).unwrap();
    assert_eq!(place.resident(), first);

    // Another build of the engine does not ask it, and neither does a command after its end.
    place.end();
    assert_eq!(place.step(&run, 5, 5)["tick"], 10);
    assert_ne!(place.resident(), first);
    let start = Instant::now();
    while place.pipes().len() > 1 {
        assert!(start.elapsed() < Duration::from_secs(10), "the copy of the engine before stayed");
        thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_stopped_command_leaves_its_run_as_it_was() {
    let place = Place::new("stopped");
    let run = place.call("run.start", json!({"seat":0,"requestKey":"run"}))["run"].clone();
    let first = place.resident();
    let args = json!({"run":run,"expectedTick":0,"ticks":world::MAX_PLAY_TICKS,"requestKey":"long"});
    let mut long = place.command("run.step", args).stdout(Stdio::null()).spawn().unwrap();
    thread::sleep(Duration::from_millis(700));
    assert!(long.try_wait().unwrap().is_none(), "the step is too short for this test");
    long.kill().unwrap();
    long.wait().unwrap();
    assert_eq!(place.step(&run, 0, 3)["tick"], 3);
    assert_eq!(place.resident(), first);
}

#[test]
fn a_process_ends_when_it_is_left_alone_in_the_job_of_its_caller() {
    let place = Place::new("job");
    // As `Start-Process -Wait` does: nothing may leave, and the caller waits for everything in it.
    let job = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
    let enter = |command: &mut Command| {
        // Both programs wait for their input, so they are in the job before they do anything.
        let child = command.stdin(Stdio::piped()).stdout(Stdio::null()).spawn().unwrap();
        assert_ne!(unsafe { AssignProcessToJobObject(job, child.as_raw_handle()) }, 0);
        child
    };
    let mut other = enter(Command::new(&place.engine).arg("mcp").env("ENGINE_STATE", place.root.join("state")));
    let mut child = enter(&mut place.command("run.start", Value::Null));
    write!(child.stdin.take().unwrap(), "{}", json!({"seat":0,"requestKey":"run"})).unwrap();
    assert!(child.wait().unwrap().success());
    // While others are there it stays.
    let first = place.resident();
    thread::sleep(Duration::from_secs(1));
    assert_eq!(place.resident(), first);
    drop(other.stdin.take());
    other.wait().unwrap();
    let start = Instant::now();
    while place.found().is_some() {
        assert!(start.elapsed() < Duration::from_secs(10), "a caller would wait for this process");
        thread::sleep(Duration::from_millis(20));
    }
    unsafe { CloseHandle(job) };
}
