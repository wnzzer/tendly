//! How many files the server may have open at once.
//!
//! A service started by launchd gets a soft limit of 256, and one started by
//! systemd 1024. Every terminal, chat client, paired machine and Git command
//! takes some of that. The soft limit is raised to [`ENOUGH`]; the hard limit
//! stays, and one that is higher already is left alone.
//!
//! The programs started here inherit it: clients, terminals, Git and acceptance
//! commands. That is why it is no higher. A program that goes through every
//! number up to its limit before it starts another one does so in no time, and
//! one that wants more can still raise its own.

/// The most macOS promises to grant (`OPEN_MAX`), and plenty elsewhere.
#[cfg(unix)]
const ENOUGH: u64 = 10_240;

/// The soft limit to ask for, if that is more than there is.
#[cfg(unix)]
fn wanted(soft: u64, hard: u64, system: Option<u64>) -> Option<u64> {
    let most = ENOUGH.min(hard).min(system.unwrap_or(u64::MAX));
    (soft < most).then_some(most)
}

/// The most macOS lets one process open, whatever its hard limit says.
#[cfg(target_os = "macos")]
fn system_limit() -> Option<u64> {
    let mut most: libc::c_int = 0;
    let mut size = size_of::<libc::c_int>();
    // SAFETY: `most` is as large as `size` says, and nothing is written into
    // the system.
    let read = unsafe {
        libc::sysctlbyname(
            c"kern.maxfilesperproc".as_ptr(),
            (&raw mut most).cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    u64::try_from(most)
        .ok()
        .filter(|most| read == 0 && *most > 0)
}

#[cfg(all(unix, not(target_os = "macos")))]
fn system_limit() -> Option<u64> {
    None
}

#[cfg(unix)]
fn limits() -> std::io::Result<libc::rlimit> {
    let mut limit = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: `limit` is what is written to.
    if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) } == -1 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(limit)
}

/// Raise the soft limit. The one there was and the one there is, or `None` when
/// it was high enough.
#[cfg(unix)]
fn raise() -> std::io::Result<Option<(u64, u64)>> {
    let mut limit = limits()?;
    let before = limit.rlim_cur;
    let Some(most) = wanted(before, limit.rlim_max, system_limit()) else {
        return Ok(None);
    };
    limit.rlim_cur = most;
    // SAFETY: only reads `limit`.
    if unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &limit) } == -1 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(Some((before, most)))
}

/// Raise it for the server. It starts all the same when that fails.
pub(crate) fn raise_for_server() {
    #[cfg(unix)]
    match raise() {
        Ok(Some((before, now))) => {
            tracing::info!("raised the limit on open files from {before} to {now}");
        }
        Ok(None) => {}
        Err(error) => tracing::warn!("could not raise the limit on open files: {error}"),
    }
}

/// The tests run as one process that has as much open as a busy server, and
/// Tendly runs them as acceptance commands under the limit it was started with.
/// They have no beginning of their own in common, so this is done once by the
/// loader, before the first of them and before there is a second thread.
#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
#[used]
#[cfg_attr(
    target_os = "macos",
    unsafe(link_section = "__DATA,__mod_init_func,mod_init_funcs")
)]
#[cfg_attr(target_os = "linux", unsafe(link_section = ".init_array"))]
static BEFORE_THE_TESTS: extern "C" fn() = {
    extern "C" fn before_the_tests() {
        let _ = raise();
    }
    before_the_tests
};

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
mod tests {
    use super::*;

    #[test]
    fn the_limit_on_open_files_only_goes_up_and_never_past_what_is_allowed() {
        let unlimited = libc::RLIM_INFINITY;
        assert_eq!(wanted(256, unlimited, Some(61_440)), Some(ENOUGH));
        assert_eq!(wanted(1024, 524_288, None), Some(ENOUGH));
        assert_eq!(wanted(256, 4096, None), Some(4096));
        assert_eq!(wanted(256, unlimited, Some(2048)), Some(2048));
        for enough in [ENOUGH, 1_048_576, unlimited] {
            assert_eq!(wanted(enough, unlimited, Some(61_440)), None);
        }
        assert_eq!(wanted(4096, 4096, None), None);
    }

    #[test]
    fn the_tests_and_what_they_start_may_open_enough_files() {
        let limit = limits().unwrap();
        let least = ENOUGH
            .min(limit.rlim_max)
            .min(system_limit().unwrap_or(u64::MAX));
        assert!(limit.rlim_cur >= least, "{} < {least}", limit.rlim_cur);
        // Raised already: nothing is left to do.
        assert_eq!(raise().unwrap(), None);
        let inherited = std::process::Command::new("sh")
            .args(["-c", "ulimit -S -n"])
            .output()
            .unwrap();
        let inherited = String::from_utf8(inherited.stdout).unwrap();
        assert!(
            inherited.trim() == "unlimited" || inherited.trim().parse::<u64>().unwrap() >= least,
            "{inherited}"
        );
    }
}
