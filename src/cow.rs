use std::fs;
use std::io;
use std::path::Path;

/// Copies `src` to `dst`, preferring OS-native Copy-on-Write (APFS `clonefile` on macOS,
/// Btrfs/XFS `FICLONE` on Linux) when supported and falling back to standard byte copy.
pub fn clone_or_copy(src: &Path, dst: &Path) -> io::Result<()> {
    if try_cow_clone(src, dst) {
        return Ok(());
    }
    fs::copy(src, dst)?;
    Ok(())
}

#[cfg(target_os = "macos")]
fn try_cow_clone(src: &Path, dst: &Path) -> bool {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    extern "C" {
        fn clonefile(
            src: *const libc::c_char,
            dst: *const libc::c_char,
            flags: libc::c_uint,
        ) -> libc::c_int;
    }

    let Ok(c_src) = CString::new(src.as_os_str().as_bytes()) else {
        return false;
    };
    let Ok(c_dst) = CString::new(dst.as_os_str().as_bytes()) else {
        return false;
    };
    let _ = fs::remove_file(dst);
    // SAFETY: c_src and c_dst are valid NUL-terminated C strings for the call duration.
    let rc = unsafe { clonefile(c_src.as_ptr(), c_dst.as_ptr(), 0) };
    rc == 0
}

#[cfg(target_os = "linux")]
fn try_cow_clone(src: &Path, dst: &Path) -> bool {
    use std::os::unix::io::AsRawFd;

    const FICLONE: libc::Ioctl = 0x4004_9409;

    let Ok(src_file) = fs::File::open(src) else {
        return false;
    };
    let Ok(dst_file) = fs::File::create(dst) else {
        return false;
    };
    // SAFETY: Both file descriptors are open and valid for the ioctl call.
    let rc = unsafe { libc::ioctl(dst_file.as_raw_fd(), FICLONE, src_file.as_raw_fd()) };
    if rc == 0 {
        true
    } else {
        drop(dst_file);
        let _ = fs::remove_file(dst);
        false
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn try_cow_clone(_src: &Path, _dst: &Path) -> bool {
    false
}
