#![deny(clippy::all)]
//! The process that stays between single commands, as a user meets it. On Windows it listens on
//! a named pipe and runs from a copy of the engine, elsewhere on a socket with a lock beside it.
//! `tests/e2e/sdk.py` compares its answers with those of commands that run by themselves.
use serde_json::{Value, json};
use std::{
    fs,
    io::{self, BufRead, BufReader, Read, Write},
    path::PathBuf,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};
#[cfg(unix)]
use std::{cell::RefCell, collections::BTreeSet, os::unix::net::UnixStream};
#[cfg(windows)]
use std::{os::windows::io::AsRawHandle, ptr};
#[cfg(windows)]
use windows_sys::Win32::{
    Foundation::{CloseHandle, ERROR_PIPE_BUSY, HANDLE_FLAG_INHERIT, SetHandleInformation},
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
    /// Every socket that was seen. Those of processes that were cut off stay behind.
    #[cfg(unix)]
    sockets: RefCell<BTreeSet<PathBuf>>,
}
impl Place {
    fn new(label: &str) -> Self {
        let root = std::env::temp_dir().join(format!("pe-resident-{label}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let engine = root.join(format!("engine{}", std::env::consts::EXE_SUFFIX));
        fs::copy(env!("CARGO_BIN_EXE_engine"), &engine).unwrap();
        let mut place = Self {
            root,
            engine,
            session: None,
            #[cfg(unix)]
            sockets: Default::default(),
        };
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
    #[cfg(windows)]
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
    /// The processes of this place, by their number, and the sockets they listen on. The engine
    /// is a copy of our own, so its path tells them from those of a user.
    #[cfg(unix)]
    fn processes(&self) -> BTreeSet<(u32, PathBuf)> {
        let list = Command::new("ps").args(["-axww", "-o", "pid=", "-o", "command="]).output().unwrap();
        assert!(list.status.success(), "{list:?}");
        let text = String::from_utf8_lossy(&list.stdout);
        let found: BTreeSet<(u32, PathBuf)> = text.lines().filter_map(|row| {
            let (id, command) = row.trim_start().split_once(' ')?;
            let (engine, socket) = command.split_once(" __resident ")?;
            engine.contains(self.root.file_name()?.to_str()?).then_some((id.parse().ok()?, socket.trim_end().into()))
        }).collect();
        self.sockets.borrow_mut().extend(found.iter().map(|(_, socket)| socket.clone()));
        found
    }
    #[cfg(unix)]
    fn found(&self) -> Option<u32> {
        // One that finds another there ends by itself, so ask the lock who stays.
        let found: BTreeSet<_> = self.processes().into_iter().filter(|(id, socket)| {
            let holder = fs::read_to_string(socket.with_extension("lock")).unwrap_or_default();
            holder.trim() == id.to_string() && UnixStream::connect(socket).is_ok()
        }).collect();
        assert!(found.len() < 2, "{found:?}");
        found.first().map(|(id, _)| *id)
    }
    #[cfg(unix)]
    fn open(&self) -> UnixStream {
        let id = self.resident();
        let socket = self.processes().into_iter().find(|(i, _)| *i == id).unwrap().1;
        UnixStream::connect(socket).unwrap()
    }
    #[cfg(windows)]
    fn open(&self) -> fs::File {
        // Asking who stays takes the pipe for a moment. The engine's own client waits for it too.
        let start = Instant::now();
        loop {
            match fs::File::options().read(true).write(true).open(&self.pipes()[0]) {
                Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY as i32) && start.elapsed() < Duration::from_secs(20) => {
                    thread::sleep(Duration::from_millis(5));
                }
                pipe => return pipe.unwrap(),
            }
        }
    }
    #[cfg(windows)]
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
        assert!(stop(self.resident()));
    }
}
/// End a process at once, as a computer that goes down does, and wait until it is gone.
#[cfg(unix)]
fn stop(id: u32) -> bool {
    let is = |args: &[&str]| Command::new(args[0]).args(&args[1..]).arg(id.to_string()).output().unwrap().status.success();
    let ended = is(&["kill", "-9"]);
    let start = Instant::now();
    while is(&["ps", "-p"]) && start.elapsed() < Duration::from_secs(10) {
        thread::sleep(Duration::from_millis(20));
    }
    ended
}
#[cfg(windows)]
fn stop(id: u32) -> bool {
    unsafe {
        let process = OpenProcess(PROCESS_TERMINATE | PROCESS_SYNCHRONIZE, 0, id);
        if process.is_null() {
            return false;
        }
        TerminateProcess(process, 1);
        WaitForSingleObject(process, 10_000);
        CloseHandle(process) != 0
    }
}
#[cfg(unix)]
impl Drop for Place {
    fn drop(&mut self) {
        // The folder of the sockets belongs to all engines of the user, so ours go one by one.
        for (id, _) in self.processes() {
            stop(id);
        }
        for socket in self.sockets.take() {
            let _ = fs::remove_file(socket.with_extension("lock"));
            let _ = fs::remove_file(socket);
        }
        let _ = fs::remove_dir_all(&self.root);
    }
}
#[cfg(windows)]
impl Drop for Place {
    fn drop(&mut self) {
        // One that starts late can take the pipe after another has ended. Windows keeps the folder
        // for as long as one runs from it, also before it listens.
        let start = Instant::now();
        while self.root.exists() && start.elapsed() < Duration::from_secs(20) {
            if let Some(id) = self.found() {
                stop(id);
            }
            let _ = fs::remove_dir_all(&self.root);
            thread::sleep(Duration::from_millis(20));
        }
    }
}
fn wait_until(or: &str, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(20), "{or}");
        thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_process_stays_and_holds_nothing_of_its_caller() {
    let place = Place::new("stays");
    // Every call here reads the output until all who hold it have closed it. On Windows a shell
    // can also leave handles open for every program that it starts.
    let (mut read, write) = io::pipe().unwrap();
    #[cfg(windows)]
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
        let mut stream = place.open();
        writeln!(stream, "{request}").unwrap();
        let mut answer = String::new();
        BufReader::new(stream).read_line(&mut answer).unwrap();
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
    #[cfg(windows)]
    wait_until("the copy of the engine before stayed", || place.pipes().len() == 1);
}

/// The host of a live game makes calls of every kind, and a build of one runs on after its answer.
#[test]
fn another_program_finds_it_and_asks_for_anything() {
    let place = Place::new("offer");
    let offer = |wish: &str| -> Value {
        let mut command = place.command("", json!(null));
        let vars: Vec<_> = command.get_envs().map(|(k, v)| (k.to_owned(), v.map(|v| v.to_owned()))).collect();
        command = Command::new(&place.engine);
        for (k, v) in vars {
            match v { Some(v) => command.env(k, v), None => command.env_remove(k) };
        }
        let out = command.env("ENGINE_RESIDENT", wish).arg("__stay").output().unwrap();
        assert!(out.status.success(), "{out:?}");
        serde_json::from_slice(&out.stdout).unwrap()
    };
    assert!(offer("0").is_null() && place.found().is_none());
    let found = offer("");
    let first = place.resident();
    let call = |op: &str, args: Value| -> Value {
        let mut request = found["request"].clone();
        let mut args = args;
        args["session"] = json!(place.session);
        request.as_object_mut().unwrap().extend(json!({"op":op,"args":args,"actor":"local"}).as_object().unwrap().clone());
        let mut stream = place.open();
        writeln!(stream, "{request}").unwrap();
        let mut answer = String::new();
        BufReader::new(stream).read_line(&mut answer).unwrap();
        serde_json::from_str::<Value>(&answer).unwrap()
    };
    let head = call("session.attach", json!({}))["result"]["revision"].clone();
    assert_eq!(head, place.call("session.attach", json!({}))["revision"]);
    let moved = call("scene.patch", json!({"base":head,"requestKey":"patch","ops":[{"op":"create","id":"box","name":"Box","components":{"Transform":{}}}]}));
    assert_eq!(moved["result"]["revision"], place.call("session.attach", json!({}))["revision"], "{moved}");
    let late = call("scene.patch", json!({"base":head,"requestKey":"late","ops":[{"op":"remove","entity":"box"}]}));
    assert_eq!(late["error"]["code"], "revision_conflict", "{late}");
    assert_eq!(offer("")["address"], found["address"]);
    assert_eq!(place.resident(), first);
}

#[test]
fn commands_at_the_same_moment_do_not_disturb_each_other() {
    let place = Place::new("together");
    let together = |commands: Vec<Command>| -> Vec<Value> {
        let started: Vec<_> = commands.into_iter().map(|mut c| c.stdout(Stdio::piped()).spawn().unwrap()).collect();
        started.into_iter().map(|c| serde_json::from_slice(&c.wait_with_output().unwrap().stdout).unwrap()).collect()
    };
    // Each finds no process and starts one. A second one ends by itself.
    let runs = together((0..4).map(|i| place.command("run.start", json!({"seat":0,"requestKey":format!("run {i}")}))).collect());
    let first = place.resident();
    let step = |run: &Value, key: String| place.command("run.step", json!({"run":run["run"],"expectedTick":0,"ticks":30,"requestKey":key}));
    let steps = together(runs.iter().map(|run| step(run, format!("step {}", run["run"]))).collect());
    assert!(steps.iter().all(|s| s["tick"] == 30 && s["digest"] == steps[0]["digest"]), "{steps:?}");

    // Of two that move the same run on from the same tick, one does.
    let run = place.call("run.start", json!({"seat":0,"requestKey":"one run"}));
    let both = together(vec![step(&run, "a".into()), step(&run, "b".into())]);
    let (moved, refused): (Vec<_>, Vec<_>) = both.iter().partition(|s| s["receipt"].is_object());
    assert!(moved.len() == 1 && moved[0]["tick"] == 30 && moved[0]["digest"] == steps[0]["digest"], "{both:?}");
    // It finds the run moved on before it begins, or once it is done.
    assert!(refused[0]["code"] == "tick_conflict" || refused[0]["code"] == "run_conflict", "{both:?}");
    assert_eq!(place.step(&run["run"], 30, 5)["tick"], 35);
    assert_eq!(place.resident(), first);
    #[cfg(unix)]
    wait_until("a second process stayed", || place.processes().len() == 1);
}

/// A socket stays behind when its process is cut off, and nobody else may take it for one that
/// answers. Without its socket a process ends, because nobody finds it any more.
#[cfg(unix)]
#[test]
fn a_socket_of_a_process_that_was_cut_off_is_taken_over() {
    let place = Place::new("cut");
    let run = place.call("run.start", json!({"seat":0,"requestKey":"run"}))["run"].clone();
    let first = place.resident();
    let (_, socket) = place.processes().into_iter().find(|(id, _)| *id == first).unwrap();
    place.end();
    assert!(socket.exists() && UnixStream::connect(&socket).is_err());
    assert_eq!(place.step(&run, 0, 5)["tick"], 5);
    let second = place.resident();
    assert_ne!(second, first);
    assert!(place.processes().contains(&(second, socket.clone())), "{:?}", place.processes());
    assert_eq!(place.step(&run, 5, 5)["tick"], 10);

    fs::remove_file(&socket).unwrap();
    wait_until("a process without its socket stayed", || place.processes().is_empty());
    assert_eq!(place.step(&run, 10, 5)["tick"], 15);
    place.resident();
}

#[cfg(windows)]
#[test]
fn copies_that_nobody_uses_go_and_a_damaged_one_is_made_anew() {
    let place = Place::new("copies");
    let run = place.call("run.start", json!({"seat":0,"requestKey":"run"}))["run"].clone();
    place.resident();
    place.end();
    let all = place.root.join("local/PsychoEngine/resident");
    let ours = fs::read_dir(&all).unwrap().next().unwrap().unwrap().path();
    // What is left when the computer goes down: parts of a copy, here and elsewhere.
    let other = all.join("pe-0123456789abcdef");
    fs::create_dir_all(&other).unwrap();
    for part in [ours.join("1.part"), other.join("2.part")] {
        fs::write(part, "half").unwrap();
    }
    // The program itself lost its contents. The first command finds that, and the next has a new one.
    fs::write(ours.join("engine-resident.exe"), [0; 64]).unwrap();
    assert_eq!(place.step(&run, 0, 5)["tick"], 5);
    assert_eq!(place.step(&run, 5, 5)["tick"], 10);
    place.resident();
    let start = Instant::now();
    let left = || (fs::read_dir(&all).unwrap().count(), fs::read_dir(&ours).unwrap().count());
    while left() != (1, 1) {
        assert!(start.elapsed() < Duration::from_secs(10), "{:?}", left());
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

#[cfg(windows)]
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
