//! The system clipboard, for text the interface copies, cuts and pastes.
//! macOS uses the general pasteboard through the AppKit bindings the player
//! already links. Elsewhere copy does nothing and paste finds nothing, as in
//! a page without clipboard permission.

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
    unsafe { NSPasteboard::generalPasteboard().stringForType(NSPasteboardTypeString).map(|s| s.to_string()) }
}
#[cfg(not(target_os = "macos"))]
pub fn write(_: &str) {}
#[cfg(not(target_os = "macos"))]
pub fn read() -> Option<String> {
    None
}
