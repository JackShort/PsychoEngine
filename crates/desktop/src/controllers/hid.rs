//! PlayStation and Switch controllers on Windows, read and driven by their own
//! reports. Each has a thread, so nothing that a controller does or
//! leaves undone can hold up the game: it only takes what the thread saw
//! last and leaves what it wants.
//!
//! No other device is opened. The path that Windows gives a device has the
//! numbers of its maker and product, and the open device must confirm them.
use super::reports::{self, Address, Held, Kind, Motors};
use super::session::Session;
use crate::input::{Family, Pad, RumbleBatch};
use render::journal;
use std::{
    io,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr::{null, null_mut},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Devices::{
        DeviceAndDriverInstallation::{
            CM_Get_Device_Interface_List_SizeW, CM_Get_Device_Interface_ListW, CM_NOTIFY_ACTION, CM_NOTIFY_EVENT_DATA, CM_NOTIFY_FILTER,
            CM_NOTIFY_FILTER_TYPE_DEVICEINTERFACE, CM_Register_Notification, CM_Unregister_Notification, CR_SUCCESS, HCMNOTIFICATION,
        },
        HumanInterfaceDevice::{
            GUID_DEVINTERFACE_HID, HIDD_ATTRIBUTES, HIDP_CAPS, HIDP_STATUS_SUCCESS, HidD_FreePreparsedData, HidD_GetAttributes, HidD_GetFeature,
            HidD_GetPreparsedData, HidD_GetSerialNumberString, HidP_GetCaps,
        },
    },
    Foundation::{ERROR_IO_PENDING, GENERIC_READ, GENERIC_WRITE, INVALID_HANDLE_VALUE, WAIT_FAILED},
    Storage::FileSystem::{CreateFileW, FILE_FLAG_OVERLAPPED, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING, ReadFile, WriteFile},
    System::{
        IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED},
        Threading::{CreateEventW, INFINITE, SetEvent, WaitForMultipleObjects},
    },
};

/// XInput has the four places before these.
const FIRST: usize = 4;
/// A report that has not gone out by then is taken back.
const PATIENCE: Duration = Duration::from_secs(1);
/// How long the end of the game waits for the motors to stop.
const GOODBYE: Duration = Duration::from_millis(200);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The numbers in the path of a device, as in `HID#VID_054C&PID_0CE6…` for a
/// cable and `…_VID&0002054c_PID&0ce6…` for Bluetooth.
fn numbers(path: &str) -> Option<(u16, u16)> {
    let path = path.to_ascii_lowercase();
    let after = |key: &str| {
        let rest = path[path.find(key)? + key.len()..].trim_start_matches(['_', '&']);
        let digits: String = rest.chars().take_while(char::is_ascii_hexdigit).collect();
        u16::from_str_radix(digits.get(digits.len().checked_sub(4)?..)?, 16).ok()
    };
    after("vid").zip(after("pid"))
}
/// The two services of Bluetooth that carry such devices are in the path.
fn bluetooth(path: &str) -> bool {
    let path = path.to_ascii_lowercase();
    ["{00001124-0000-1000-8000-00805f9b34fb}", "{00001812-0000-1000-8000-00805f9b34fb}"].iter().any(|service| path.contains(service))
}
/// A launcher that passes a controller on as an Xbox one names the real one
/// here, as `0x054c/0x0ce6,…`. Read as well, it would count twice. Or it names
/// the only ones to read.
fn ignored(list: &str, only: &str, vendor: u16, product: u16) -> bool {
    listed(list, vendor, product) || !only.trim().is_empty() && !listed(only, vendor, product)
}
fn listed(list: &str, vendor: u16, product: u16) -> bool {
    let number = |text: &str| u16::from_str_radix(text.trim().trim_start_matches("0x").trim_start_matches("0X"), 16).ok();
    list.split(',').filter_map(|entry| entry.split_once('/')).any(|(v, p)| number(v) == Some(vendor) && number(p) == Some(product))
}
/// The path of every input device that is there now.
fn paths() -> Vec<String> {
    for _ in 0..4 {
        let (mut len, mut list) = (0, vec![]);
        // SAFETY: both calls get the length of the list that they fill.
        let done = unsafe {
            if CM_Get_Device_Interface_List_SizeW(&mut len, &GUID_DEVINTERFACE_HID, null(), 0) != CR_SUCCESS {
                return vec![];
            }
            list.resize(len as usize, 0u16);
            CM_Get_Device_Interface_ListW(&GUID_DEVINTERFACE_HID, null(), list.as_mut_ptr(), len, 0) == CR_SUCCESS
        };
        if done {
            return list.split(|c| *c == 0).filter(|p| !p.is_empty()).map(String::from_utf16_lossy).collect();
        }
        // One arrived in between.
    }
    vec![]
}

fn open(path: &str, access: u32) -> io::Result<OwnedHandle> {
    let wide: Vec<u16> = path.encode_utf16().chain([0]).collect();
    // SAFETY: the path ends with a zero, and the handle has no other owner.
    unsafe {
        let handle = CreateFileW(wide.as_ptr(), access, FILE_SHARE_READ | FILE_SHARE_WRITE, null(), OPEN_EXISTING, FILE_FLAG_OVERLAPPED, null_mut());
        if handle == INVALID_HANDLE_VALUE { Err(io::Error::last_os_error()) } else { Ok(OwnedHandle::from_raw_handle(handle)) }
    }
}
/// A controller that is open, with the lengths of its reports.
struct Port {
    file: OwnedHandle,
    writes: bool,
    input: usize,
    output: usize,
    feature: usize,
}
/// Open one of the controllers known here. Nothing if it is something else.
fn controller(path: &str, expected: (u16, u16)) -> io::Result<Option<Port>> {
    let (file, writes) = match open(path, GENERIC_READ | GENERIC_WRITE) {
        Ok(file) => (file, true),
        // Another program may keep the writing to itself.
        Err(_) => (open(path, GENERIC_READ)?, false),
    };
    let handle = file.as_raw_handle();
    let mut attributes = HIDD_ATTRIBUTES { Size: size_of::<HIDD_ATTRIBUTES>() as u32, ..Default::default() };
    let mut caps = HIDP_CAPS::default();
    // SAFETY: the handle is open, and what Windows allocates is freed once.
    unsafe {
        if !HidD_GetAttributes(handle, &mut attributes) {
            return Err(io::Error::last_os_error());
        }
        let mut parsed = 0;
        if !HidD_GetPreparsedData(handle, &mut parsed) {
            return Err(io::Error::last_os_error());
        }
        let known = HidP_GetCaps(parsed, &mut caps) == HIDP_STATUS_SUCCESS;
        HidD_FreePreparsedData(parsed);
        if !known {
            return Ok(None);
        }
    }
    // A joystick or a gamepad. The same product can have a mouse too.
    let plays = caps.UsagePage == 1 && matches!(caps.Usage, 4 | 5) && caps.InputReportByteLength > 0;
    if (attributes.VendorID, attributes.ProductID) != expected || !plays {
        return Ok(None);
    }
    Ok(Some(Port { file, writes, input: caps.InputReportByteLength.into(), output: caps.OutputReportByteLength.into(), feature: caps.FeatureReportByteLength.into() }))
}
/// The address of a controller. A Switch controller on a cable says it later.
/// Over Bluetooth only Windows is asked, because a question to a PlayStation
/// controller can change its reports as its first rumble does.
fn who(port: &Port, kind: Kind, bluetooth: bool) -> Option<Address> {
    let handle = port.file.as_raw_handle();
    if bluetooth {
        let mut text = [0u16; 127];
        // SAFETY: the length is that of the text in bytes.
        let done = unsafe { HidD_GetSerialNumberString(handle, text.as_mut_ptr().cast(), size_of_val(&text) as u32) };
        let len = text.iter().position(|c| *c == 0)?;
        return done.then(|| reports::spelled_address(&String::from_utf16_lossy(&text[..len])))?;
    }
    let mut r = vec![0; port.feature];
    *r.first_mut()? = reports::sony_address(kind)?;
    // SAFETY: the length is that of the buffer.
    let done = unsafe { HidD_GetFeature(handle, r.as_mut_ptr().cast(), r.len() as u32) };
    reports::address(r.get(1..7).filter(|_| done)?)
}

fn event(manual: bool) -> io::Result<OwnedHandle> {
    // SAFETY: a new event without a name, whose handle has no other owner.
    unsafe {
        let handle = CreateEventW(null(), manual.into(), 0, null());
        if handle.is_null() { Err(io::Error::last_os_error()) } else { Ok(OwnedHandle::from_raw_handle(handle)) }
    }
}
/// Reading or writing that Windows does on the side.
struct Transfer<'a> {
    file: &'a OwnedHandle,
    ready: OwnedHandle,
    state: Box<OVERLAPPED>,
    buffer: Vec<u8>,
    since: Option<Instant>,
}
impl<'a> Transfer<'a> {
    fn new(file: &'a OwnedHandle) -> io::Result<Self> {
        Ok(Self { file, ready: event(true)?, state: Box::default(), buffer: vec![], since: None })
    }
    fn begin(&mut self, buffer: Vec<u8>, write: bool) -> io::Result<()> {
        debug_assert!(self.since.is_none());
        self.buffer = buffer;
        *self.state = OVERLAPPED { hEvent: self.ready.as_raw_handle(), ..Default::default() };
        let (file, len) = (self.file.as_raw_handle(), self.buffer.len() as u32);
        // SAFETY: the buffer and the state stay in place until `end` or `drop`
        // has seen the transfer finish.
        let started = unsafe {
            if write {
                WriteFile(file, self.buffer.as_ptr(), len, null_mut(), &mut *self.state)
            } else {
                ReadFile(file, self.buffer.as_mut_ptr(), len, null_mut(), &mut *self.state)
            }
        };
        if started == 0 {
            let error = io::Error::last_os_error();
            if error.raw_os_error() != Some(ERROR_IO_PENDING as i32) {
                return Err(error);
            }
        }
        self.since = Some(Instant::now());
        Ok(())
    }
    /// The length of a transfer that has finished, or wait for one that was taken back.
    fn end(&mut self) -> io::Result<usize> {
        let mut len = 0;
        // SAFETY: the state belongs to the transfer that `begin` started.
        let done = unsafe { GetOverlappedResult(self.file.as_raw_handle(), &*self.state, &mut len, 1) };
        self.since = None;
        if done == 0 { Err(io::Error::last_os_error()) } else { Ok(len as usize) }
    }
    fn take_back(&mut self) -> io::Result<usize> {
        // SAFETY: as in `end`.
        unsafe { CancelIoEx(self.file.as_raw_handle(), &*self.state) };
        self.end()
    }
}
impl Drop for Transfer<'_> {
    fn drop(&mut self) {
        if self.since.is_some() {
            let _ = self.take_back();
        }
    }
}

/// What the game and the thread of a controller tell each other.
struct Line {
    /// Wakes the thread.
    wake: OwnedHandle,
    asks: Mutex<Asks>,
    shows: Mutex<Shows>,
}
#[derive(Default)]
struct Asks {
    pulse: Option<(Motors, u32)>,
    still: bool,
    leave: bool,
}
#[derive(Clone, Default)]
struct Shows {
    /// It has shown that it is a controller to play with.
    here: bool,
    who: Option<Address>,
    held: Option<Held>,
    rumbles: bool,
}
impl Line {
    fn new() -> io::Result<Self> {
        Ok(Self { wake: event(false)?, asks: Mutex::default(), shows: Mutex::default() })
    }
    fn ask(&self, change: impl FnOnce(&mut Asks)) {
        change(&mut lock(&self.asks));
        // SAFETY: the event lives as long as `self`.
        unsafe { SetEvent(self.wake.as_raw_handle()) };
    }
}

/// Carry the reports of one controller until it goes or the game does.
fn talk(port: &Port, line: &Line, mut session: Session) -> io::Result<()> {
    let (mut reads, mut writes) = (Transfer::new(&port.file)?, Transfer::new(&port.file)?);
    reads.begin(vec![0; port.input], false)?;
    let (mut leaves, mut told) = (None, false);
    loop {
        let now = Instant::now();
        let asks = std::mem::take(&mut *lock(&line.asks));
        if asks.still {
            session.still();
        }
        if let Some((motors, ms)) = asks.pulse {
            session.pulse(motors, ms, now);
        }
        if asks.leave {
            session.leave();
            leaves = Some(now + GOODBYE);
        }
        if writes.since.is_some_and(|since| since + PATIENCE <= now) {
            session.written(writes.take_back().is_ok(), now);
        }
        if writes.since.is_none() {
            if let Some(mut report) = session.next(now) {
                // Windows wants the length of the longest one for all.
                let fits = report.len() <= port.output;
                report.resize(port.output, 0);
                if !fits || writes.begin(report, true).is_err() {
                    session.written(false, now);
                }
            } else if leaves.is_some() && session.done() {
                return Ok(());
            }
        }
        if leaves.is_some_and(|end| end <= now) {
            return Ok(());
        }
        {
            let mut shows = lock(&line.shows);
            (shows.here, shows.rumbles, shows.who) = (session.here(), session.rumbles(), shows.who.or(session.who()));
            shows.held = session.held().cloned();
        }
        if session.silent() && !std::mem::replace(&mut told, true) {
            journal::say("A Switch controller on a cable does not answer. Try it over Bluetooth.");
        }

        let until = |at: Instant| at.saturating_duration_since(now);
        let write = writes.since.map(|since| until(since + PATIENCE));
        // Nothing can be sent while a report is on its way.
        let next = if write.is_some() { None } else { session.due(now) };
        let wait = [write, next, leaves.map(until), session.falls_silent(now)].into_iter().flatten().min();
        let wait = wait.map_or(INFINITE, |d| d.as_millis() as u32 + 1);
        let events = [reads.ready.as_raw_handle(), line.wake.as_raw_handle(), writes.ready.as_raw_handle()];
        // SAFETY: the events live longer than the wait.
        if unsafe { WaitForMultipleObjects(if write.is_some() { 3 } else { 2 }, events.as_ptr(), 0, wait) } == WAIT_FAILED {
            return Err(io::Error::last_os_error());
        }
        if writes.since.is_some() && done(&writes) {
            session.written(writes.end().is_ok(), Instant::now());
        }
        if done(&reads) {
            let len = reads.end()?;
            session.report(&reads.buffer[..len], Instant::now());
            let buffer = std::mem::take(&mut reads.buffer);
            reads.begin(buffer, false)?;
        } else {
            // Only after a look whether a report was waiting.
            session.hush(Instant::now());
        }
    }
}
fn done(t: &Transfer) -> bool {
    const PENDING: usize = 0x103;
    // SAFETY: a number in memory that `t` keeps. Windows changes it from
    // outside, so it is read anew each time.
    unsafe { std::ptr::read_volatile(&t.state.Internal) != PENDING }
}

/// One that was seen in this game. It keeps its place in the list, and so its
/// index, when it returns.
struct Known {
    path: String,
    kind: Kind,
    bluetooth: bool,
    /// Its address, as it was when it went away.
    who: Option<Address>,
    /// Nothing while it is away.
    line: Option<Arc<Line>>,
}
impl Known {
    fn who(&self) -> Option<Address> {
        self.line.as_ref().map_or(self.who, |line| lock(&line.shows).who)
    }
}
/// The place of each controller in the list that the game gets. Each has whether
/// it is there, whether that is over Bluetooth, and its address.
///
/// One controller can be connected both ways at once. Then it counts over the
/// cable, and it keeps one place whichever way it comes.
fn places(all: &[(bool, bool, Option<Address>)]) -> Vec<Option<usize>> {
    let mut places: Vec<Option<usize>> = vec![];
    for (i, (here, bluetooth, who)) in all.iter().enumerate() {
        let same = || all.iter().enumerate().filter(|(_, other)| who.is_some() && other.2 == *who && other.1 != *bluetooth);
        let place = if !*here || *bluetooth && same().any(|(_, other)| other.0) {
            None
        } else {
            // Copies can all have one address.
            same().map(|(j, _)| j).chain([i]).min().filter(|p| !places.contains(&Some(*p))).or(Some(i))
        };
        places.push(place);
    }
    places
}
fn shown(known: &[Known]) -> Vec<Option<usize>> {
    places(&known.iter().map(|k| (k.line.as_ref().is_some_and(|line| lock(&line.shows).here), k.bluetooth, k.who())).collect::<Vec<_>>())
}
enum News {
    /// Windows has said that a device came or went.
    Changed,
    /// The thread of this controller has ended.
    Ended(String),
    Stop,
}
pub struct Makes {
    known: Arc<Mutex<Vec<Known>>>,
    news: Sender<News>,
    gone: Receiver<()>,
}
impl Makes {
    pub fn new() -> io::Result<Self> {
        let known = Arc::new(Mutex::new(vec![]));
        let (news, heard) = mpsc::channel();
        let (keep, gone) = mpsc::channel::<()>();
        let (list, tell) = (known.clone(), news.clone());
        std::thread::Builder::new().name("controllers".into()).spawn(move || watch(&list, &tell, &heard, &keep))?;
        Ok(Self { known, news, gone })
    }
    pub fn read(&self, list: &mut Vec<Pad>) {
        let all = lock(&self.known);
        for (known, place) in all.iter().zip(shown(&all)) {
            let (Some(line), Some(place)) = (&known.line, place) else { continue };
            let shows = lock(&line.shows).clone();
            // Nothing is held before the first report.
            let held = shows.held.unwrap_or_default();
            let family = if known.kind == Kind::Switch { Family::Nintendo } else if known.kind == Kind::Ps5 { Family::DualSense } else { Family::PlayStation };
            list.push(Pad { index: FIRST + place, id: known.kind.name().into(), buttons: held.buttons.to_vec(), axes: held.axes, rumble: shows.rumbles, family: Some(family) });
        }
    }
    pub fn still(&self) {
        for line in lock(&self.known).iter().filter_map(|k| k.line.as_ref()) {
            line.ask(|a| *a = Asks { still: true, leave: a.leave, pulse: None });
        }
    }
    pub fn rumble(&self, batch: &RumbleBatch) {
        if batch.stop {
            self.still();
        }
        let known = lock(&self.known);
        let places = shown(&known);
        let line = |index: &usize| known[places.iter().position(|p| *p == index.checked_sub(FIRST))?].line.as_ref();
        for line in batch.cancelled.iter().filter_map(line) {
            line.ask(|a| *a = Asks { still: true, leave: a.leave, pulse: None });
        }
        for pulse in &batch.pulses {
            if let Some(line) = line(&pulse.index) {
                line.ask(|a| a.pulse = Some((Motors { strong: pulse.strong, weak: pulse.weak }, pulse.ms)));
            }
        }
    }
}
impl Drop for Makes {
    /// Stop the motors and let go of every controller. It waits a moment for
    /// that, because a motor could run on after the end of the program.
    fn drop(&mut self) {
        let _ = self.news.send(News::Stop);
        // Every thread keeps a sender for this. It returns when the last one has ended.
        let _ = self.gone.recv_timeout(GOODBYE + Duration::from_millis(100));
    }
}

/// Windows calls this on a thread of its own.
unsafe extern "system" fn changed(_: HCMNOTIFICATION, news: *const core::ffi::c_void, _: CM_NOTIFY_ACTION, _: *const CM_NOTIFY_EVENT_DATA, _: u32) -> u32 {
    // SAFETY: `watch` keeps the sender until it has unregistered this.
    let _ = unsafe { &*news.cast::<Sender<News>>() }.send(News::Changed);
    0
}
/// Keep the list of controllers. Opening one can take a while, so this has a
/// thread of its own.
fn watch(known: &Mutex<Vec<Known>>, tell: &Sender<News>, heard: &Receiver<News>, keep: &Sender<()>) {
    let mut filter = CM_NOTIFY_FILTER { cbSize: size_of::<CM_NOTIFY_FILTER>() as u32, FilterType: CM_NOTIFY_FILTER_TYPE_DEVICEINTERFACE, ..Default::default() };
    filter.u.DeviceInterface.ClassGuid = GUID_DEVINTERFACE_HID;
    let mut registered: HCMNOTIFICATION = Default::default();
    // SAFETY: `tell` outlives the registration, which ends below.
    let told = unsafe { CM_Register_Notification(&filter, std::ptr::from_ref(tell).cast(), Some(changed), &mut registered) } == CR_SUCCESS;
    let [ignore, only] = ["SDL_GAMECONTROLLER_IGNORE_DEVICES", "SDL_GAMECONTROLLER_IGNORE_DEVICES_EXCEPT"].map(|name| std::env::var(name).unwrap_or_default());
    // Those that another program keeps to itself, each named once.
    let mut refused: Vec<String> = vec![];
    loop {
        let mut again = !told;
        for path in paths() {
            let Some((vendor, product)) = numbers(&path) else { continue };
            let Some(kind) = Kind::made(vendor, product).filter(|_| !ignored(&ignore, &only, vendor, product)) else { continue };
            if lock(known).iter().any(|k| k.path == path && k.line.is_some()) {
                continue;
            }
            match controller(&path, (vendor, product)).and_then(|port| port.map(|port| start(port, kind, &path, tell, keep)).transpose()) {
                Ok(Some(line)) => {
                    refused.retain(|p| *p != path);
                    let mut known = lock(known);
                    match known.iter_mut().find(|k| k.path == path) {
                        Some(known) => known.line = Some(line),
                        None => known.push(Known { bluetooth: bluetooth(&path), path, kind, who: None, line: Some(line) }),
                    }
                }
                Ok(None) => {}
                Err(e) => {
                    again = true;
                    if !refused.contains(&path) {
                        journal::say(&format!("{}: {e}", kind.name()));
                        refused.push(path);
                    }
                }
            }
        }
        // Windows doesn't say when another program lets go of a controller.
        let news = if again { heard.recv_timeout(Duration::from_secs(2)) } else { heard.recv().map_err(|_| RecvTimeoutError::Disconnected) };
        match news {
            Ok(News::Changed) | Err(RecvTimeoutError::Timeout) => {}
            Ok(News::Ended(path)) => {
                if let Some(known) = lock(known).iter_mut().find(|k| k.path == path) {
                    known.who = known.who();
                    known.line = None;
                }
                // One that is still there is not asked again and again.
                std::thread::sleep(Duration::from_millis(200));
            }
            Ok(News::Stop) | Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    if told {
        // SAFETY: registered above. It waits for a call that is under way.
        unsafe { CM_Unregister_Notification(registered) };
    }
    for line in lock(known).iter().filter_map(|k| k.line.as_ref()) {
        line.ask(|a| a.leave = true);
    }
}
fn start(port: Port, kind: Kind, path: &str, tell: &Sender<News>, keep: &Sender<()>) -> io::Result<Arc<Line>> {
    let bluetooth = bluetooth(path);
    let line = Arc::new(Line::new()?);
    let (mine, tell, keep, path) = (line.clone(), tell.clone(), keep.clone(), path.to_owned());
    std::thread::Builder::new().name("controller".into()).spawn(move || {
        // It ends with an error when the controller is unplugged or switched off.
        // It is not in the list before this has an answer.
        let who = who(&port, kind, bluetooth);
        lock(&mine.shows).who = who;
        let _ = talk(&port, &mine, Session::new(kind, bluetooth, port.writes));
        drop(port);
        let _ = tell.send(News::Ended(path));
        drop(keep);
    })?;
    Ok(line)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::{
        Storage::FileSystem::PIPE_ACCESS_DUPLEX,
        System::Pipes::{CreateNamedPipeW, PIPE_READMODE_MESSAGE, PIPE_TYPE_MESSAGE, PIPE_WAIT},
    };
    use std::io::{Read, Write};

    /// A pipe in place of a controller. Windows reads and writes both the
    /// same way. `room` is how much it takes without anybody reading.
    fn pipe(name: &str, room: u32) -> (std::fs::File, Port) {
        let path = format!(r"\\.\pipe\psychoengine-controller-{}-{name}", std::process::id());
        let wide: Vec<u16> = path.encode_utf16().chain([0]).collect();
        // SAFETY: the name ends with a zero, and the handle has no other owner.
        let there = unsafe {
            let handle = CreateNamedPipeW(wide.as_ptr(), PIPE_ACCESS_DUPLEX, PIPE_TYPE_MESSAGE | PIPE_READMODE_MESSAGE | PIPE_WAIT, 1, room, room, 0, null());
            assert_ne!(handle, INVALID_HANDLE_VALUE);
            std::fs::File::from(OwnedHandle::from_raw_handle(handle))
        };
        let here = std::fs::OpenOptions::new().read(true).write(true).custom_flags(FILE_FLAG_OVERLAPPED).open(path).unwrap();
        (there, Port { file: here.into(), writes: true, input: 64, output: 48, feature: 0 })
    }
    fn ps5(cross: bool) -> Vec<u8> {
        let mut r = vec![0; 64];
        (r[0], r[1], r[2], r[3], r[4], r[8]) = (0x01, 0x80, 0x80, 0x80, 0x80, 8 | if cross { 0x20 } else { 0 });
        r
    }
    /// The thread of a controller, and whether it has ended.
    fn begin(port: Port) -> (Arc<Line>, Receiver<bool>) {
        let session = Session::new(Kind::Ps5, false, port.writes);
        let line = Arc::new(Line::new().unwrap());
        let (tell, ended) = mpsc::channel();
        let mine = line.clone();
        std::thread::spawn(move || {
            let _ = tell.send(talk(&port, &mine, session).is_ok());
        });
        (line, ended)
    }
    fn wait(what: &str, mut is: impl FnMut() -> bool) {
        let end = Instant::now() + Duration::from_secs(20);
        while !is() {
            assert!(Instant::now() < end, "{what}");
            std::thread::sleep(Duration::from_millis(2));
        }
    }
    fn cross(line: &Line) -> bool {
        lock(&line.shows).held.as_ref().is_some_and(|h| h.buttons[0] == 1.)
    }
    const FULL: Motors = Motors { strong: 1., weak: 1. };

    #[test]
    fn reports_go_both_ways_and_the_motors_stop_at_the_end() {
        let (mut there, port) = pipe("both", 4096);
        let (line, ended) = begin(port);
        there.write_all(&ps5(true)).unwrap();
        wait("the press arrives", || cross(&line));
        line.ask(|a| a.pulse = Some((FULL, 60_000)));
        let mut got = [0; 48];
        there.read_exact(&mut got).unwrap();
        assert_eq!(got[..], reports::sony_rumble(Kind::Ps5, false, FULL));
        // The buttons go on while it rumbles.
        there.write_all(&ps5(false)).unwrap();
        wait("the release arrives", || !cross(&line));
        line.ask(|a| a.leave = true);
        there.read_exact(&mut got).unwrap();
        assert_eq!(got[..], reports::sony_rumble(Kind::Ps5, false, Motors::default()));
        assert!(ended.recv_timeout(Duration::from_secs(20)).unwrap());
    }
    #[test]
    fn one_that_is_pulled_out_ends_its_thread() {
        for rumbling in [false, true] {
            let (mut there, port) = pipe(&format!("pulled-{rumbling}"), 4096);
            let (line, ended) = begin(port);
            there.write_all(&ps5(true)).unwrap();
            wait("the press arrives", || cross(&line));
            if rumbling {
                line.ask(|a| a.pulse = Some((FULL, 60_000)));
                there.read_exact(&mut [0; 48]).unwrap();
            }
            drop(there);
            assert!(!ended.recv_timeout(Duration::from_secs(20)).unwrap());
            // The game may ask for more before it knows.
            line.ask(|a| a.pulse = Some((FULL, 100)));
        }
    }
    #[test]
    fn one_that_takes_no_report_still_plays_and_loses_only_its_rumble() {
        // Nobody reads the other end, so a report never arrives.
        let (mut there, port) = pipe("stuck", 0);
        let (line, ended) = begin(port);
        // Without room this returns only once the thread has read it.
        there.write_all(&ps5(false)).unwrap();
        let asked = Instant::now();
        line.ask(|a| a.pulse = Some((FULL, 60_000)));
        assert!(asked.elapsed() < Duration::from_millis(100), "the game waited");
        for held in [true, false, true] {
            there.write_all(&ps5(held)).unwrap();
            wait("the buttons go on", || cross(&line) == held);
        }
        assert!(asked.elapsed() < PATIENCE, "the buttons waited for the report");
        wait("it counts as one without motors", || !lock(&line.shows).rumbles);
        there.write_all(&ps5(false)).unwrap();
        wait("the buttons still go on", || !cross(&line));
        line.ask(|a| a.leave = true);
        assert!(ended.recv_timeout(Duration::from_secs(20)).unwrap());
    }
    #[test]
    fn a_report_that_does_not_fit_is_not_sent() {
        let (mut there, port) = pipe("short", 4096);
        let (line, _ended) = begin(Port { output: 20, ..port });
        there.write_all(&ps5(true)).unwrap();
        wait("the press arrives", || cross(&line));
        line.ask(|a| a.pulse = Some((FULL, 60_000)));
        wait("it counts as one without motors", || !lock(&line.shows).rumbles);
    }
    #[test]
    fn another_program_can_hold_a_controller() {
        let path = std::env::temp_dir().join(format!("psychoengine-held-{}", std::process::id()));
        std::fs::write(&path, b"").unwrap();
        let name = path.to_str().unwrap().to_owned();
        // All of it, only the writing, and nothing.
        let hold = |share| std::fs::OpenOptions::new().read(true).share_mode(share).open(&path).unwrap();
        for (share, both, read) in [(0, false, false), (FILE_SHARE_READ, false, true), (FILE_SHARE_READ | FILE_SHARE_WRITE, true, true)] {
            let other = hold(share);
            assert_eq!((open(&name, GENERIC_READ | GENERIC_WRITE).is_ok(), open(&name, GENERIC_READ).is_ok()), (both, read));
            drop(other);
        }
        // Something that is no controller is an error, and nothing is sent.
        assert!(controller(&name, (0x054c, 0x0ce6)).is_err());
        std::fs::remove_file(&path).unwrap();
    }
    #[test]
    fn a_path_says_the_maker_and_the_way() {
        let cable = r"\\?\HID#VID_054C&PID_0CE6&MI_03#8&2f1c0a7&0&0000#{4d1e55b2-f16f-11cf-88cb-001111000030}";
        let radio = r"\\?\HID#{00001124-0000-1000-8000-00805f9b34fb}_VID&0002054c_PID&09cc#8&1&3&0000#{4d1e55b2-f16f-11cf-88cb-001111000030}";
        assert_eq!((numbers(cable), bluetooth(cable)), (Some((0x054c, 0x0ce6)), false));
        assert_eq!((numbers(radio), bluetooth(radio)), (Some((0x054c, 0x09cc)), true));
        for other in [r"\\?\HID#ConvertedDevice&Col01#5&", r"\\?\HID#VID_&PID_0CE6#", r"\\?\HID#VID_54&PID_0CE6#", ""] {
            assert_eq!(numbers(other), None, "{other}");
        }
    }
    #[test]
    fn a_launcher_hides_what_it_passes_on() {
        let list = "0x045E/0x028E,0x054c/0x0ce6,,bad";
        assert!(ignored(list, "", 0x054c, 0x0ce6) && ignored(list, "", 0x045e, 0x028e));
        assert!(!ignored(list, "", 0x054c, 0x09cc) && !ignored("", "", 0x054c, 0x0ce6));
        // The other way round, only what is listed is read.
        assert!(ignored("", "0x28de/0x11ff", 0x054c, 0x0ce6) && !ignored("", "0x054c/0x0ce6", 0x054c, 0x0ce6));
    }
    #[test]
    fn a_controller_connected_both_ways_counts_once() {
        let (a, b) = (Some([1; 6]), Some([2; 6]));
        let (cable, radio) = (false, true);
        // A cable is plugged into one that plays over Bluetooth. It keeps its place.
        assert_eq!(places(&[(true, radio, a), (true, radio, b)]), [Some(0), Some(1)]);
        assert_eq!(places(&[(true, radio, a), (true, radio, b), (true, cable, a)]), [None, Some(1), Some(0)]);
        assert_eq!(places(&[(false, radio, a), (true, radio, b), (true, cable, a)]), [None, Some(1), Some(0)]);
        assert_eq!(places(&[(true, radio, a), (true, radio, b), (false, cable, a)]), [Some(0), Some(1), None]);
        // The other way round.
        assert_eq!(places(&[(true, cable, a), (true, radio, a)]), [Some(0), None]);
        assert_eq!(places(&[(false, cable, a), (true, radio, a)]), [None, Some(0)]);
        // Two without an address, and copies that all have the same one.
        assert_eq!(places(&[(true, cable, None), (true, radio, None)]), [Some(0), Some(1)]);
        assert_eq!(places(&[(true, cable, a), (true, cable, a)]), [Some(0), Some(1)]);
        assert_eq!(places(&[(false, radio, a), (true, cable, a), (true, cable, a)]), [None, Some(0), Some(2)]);
    }
    #[test]
    fn one_that_falls_silent_lets_go() {
        let (mut there, port) = pipe("silent", 1 << 16);
        let (line, _ended) = begin(port);
        for _ in 0..100 {
            there.write_all(&ps5(true)).unwrap();
        }
        wait("the press arrives", || cross(&line));
        let from = Instant::now();
        wait("the release", || !cross(&line));
        assert!(from.elapsed() < Duration::from_secs(5));
        there.write_all(&ps5(true)).unwrap();
        wait("it is back", || cross(&line));
    }
    /// On this computer, whatever it has. It opens only controllers of these makes.
    #[test]
    fn windows_answers() {
        assert!(paths().iter().all(|p| p.starts_with(r"\\?\")));
        let makes = Makes::new().unwrap();
        makes.read(&mut vec![]);
        makes.still();
        let from = Instant::now();
        drop(makes);
        assert!(from.elapsed() < Duration::from_secs(5));
    }
}
