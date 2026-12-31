use std::io;
use tokio::process::{Child, Command};

const MEMORY_BUDGET: libc::rlim_t = 512 * 1024 * 1024;

pub(super) fn prepare(command: &mut Command) {
    command.process_group(0);

    #[cfg(target_os = "linux")]
    {
        let parent = std::process::id() as libc::pid_t;
        // SAFETY: The pre-exec hook only calls prctl/getppid and constructs
        // allocation-free errors. It never touches parent-owned resources.
        unsafe {
            command.pre_exec(move || {
                let zero: libc::c_ulong = 0;
                let enabled: libc::c_ulong = 1;
                let signal = libc::SIGKILL as libc::c_ulong;
                if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, enabled, zero, zero, zero) == -1
                    || libc::prctl(libc::PR_SET_PDEATHSIG, signal, zero, zero, zero) == -1
                {
                    return Err(io::Error::last_os_error());
                }
                if libc::getppid() != parent {
                    return Err(io::ErrorKind::BrokenPipe.into());
                }
                Ok(())
            });
        }
    }
}

pub(super) fn kill_group(child: &Child) {
    if let Some(pid) = child.id() {
        // SAFETY: process_group(0) made the child its own group leader.
        // We haven't waited on it, so its PID cannot have been reused.
        unsafe { libc::kill(-(pid as libc::pid_t), libc::SIGKILL) };
    }
}

// Run after exec (the parent's mappings may exceed the budget), before
// reading even the first byte of an untrusted frame.
pub(super) fn limit_worker() -> io::Result<()> {
    let limit = |resource, cap| {
        let mut bounds = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        // SAFETY: `bounds` is a writable rlimit for getrlimit and a
        // readable rlimit for setrlimit. These calls affect only this worker.
        unsafe {
            if libc::getrlimit(resource, &mut bounds) != 0 {
                return Err(io::Error::last_os_error());
            }
            // Do not raise a stricter limit inherited from the launcher.
            bounds.rlim_max = bounds.rlim_max.min(cap);
            bounds.rlim_cur = bounds.rlim_cur.min(bounds.rlim_max);
            if libc::setrlimit(resource, &bounds) != 0 {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(())
    };
    limit(libc::RLIMIT_CORE, 0)?;
    limit(libc::RLIMIT_FSIZE, 0)?;
    limit(libc::RLIMIT_NOFILE, 64)?;
    limit(libc::RLIMIT_CPU, 60)?;
    limit(libc::RLIMIT_AS, address_space_limit()?)
}

#[cfg(not(target_os = "macos"))]
fn address_space_limit() -> io::Result<libc::rlim_t> {
    Ok(MEMORY_BUDGET)
}

#[cfg(target_os = "macos")]
fn address_space_limit() -> io::Result<libc::rlim_t> {
    // dyld's shared-cache mappings are already present before main and count
    // toward Darwin's address-space limit. Budget growth above that baseline.
    let mut info = std::mem::MaybeUninit::<libc::proc_taskinfo>::uninit();
    let size = std::mem::size_of::<libc::proc_taskinfo>() as libc::c_int;
    // SAFETY: proc_pidinfo gets a writable buffer of the exact requested size.
    let read = unsafe {
        libc::proc_pidinfo(
            libc::getpid(),
            libc::PROC_PIDTASKINFO,
            0,
            info.as_mut_ptr().cast(),
            size,
        )
    };
    if read != size {
        return Err(io::Error::other("Could not measure worker address space"));
    }
    // SAFETY: A full-sized result from PROC_PIDTASKINFO initialized the struct.
    unsafe { info.assume_init() }
        .pti_virtual_size
        .checked_add(MEMORY_BUDGET)
        .ok_or_else(|| io::Error::other("Worker address-space budget overflowed"))
}
