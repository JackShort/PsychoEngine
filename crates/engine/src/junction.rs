//! A folder that leads to another one, without a file of its own. Windows calls it a junction.
//! Any user may make one, unlike a symbolic link, and it takes a twentieth of a second at most,
//! however many files the other folder has.
use crate::project;
use std::{
    fs::{self, File},
    io,
    os::windows::{ffi::OsStrExt, fs::OpenOptionsExt, io::AsRawHandle},
    path::Path,
    ptr,
};
use windows_sys::Win32::{
    Storage::FileSystem::{FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT},
    System::{IO::DeviceIoControl, Ioctl::FSCTL_SET_REPARSE_POINT, SystemServices::IO_REPARSE_TAG_MOUNT_POINT},
};

/// Make the folder `at` lead to `to`. An error where the disk can't, or where `to` lies on
/// another computer, and then `at` doesn't exist.
pub fn make(to: &Path, at: &Path) -> io::Result<()> {
    let to = project::canonical(to)?;
    let plain = to.to_str().ok_or(io::ErrorKind::InvalidInput)?;
    let plain = plain.strip_prefix(r"\\?\").unwrap_or(plain);
    if plain.as_bytes().get(1) != Some(&b':') || !to.is_dir() {
        return Err(io::ErrorKind::Unsupported.into());
    }
    let packet = packet(plain)?;
    fs::create_dir(at)?;
    let done = File::options()
        .write(true)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(at)
        .and_then(|folder| {
            let mut size = 0;
            let ok = unsafe {
                DeviceIoControl(folder.as_raw_handle(), FSCTL_SET_REPARSE_POINT, packet.as_ptr().cast(), packet.len() as u32,
                    ptr::null_mut(), 0, &mut size, ptr::null_mut())
            };
            if ok == 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
        });
    if done.is_err() {
        let _ = fs::remove_dir(at);
    }
    done
}

/// What the system stores: the tag, the length of the rest, then where in the text the two
/// spellings of the path are. The first is for the system, the second is shown to users.
fn packet(plain: &str) -> io::Result<Vec<u8>> {
    let text = |s: &str| std::ffi::OsStr::new(s).encode_wide().flat_map(u16::to_le_bytes).collect::<Vec<_>>();
    let (inner, shown) = (text(&format!(r"\??\{plain}")), text(plain));
    let rest = 8 + inner.len() + 2 + shown.len() + 2;
    // The system takes at most 16 KiB with the header.
    if rest + 8 > 16 * 1024 {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut out = IO_REPARSE_TAG_MOUNT_POINT.to_le_bytes().to_vec();
    for n in [rest, 0, 0, inner.len(), inner.len() + 2, shown.len()] {
        out.extend((n as u16).to_le_bytes());
    }
    for part in [inner, shown] {
        out.extend(part);
        out.extend([0, 0]);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_leads_to_another_until_it_is_removed() {
        let root = std::env::temp_dir().join(format!("pe junction ü {}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        // One path is ordinary, the other longer than the system takes in its ordinary form.
        let deep = root.join("a".repeat(120)).join("b".repeat(120));
        for (to, at) in [(root.join("to"), root.join("at")), (deep.join("to"), deep.join("at"))] {
            fs::create_dir_all(to.join("inner")).unwrap();
            fs::write(to.join("inner/page"), b"page").unwrap();
            make(&to, &at).unwrap();
            assert_eq!(fs::read(at.join("inner/page")).unwrap(), b"page");
            assert!(fs::symlink_metadata(&at).unwrap().file_type().is_symlink());
            assert_eq!(fs::read_link(&at).unwrap().canonicalize().unwrap(), to.canonicalize().unwrap());
            assert!(make(&to, &at).is_err() && at.join("inner/page").is_file(), "it was there already");
            // Going away, it leaves what it leads to.
            fs::remove_dir_all(&at).unwrap();
            assert!(!at.exists() && to.join("inner/page").is_file());
            assert!(make(&to.join("missing"), &at).is_err() && !at.exists());
        }
        fs::remove_dir_all(&root).unwrap();
    }
}
