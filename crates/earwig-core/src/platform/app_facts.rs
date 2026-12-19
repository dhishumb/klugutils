//! Per-process facts the listener list uses to say what an app is: when
//! the process started (with its pid, the cache key) and its working
//! directory. Cheap libproc calls; nothing runs a tool.

/// When `pid` started, in milliseconds since the Unix epoch.
#[cfg(target_os = "macos")]
pub(crate) fn started_ms(pid: u32) -> Option<u64> {
    use libproc::bsd_info::BSDInfo;
    let i = libproc::proc_pid::pidinfo::<BSDInfo>(pid as i32, 0).ok()?;
    Some(i.pbi_start_tvsec * 1000 + i.pbi_start_tvusec / 1000)
}

/// The working directory of `pid` (the user's own processes only), from
/// `proc_pidinfo(PROC_PIDVNODEPATHINFO)` (libproc's `pidcwd` is not
/// implemented on macOS).
#[cfg(target_os = "macos")]
pub(crate) fn cwd(pid: u32) -> Option<String> {
    let size = std::mem::size_of::<libc::proc_vnodepathinfo>();
    // SAFETY: plain-data C struct; all zeroes is a valid value.
    let mut info: libc::proc_vnodepathinfo = unsafe { std::mem::zeroed() };
    // SAFETY: the buffer is `size` bytes and the kernel writes at most that.
    let n = unsafe {
        libc::proc_pidinfo(
            pid as libc::c_int,
            libc::PROC_PIDVNODEPATHINFO,
            0,
            (&mut info as *mut libc::proc_vnodepathinfo).cast(),
            size as libc::c_int,
        )
    };
    if n as usize != size {
        return None;
    }
    let bytes: Vec<u8> = info
        .pvi_cdir
        .vip_path
        .iter()
        .flatten()
        .take_while(|c| **c != 0)
        .map(|c| *c as u8)
        .collect();
    let s = String::from_utf8_lossy(&bytes).into_owned();
    (!s.is_empty()).then_some(s)
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn started_ms(_pid: u32) -> Option<u64> {
    None
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn cwd(_pid: u32) -> Option<String> {
    None
}
