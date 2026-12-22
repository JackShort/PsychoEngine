//! The system clipboard, for text the interface copies, cuts and pastes.
//!
//! - macOS uses the general `NSPasteboard` through the AppKit bindings the
//!   player already links.
//! - Windows uses Win32 `CF_UNICODETEXT` (`user32` / `kernel32` FFI, zero
//!   extra crates).
//! - Linux detects Wayland (`wl-copy` / `wl-paste`) and X11 (`xclip` / `xsel`)
//!   with bounded subprocess execution and falls back gracefully to a no-op /
//!   `None` when headless or when no helper tool is installed.

#[cfg(any(target_os = "windows", target_os = "linux", test))]
const MAX_CLIPBOARD_BYTES: usize = 4 * 1024 * 1024;

#[cfg(target_os = "linux")]
const SUBPROCESS_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(750);

/// Encode UTF-8 text as a NUL-terminated UTF-16 buffer for Win32
/// `CF_UNICODETEXT`. Embedded NULs are stripped so Win32 never truncates
/// mid-string, and input exceeding `MAX_CLIPBOARD_BYTES` is capped on a
/// complete scalar-value boundary.
#[cfg(any(target_os = "windows", test))]
pub(crate) fn encode_utf16_nul(text: &str) -> Vec<u16> {
    // Reserve one u16 for the terminating NUL.
    let max_units = (MAX_CLIPBOARD_BYTES / 2).saturating_sub(1);
    let mut out = Vec::with_capacity(text.len().min(max_units) + 1);
    let mut buf = [0u16; 2];
    for ch in text.chars() {
        if ch == '\0' {
            continue;
        }
        let encoded = ch.encode_utf16(&mut buf);
        if out.len() + encoded.len() > max_units {
            break;
        }
        out.extend_from_slice(encoded);
    }
    out.push(0);
    out
}

/// Decode a Win32 `CF_UNICODETEXT` buffer up to its first NUL terminator.
/// Lone surrogates from external applications are replaced lossily.
#[cfg(any(target_os = "windows", test))]
pub(crate) fn decode_utf16_nul(units: &[u16]) -> String {
    let end = units.iter().position(|&u| u == 0).unwrap_or(units.len());
    String::from_utf16_lossy(&units[..end])
}

#[cfg(target_os = "macos")]
pub fn write(text: &str) {
    use objc2_app_kit::{NSPasteboard, NSPasteboardTypeString};
    use objc2_foundation::NSString;
    // SAFETY: the general pasteboard is shared and thread safe, and both
    // arguments are valid objects.
    unsafe {
        let board = NSPasteboard::generalPasteboard();
        board.clearContents();
        board.setString_forType(&NSString::from_str(text), NSPasteboardTypeString);
    }
}

#[cfg(target_os = "macos")]
pub fn read() -> Option<String> {
    use objc2_app_kit::{NSPasteboard, NSPasteboardTypeString};
    // SAFETY: as above. The string is copied out before the pasteboard changes.
    unsafe {
        NSPasteboard::generalPasteboard()
            .stringForType(NSPasteboardTypeString)
            .map(|s| s.to_string())
    }
}

#[cfg(target_os = "windows")]
mod win {
    use super::{MAX_CLIPBOARD_BYTES, decode_utf16_nul, encode_utf16_nul};
    use std::{ffi::c_void, ptr, thread, time::Duration};

    const CF_UNICODETEXT: u32 = 13;
    const GMEM_MOVEABLE: u32 = 0x0002;

    #[link(name = "user32")]
    unsafe extern "system" {
        fn OpenClipboard(h_wnd_new_owner: *mut c_void) -> i32;
        fn CloseClipboard() -> i32;
        fn EmptyClipboard() -> i32;
        fn GetClipboardData(u_format: u32) -> *mut c_void;
        fn SetClipboardData(u_format: u32, h_mem: *mut c_void) -> *mut c_void;
        fn IsClipboardFormatAvailable(format: u32) -> i32;
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GlobalAlloc(u_flags: u32, dw_bytes: usize) -> *mut c_void;
        fn GlobalLock(h_mem: *mut c_void) -> *mut c_void;
        fn GlobalUnlock(h_mem: *mut c_void) -> i32;
        fn GlobalFree(h_mem: *mut c_void) -> *mut c_void;
        fn GlobalSize(h_mem: *mut c_void) -> usize;
    }

    struct ClipboardLock;
    impl Drop for ClipboardLock {
        fn drop(&mut self) {
            // SAFETY: ClipboardLock is only constructed after OpenClipboard succeeded.
            unsafe {
                CloseClipboard();
            }
        }
    }

    struct GlobalGuard(*mut c_void);
    impl Drop for GlobalGuard {
        fn drop(&mut self) {
            // SAFETY: GlobalGuard is only constructed after GlobalLock succeeded on this handle.
            unsafe {
                GlobalUnlock(self.0);
            }
        }
    }

    fn open_clipboard() -> Option<ClipboardLock> {
        for attempt in 0..5 {
            // SAFETY: null HWND associates the open clipboard with the current task.
            if unsafe { OpenClipboard(ptr::null_mut()) } != 0 {
                return Some(ClipboardLock);
            }
            if attempt < 4 {
                thread::sleep(Duration::from_millis(5));
            }
        }
        None
    }

    pub fn write(text: &str) {
        let units = encode_utf16_nul(text);
        let Some(byte_len) = units.len().checked_mul(std::mem::size_of::<u16>()) else {
            return;
        };
        let Some(_lock) = open_clipboard() else {
            return;
        };
        // SAFETY: clipboard is open and owned by this thread via `_lock`.
        unsafe {
            if EmptyClipboard() == 0 {
                return;
            }
            let hmem = GlobalAlloc(GMEM_MOVEABLE, byte_len);
            if hmem.is_null() {
                return;
            }
            let dst = GlobalLock(hmem);
            if dst.is_null() {
                GlobalFree(hmem);
                return;
            }
            ptr::copy_nonoverlapping(units.as_ptr() as *const u8, dst as *mut u8, byte_len);
            GlobalUnlock(hmem);
            // On success Windows assumes ownership of `hmem`; only free it on failure.
            if SetClipboardData(CF_UNICODETEXT, hmem).is_null() {
                GlobalFree(hmem);
            }
        }
    }

    pub fn read() -> Option<String> {
        // SAFETY: read-only format probe.
        if unsafe { IsClipboardFormatAvailable(CF_UNICODETEXT) } == 0 {
            return None;
        }
        let _lock = open_clipboard()?;
        // SAFETY: clipboard is open via `_lock`; `handle` is owned by the system and must not be freed.
        unsafe {
            let handle = GetClipboardData(CF_UNICODETEXT);
            if handle.is_null() {
                return None;
            }
            let size = GlobalSize(handle);
            let unit_count = size.min(MAX_CLIPBOARD_BYTES) / 2;
            if unit_count == 0 {
                return None;
            }
            let src = GlobalLock(handle);
            if src.is_null() {
                return None;
            }
            let _unlock = GlobalGuard(handle);
            let mut units = vec![0u16; unit_count];
            ptr::copy_nonoverlapping(src as *const u8, units.as_mut_ptr() as *mut u8, unit_count * 2);
            Some(decode_utf16_nul(&units))
        }
    }
}

#[cfg(target_os = "windows")]
pub fn write(text: &str) {
    win::write(text);
}

#[cfg(target_os = "windows")]
pub fn read() -> Option<String> {
    win::read()
}

#[cfg(any(target_os = "linux", test))]
mod unix_tools {
    use super::MAX_CLIPBOARD_BYTES;
    #[cfg(target_os = "linux")]
    use super::SUBPROCESS_TIMEOUT;
    #[cfg(target_os = "linux")]
    use std::ffi::OsString;
    use std::{
        env,
        ffi::OsStr,
        io::{Read, Write},
        path::{Path, PathBuf},
        process::{Command, Stdio},
        sync::mpsc,
        thread,
        time::{Duration, Instant},
    };

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(crate) struct DisplayEnv {
        pub wayland: bool,
        pub x11: bool,
    }

    impl DisplayEnv {
        pub(crate) fn from_values(
            wayland_display: Option<&str>,
            display: Option<&str>,
            session_type: Option<&str>,
            runtime_dir: Option<&str>,
        ) -> Self {
            let non_empty = |v: Option<&str>| v.is_some_and(|s| !s.trim().is_empty());
            let wayland = non_empty(wayland_display)
                || (session_type.is_some_and(|s| s.eq_ignore_ascii_case("wayland"))
                    && non_empty(runtime_dir));
            let x11 = non_empty(display);
            Self { wayland, x11 }
        }

        #[cfg(target_os = "linux")]
        pub(crate) fn current() -> Self {
            let var = |k: &str| env::var(k).ok();
            let wd = var("WAYLAND_DISPLAY");
            let d = var("DISPLAY");
            let st = var("XDG_SESSION_TYPE");
            let rd = var("XDG_RUNTIME_DIR");
            Self::from_values(wd.as_deref(), d.as_deref(), st.as_deref(), rd.as_deref())
        }
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(crate) enum LinuxBackend {
        WlClipboard,
        Xclip,
        Xsel,
    }

    impl LinuxBackend {
        pub(crate) fn write_command(self, empty: bool) -> (&'static str, &'static [&'static str]) {
            match self {
                Self::WlClipboard if empty => ("wl-copy", &["--clear"]),
                Self::WlClipboard => ("wl-copy", &["--type", "text/plain;charset=utf-8"]),
                Self::Xclip => ("xclip", &["-selection", "clipboard", "-in"]),
                Self::Xsel => ("xsel", &["--clipboard", "--input"]),
            }
        }

        pub(crate) fn read_command(self) -> (&'static str, &'static [&'static str]) {
            match self {
                Self::WlClipboard => ("wl-paste", &["--no-newline", "--type", "text"]),
                Self::Xclip => ("xclip", &["-selection", "clipboard", "-out"]),
                Self::Xsel => ("xsel", &["--clipboard", "--output"]),
            }
        }
    }

    /// Backends ordered by preference for the detected display session.
    /// Wayland sessions prefer `wl-clipboard` and fall back to XWayland
    /// (`xclip` -> `xsel`) when `DISPLAY` is also available.
    pub(crate) fn candidate_backends(env: DisplayEnv) -> &'static [LinuxBackend] {
        match (env.wayland, env.x11) {
            (true, true) => &[LinuxBackend::WlClipboard, LinuxBackend::Xclip, LinuxBackend::Xsel],
            (true, false) => &[LinuxBackend::WlClipboard],
            (false, true) => &[LinuxBackend::Xclip, LinuxBackend::Xsel],
            (false, false) => &[],
        }
    }

    /// Select the highest-priority available backend for a read or write op.
    #[cfg(test)]
    pub(crate) fn select_backend(
        env: DisplayEnv,
        write_op: bool,
        mut has_tool: impl FnMut(&str) -> bool,
    ) -> Option<LinuxBackend> {
        candidate_backends(env).iter().copied().find(|backend| {
            let tool = if write_op {
                backend.write_command(false).0
            } else {
                backend.read_command().0
            };
            has_tool(tool)
        })
    }

    fn is_executable(path: &Path) -> bool {
        let Ok(meta) = std::fs::metadata(path) else {
            return false;
        };
        if !meta.is_file() {
            return false;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            meta.permissions().mode() & 0o111 != 0
        }
        #[cfg(not(unix))]
        {
            true
        }
    }

    pub(crate) fn find_in_path(program: &str, path_var: Option<&OsStr>) -> Option<PathBuf> {
        if program.is_empty() || program.contains(['/', '\\', '\0']) {
            return None;
        }
        let path_var = path_var?;
        for dir in env::split_paths(path_var) {
            if dir.as_os_str().is_empty() {
                continue;
            }
            let candidate = dir.join(program);
            if is_executable(&candidate) {
                return Some(candidate);
            }
        }
        None
    }

    fn wait_bounded(child: &mut std::process::Child, timeout: Duration) -> Option<std::process::ExitStatus> {
        let deadline = Instant::now() + timeout;
        loop {
            match child.try_wait() {
                Ok(Some(status)) => return Some(status),
                Ok(None) => {
                    if Instant::now() >= deadline {
                        let _ = child.kill();
                        let _ = child.wait();
                        return None;
                    }
                    thread::sleep(Duration::from_millis(5));
                }
                Err(_) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
            }
        }
    }

    /// Run a clipboard write helper with null stdout/stderr (so daemonizing
    /// helpers like `wl-copy` and `xclip` never keep pipes open) and a strict
    /// wall-clock deadline.
    pub(crate) fn run_bounded_write(
        program: &OsStr,
        args: &[&str],
        data: &[u8],
        timeout: Duration,
    ) -> bool {
        let payload = if data.len() > MAX_CLIPBOARD_BYTES {
            &data[..MAX_CLIPBOARD_BYTES]
        } else {
            data
        };
        let mut child = match Command::new(program)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            Ok(child) => child,
            Err(_) => return false,
        };
        let writer = child.stdin.take().map(|mut stdin| {
            let owned = payload.to_vec();
            thread::spawn(move || {
                let _ = stdin.write_all(&owned);
            })
        });
        let ok = wait_bounded(&mut child, timeout).is_some_and(|status| status.success());
        if let Some(handle) = writer {
            let _ = handle.join();
        }
        ok
    }

    /// Run a clipboard read helper with bounded output size and wall-clock timeout.
    pub(crate) fn run_bounded_read(
        program: &OsStr,
        args: &[&str],
        max_bytes: usize,
        timeout: Duration,
    ) -> Option<String> {
        let mut child = Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let stdout = child.stdout.take()?;
        let (tx, rx) = mpsc::channel();
        let reader = thread::spawn(move || {
            let mut buf = Vec::new();
            let res = stdout.take((max_bytes as u64).saturating_add(1)).read_to_end(&mut buf);
            let _ = tx.send(res.map(|_| buf));
        });
        let status = wait_bounded(&mut child, timeout);
        let Some(status) = status.filter(|s| s.success()) else {
            let _ = reader.join();
            return None;
        };
        let _ = status;
        let bytes = rx.recv_timeout(Duration::from_millis(100)).ok()?.ok()?;
        let _ = reader.join();
        if bytes.len() > max_bytes {
            return None;
        }
        String::from_utf8(bytes).ok()
    }

    #[cfg(target_os = "linux")]
    pub fn write(text: &str) {
        let env = DisplayEnv::current();
        let path_var: Option<OsString> = env::var_os("PATH");
        for &backend in candidate_backends(env) {
            let (program, args) = backend.write_command(text.is_empty());
            let Some(bin) = find_in_path(program, path_var.as_deref()) else {
                continue;
            };
            let data = if matches!(backend, LinuxBackend::WlClipboard) && text.is_empty() {
                &[][..]
            } else {
                text.as_bytes()
            };
            if run_bounded_write(bin.as_os_str(), args, data, SUBPROCESS_TIMEOUT) {
                return;
            }
        }
    }

    #[cfg(target_os = "linux")]
    pub fn read() -> Option<String> {
        let env = DisplayEnv::current();
        let path_var: Option<OsString> = env::var_os("PATH");
        for &backend in candidate_backends(env) {
            let (program, args) = backend.read_command();
            let Some(bin) = find_in_path(program, path_var.as_deref()) else {
                continue;
            };
            if let Some(text) =
                run_bounded_read(bin.as_os_str(), args, MAX_CLIPBOARD_BYTES, SUBPROCESS_TIMEOUT)
            {
                return Some(text);
            }
        }
        None
    }
}

#[cfg(target_os = "linux")]
pub fn write(text: &str) {
    unix_tools::write(text);
}

#[cfg(target_os = "linux")]
pub fn read() -> Option<String> {
    unix_tools::read()
}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
pub fn write(_: &str) {}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
pub fn read() -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::unix_tools::{
        DisplayEnv, LinuxBackend, candidate_backends, find_in_path, run_bounded_read,
        run_bounded_write, select_backend,
    };
    use std::ffi::OsStr;
    use std::time::{Duration, Instant};

    #[test]
    fn utf16_round_trip_handles_ascii_unicode_multiline_and_surrogate_pairs() {
        let samples = [
            "",
            "hello world",
            "line 1\nline 2\r\nline 3",
            "日本語 · Ελληνικά · العربية",
            "🦀 PsychoEngine 𝄞 4K",
        ];
        for sample in samples {
            let encoded = encode_utf16_nul(sample);
            assert_eq!(encoded.last(), Some(&0), "must be NUL-terminated");
            assert!(
                !encoded[..encoded.len() - 1].contains(&0),
                "no interior NULs allowed"
            );
            assert_eq!(decode_utf16_nul(&encoded), sample);
        }
    }

    #[test]
    fn utf16_decode_stops_at_first_nul_and_handles_padding_and_lone_surrogates() {
        // Win32 GlobalSize often rounds up beyond the terminating NUL.
        let mut units = encode_utf16_nul("lantern");
        units.extend_from_slice(&[b'X' as u16, b'Y' as u16, 0]);
        assert_eq!(decode_utf16_nul(&units), "lantern");

        // Unterminated buffer decodes all present units without panicking.
        assert_eq!(decode_utf16_nul(&[b'o' as u16, b'k' as u16]), "ok");

        // Lone high surrogate decodes lossily to U+FFFD rather than failing.
        assert_eq!(decode_utf16_nul(&[0xD83D, b'!' as u16, 0]), "\u{FFFD}!");
    }

    #[test]
    fn utf16_encode_strips_embedded_nuls_and_caps_oversized_input_cleanly() {
        let encoded = encode_utf16_nul("ab\0cd\0ef");
        assert_eq!(decode_utf16_nul(&encoded), "abcdef");

        // Surrogate-pair heavy string larger than MAX_CLIPBOARD_BYTES must stay
        // within the cap and never split a surrogate pair.
        let big = "🦀".repeat((MAX_CLIPBOARD_BYTES / 4) + 100);
        let encoded = encode_utf16_nul(&big);
        assert!(encoded.len() * 2 <= MAX_CLIPBOARD_BYTES);
        assert_eq!(encoded.last(), Some(&0));
        let decoded = decode_utf16_nul(&encoded);
        assert!(decoded.chars().all(|c| c == '🦀'));
        assert!(!decoded.is_empty());
    }

    #[test]
    fn linux_backend_selection_and_fallback_order() {
        let wayland_xwayland = DisplayEnv::from_values(Some("wayland-0"), Some(":0"), None, None);
        assert_eq!(
            candidate_backends(wayland_xwayland),
            &[LinuxBackend::WlClipboard, LinuxBackend::Xclip, LinuxBackend::Xsel]
        );
        // Wayland prefers wl-copy / wl-paste when present.
        assert_eq!(
            select_backend(wayland_xwayland, true, |t| t == "wl-copy" || t == "xclip"),
            Some(LinuxBackend::WlClipboard)
        );
        assert_eq!(
            select_backend(wayland_xwayland, false, |t| t == "wl-paste" || t == "xclip"),
            Some(LinuxBackend::WlClipboard)
        );
        // If wl-copy is missing on Wayland+XWayland, falls back to xclip then xsel.
        assert_eq!(
            select_backend(wayland_xwayland, true, |t| t == "xclip" || t == "xsel"),
            Some(LinuxBackend::Xclip)
        );
        assert_eq!(
            select_backend(wayland_xwayland, false, |t| t == "xsel"),
            Some(LinuxBackend::Xsel)
        );

        // Pure Wayland (no DISPLAY) never tries X11 tools.
        let pure_wayland = DisplayEnv::from_values(None, None, Some("wayland"), Some("/run/user/1000"));
        assert_eq!(candidate_backends(pure_wayland), &[LinuxBackend::WlClipboard]);
        assert_eq!(select_backend(pure_wayland, true, |t| t == "xclip"), None);
        assert_eq!(
            select_backend(pure_wayland, true, |t| t == "wl-copy"),
            Some(LinuxBackend::WlClipboard)
        );

        // Pure X11 prefers xclip then xsel, ignoring wl-clipboard.
        let x11 = DisplayEnv::from_values(Some(""), Some(":1"), Some("x11"), None);
        assert_eq!(candidate_backends(x11), &[LinuxBackend::Xclip, LinuxBackend::Xsel]);
        assert_eq!(
            select_backend(x11, true, |t| t == "wl-copy" || t == "xsel"),
            Some(LinuxBackend::Xsel)
        );

        // Headless environment selects no backend (graceful no-op / None).
        let headless = DisplayEnv::from_values(None, None, None, None);
        assert!(candidate_backends(headless).is_empty());
        assert_eq!(select_backend(headless, true, |_| true), None);
        assert_eq!(select_backend(headless, false, |_| true), None);

        // Command shapes stay valid for empty clear vs text writes and reads.
        assert_eq!(LinuxBackend::WlClipboard.write_command(true), ("wl-copy", &["--clear"][..]));
        assert_eq!(
            LinuxBackend::WlClipboard.read_command(),
            ("wl-paste", &["--no-newline", "--type", "text"][..])
        );
    }

    #[test]
    fn find_in_path_respects_order_and_executable_bit() {
        let root = std::env::temp_dir().join(format!("pe-clip-path-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let first = root.join("bin1");
        let second = root.join("bin2");
        std::fs::create_dir_all(&first).unwrap();
        std::fs::create_dir_all(&second).unwrap();

        let non_exec = first.join("my-clip");
        let exec = second.join("my-clip");
        std::fs::write(&non_exec, "#!/bin/sh\n").unwrap();
        std::fs::write(&exec, "#!/bin/sh\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&non_exec, std::fs::Permissions::from_mode(0o644)).unwrap();
            std::fs::set_permissions(&exec, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let joined = std::env::join_paths([&first, &second]).unwrap();
        let found = find_in_path("my-clip", Some(joined.as_os_str()));
        #[cfg(unix)]
        assert_eq!(found, Some(exec));
        #[cfg(not(unix))]
        assert_eq!(found, Some(non_exec));

        assert_eq!(find_in_path("../my-clip", Some(joined.as_os_str())), None);
        assert_eq!(find_in_path("missing-tool", Some(joined.as_os_str())), None);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn bounded_subprocess_write_read_round_trip_and_limits() {
        let dir = std::env::temp_dir().join(format!("pe-clip-io-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("clip.txt");
        let file_str = file.to_string_lossy().into_owned();

        // Write via stdin to a mock helper and read back cleanly.
        let write_cmd = format!("cat > \"{}\"", file_str);
        assert!(run_bounded_write(
            OsStr::new("/bin/sh"),
            &["-c", &write_cmd],
            "hello 🦀 clipboard\nline2".as_bytes(),
            Duration::from_secs(60),
        ));
        let read_cmd = format!("cat \"{}\"", file_str);
        let got = run_bounded_read(
            OsStr::new("/bin/sh"),
            &["-c", &read_cmd],
            1024,
            Duration::from_secs(60),
        );
        assert_eq!(got.as_deref(), Some("hello 🦀 clipboard\nline2"));

        // Output exceeding max_bytes is rejected cleanly with None.
        let oversized = run_bounded_read(
            OsStr::new("/bin/sh"),
            &["-c", &read_cmd],
            8,
            Duration::from_secs(60),
        );
        assert_eq!(oversized, None);

        // Non-zero exit returns false / None gracefully.
        assert!(!run_bounded_write(
            OsStr::new("/bin/sh"),
            &["-c", "exit 1"],
            b"ignored",
            Duration::from_secs(60),
        ));
        assert_eq!(
            run_bounded_read(OsStr::new("/bin/sh"), &["-c", "exit 1"], 1024, Duration::from_secs(60)),
            None
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn bounded_subprocess_kills_hung_helper_within_timeout() {
        // The helper alone would take 300 s, so returning well before that shows
        // it was killed, however busy the machine is.
        let start = Instant::now();
        assert!(!run_bounded_write(
            OsStr::new("/bin/sh"),
            &["-c", "exec sleep 300"],
            b"abc",
            Duration::from_millis(80),
        ));
        assert!(start.elapsed() < Duration::from_secs(120));

        let start = Instant::now();
        assert_eq!(
            run_bounded_read(
                OsStr::new("/bin/sh"),
                &["-c", "exec sleep 300"],
                1024,
                Duration::from_millis(80),
            ),
            None
        );
        assert!(start.elapsed() < Duration::from_secs(120));
    }
}
