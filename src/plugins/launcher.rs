//! Windows native apps run in a kill-on-close job. Isolated apps additionally
//! use a capability-free AppContainer with no child processes.
//! Linux uses bubblewrap namespaces and macOS uses a Seatbelt profile for
//! isolated apps. Both supervise ordinary apps in a private process group.
//!
//! For a portable install, use an ordinary local NTFS directory. The plugin
//! image, any DLLs it needs, and its working directory must be readable and
//! executable/traversable by the AppContainer. Windows ACLs commonly already
//! allow this via ALL APPLICATION PACKAGES (S-1-15-2-1). If the install ACLs
//! don't, grant RX only on the required files and traversal on their parent
//! directories to the package SID reported in a launch error. Do not grant
//! write access or change ACLs on the user's profile or the host data directory.
//! Windows registers a per-user profile per approved absolute image path. Its
//! storage belongs to the AppContainer; the launcher grants no other storage
//! or network capabilities. The launcher also refuses profiles with a known
//! loopback exemption. The OS still controls the effective ACLs and firewall.

use iarsee_sdk::{Event, View};
use std::{io, path::Path, time::Duration};

const FRAME: usize = 16 * 1024;
const DEADLINE: Duration = Duration::from_secs(3);

pub struct Process(platform::Child);

/// Launch an authorized absolute path. Hold `native::verified_file` open
/// across this call to keep the approved image unchanged during launch on Windows.
/// An isolated request requires the platform sandbox and never falls back.
pub fn spawn(exe: &Path, isolated: bool) -> Result<Process, String> {
    platform::spawn(exe, isolated).map(Process)
}

impl Process {
    pub async fn call(&mut self, event: &Event) -> Result<View, String> {
        // Dropping a call after any I/O may leave a partial request or reply.
        // Kill the guest before allowing any subsequent call on this object.
        struct Exchange<'a>(&'a mut platform::Child, bool);
        impl Drop for Exchange<'_> {
            fn drop(&mut self) {
                if !self.1 {
                    self.0.stop();
                }
            }
        }

        let mut request = Vec::new();
        serde_json::to_writer(RequestWriter(&mut request), event)
            .map_err(|_| "App event exceeds 16 KiB or could not be encoded")?;
        request.push(b'\n');

        let mut exchange = Exchange(&mut self.0, false);
        let result = tokio::time::timeout(DEADLINE, exchange.0.exchange(request))
            .await
            .map_err(|_| "Native app exceeded its three-second deadline")?;
        exchange.1 = result.is_ok();
        result
    }

    pub fn exited(&self) -> bool {
        self.0.exited()
    }
}

// serde_json may write a string in a single large slice. Reject it before
// growing the buffer beyond the wire limit.
struct RequestWriter<'a>(&'a mut Vec<u8>);

impl io::Write for RequestWriter<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > FRAME - self.0.len() {
            return Err(io::Error::other("App event exceeds 16 KiB"));
        }
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn decode_reply(mut reply: Vec<u8>) -> Result<View, String> {
    if reply.pop() != Some(b'\n') {
        return Err("Incomplete or oversized native app reply".into());
    }
    serde_json::from_slice(&reply).map_err(|_| "Invalid native app reply".into())
}

#[cfg(not(windows))]
mod platform {
    use super::*;
    use std::process::Stdio;
    use tokio::{
        io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader},
        process::{ChildStdin, ChildStdout, Command},
    };

    pub(super) struct Child {
        process: tokio::process::Child,
        input: ChildStdin,
        output: BufReader<ChildStdout>,
        stopped: bool,
        startup_hint: Option<&'static str>,
    }

    #[cfg(target_os = "linux")]
    const ISOLATION_HINT: &str =
        "Isolated native app did not start; check bubblewrap and unprivileged user namespaces";
    #[cfg(target_os = "macos")]
    const ISOLATION_HINT: &str =
        "Isolated native app did not start; check macOS sandbox-exec and the Seatbelt profile";
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    const ISOLATION_HINT: &str = "Isolated native apps are unsupported on this platform";

    #[cfg(target_os = "linux")]
    fn isolated_command(exe: &Path, dir: &Path) -> Result<Command, String> {
        const GUEST_DIR: &str = "/plugin";
        let bwrap = ["/usr/bin/bwrap", "/bin/bwrap"]
            .into_iter()
            .map(Path::new)
            .find(|path| path.is_file())
            .ok_or("Isolated native apps require bubblewrap at /usr/bin/bwrap or /bin/bwrap")?;
        let name = exe.file_name().ok_or("Invalid native app filename")?;
        let mut cmd = super::super::native::command(bwrap);
        cmd.args([
            "--unshare-all",
            "--unshare-user", // Required, whereas --unshare-all only tries it.
            "--die-with-parent",
            "--ro-bind",
            "/usr",
            "/usr",
            "--ro-bind-try",
            "/lib",
            "/lib",
            "--ro-bind-try",
            "/lib64",
            "/lib64",
            "--tmpfs",
            "/tmp",
            "--proc",
            "/proc",
            "--dev",
            "/dev",
            "--ro-bind",
        ])
        .arg(dir)
        .args([GUEST_DIR, "--chdir", GUEST_DIR, "--"])
        .arg(Path::new(GUEST_DIR).join(name));
        Ok(cmd)
    }

    #[cfg(target_os = "macos")]
    fn isolated_command(exe: &Path, dir: &Path) -> Result<Command, String> {
        let sandbox_exec = Path::new("/usr/bin/sandbox-exec");
        if !sandbox_exec.is_file() {
            return Err("Isolated native apps require /usr/bin/sandbox-exec".into());
        }
        let mut cmd = super::super::native::command(sandbox_exec);
        cmd.arg("-p").arg(seatbelt_profile(exe, dir)?).arg(exe);
        Ok(cmd)
    }

    #[cfg(target_os = "macos")]
    fn seatbelt_path(path: &Path) -> Result<&str, String> {
        let value = path.to_str().ok_or("Non-UTF-8 native app path")?;
        if value
            .chars()
            .any(|c| c.is_control() || matches!(c, '"' | '\\'))
        {
            return Err("Unsafe path characters for macOS Seatbelt profile".into());
        }
        Ok(value)
    }

    #[cfg(target_os = "macos")]
    fn seatbelt_profile(exe: &Path, dir: &Path) -> Result<String, String> {
        let exe = seatbelt_path(exe)?;
        let mut ancestors = String::new();
        for path in dir.ancestors().skip(1) {
            let value = seatbelt_path(path)?;
            ancestors.push_str(&format!(" (literal \"{value}\")"));
        }
        let dir = seatbelt_path(dir)?;
        Ok(format!(
            concat!(
                "(version 1)\n",
                "(deny default)\n",
                "(allow process-exec (literal \"{exe}\"))\n",
                "(deny process-fork)\n",
                "(allow file-read* (subpath \"/usr/lib\") (subpath \"/System/Library\") ",
                "(subpath \"/Library/Apple\") (literal \"/dev/null\") (literal \"/dev/urandom\") ",
                "(subpath \"{dir}\"))\n",
                "(allow file-read-metadata (literal \"/usr\") (literal \"/System\") ",
                "(literal \"/Library\") (literal \"/dev\"){ancestors})\n",
                "(allow sysctl-read)\n",
                "(deny network*)\n",
                "(deny file-write*)\n"
            ),
            exe = exe,
            dir = dir,
            ancestors = ancestors,
        ))
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    fn isolated_command(_: &Path, _: &Path) -> Result<Command, String> {
        Err(ISOLATION_HINT.into())
    }

    #[cfg(target_os = "macos")]
    fn descriptor_ceiling() -> io::Result<libc::c_int> {
        let mut ceiling: libc::c_int = 0;
        let mut size = std::mem::size_of_val(&ceiling);
        // SAFETY: The sysctl reads one integer into a correctly sized buffer.
        let result = unsafe {
            libc::sysctlbyname(
                c"kern.maxfilesperproc".as_ptr(),
                (&mut ceiling as *mut libc::c_int).cast(),
                &mut size,
                std::ptr::null_mut(),
                0,
            )
        };
        if result == -1 {
            return Err(io::Error::last_os_error());
        }
        Ok(ceiling)
    }

    pub(super) fn spawn(exe: &Path, isolated: bool) -> Result<Child, String> {
        if !exe.is_absolute() {
            return Err("Invalid native app path (expected an absolute path)".into());
        }
        let resolved;
        let (exe, dir) = if isolated {
            // Seatbelt matches resolved paths. Both backends expose the package
            // directory to the guest, so never accept the filesystem root.
            resolved = exe
                .canonicalize()
                .map_err(|_| "Could not resolve native app path")?;
            let dir = resolved
                .parent()
                .filter(|dir| dir.parent().is_some())
                .ok_or("Isolated native apps require a dedicated plugin directory")?;
            (resolved.as_path(), dir)
        } else {
            (exe, exe.parent().ok_or("Invalid native app path")?)
        };
        let startup_hint = isolated.then_some(ISOLATION_HINT);
        let mut cmd = if isolated {
            isolated_command(exe, dir)?
        } else {
            super::super::native::command(exe)
        };
        cmd.current_dir(dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);

        #[cfg(target_os = "linux")]
        let parent = std::process::id() as libc::pid_t;
        #[cfg(target_os = "macos")]
        let fd_ceiling = if isolated {
            descriptor_ceiling().map_err(|error| format!("{ISOLATION_HINT}: {error}"))?
        } else {
            3
        };
        // SAFETY: The hook uses only syscalls and allocation-free errors.
        unsafe {
            cmd.pre_exec(move || {
                // The launcher and guest start in a fresh process group and
                // session, without a controlling terminal.
                if libc::setsid() == -1 {
                    return Err(io::Error::last_os_error());
                }
                let core = libc::rlimit {
                    rlim_cur: 0,
                    rlim_max: 0,
                };
                if libc::setrlimit(libc::RLIMIT_CORE, &core) == -1 {
                    return Err(io::Error::last_os_error());
                }
                #[cfg(target_os = "linux")]
                {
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
                    // Keep Rust's exec-error pipe working until exec, but do
                    // not pass arbitrary inherited handles to the sandbox.
                    if isolated
                        && libc::syscall(
                            libc::SYS_close_range,
                            3 as libc::c_uint,
                            libc::c_uint::MAX,
                            libc::CLOSE_RANGE_CLOEXEC,
                        ) == -1
                    {
                        return Err(io::Error::last_os_error());
                    }
                }
                #[cfg(target_os = "macos")]
                for fd in 3..fd_ceiling {
                    if libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) == -1 {
                        let error = io::Error::last_os_error();
                        if error.raw_os_error() != Some(libc::EBADF) {
                            return Err(error);
                        }
                    }
                }
                Ok(())
            });
        }
        let mut process = cmd.spawn().map_err(|error| {
            format!(
                "{}: {error}",
                startup_hint.unwrap_or("Could not launch native app")
            )
        })?;
        let input = process.stdin.take().ok_or("Missing app input")?;
        let output = BufReader::new(process.stdout.take().ok_or("Missing app output")?);
        Ok(Child {
            process,
            input,
            output,
            stopped: false,
            startup_hint,
        })
    }

    impl Drop for Child {
        fn drop(&mut self) {
            self.stop();
        }
    }

    impl Child {
        pub(super) async fn exchange(&mut self, request: Vec<u8>) -> Result<View, String> {
            if self.stopped {
                return Err("Native app exited".into());
            }
            self.input
                .write_all(&request)
                .await
                .map_err(|_| self.startup_hint.unwrap_or("Could not write app event"))?;
            self.input
                .flush()
                .await
                .map_err(|_| self.startup_hint.unwrap_or("Could not flush app event"))?;
            let mut reply = Vec::new();
            (&mut self.output)
                .take((FRAME + 1) as u64)
                .read_until(b'\n', &mut reply)
                .await
                .map_err(|_| {
                    self.startup_hint
                        .unwrap_or("Could not read native app reply")
                })?;
            if reply.is_empty()
                && let Some(hint) = self.startup_hint
            {
                return Err(hint.into());
            }
            let view = decode_reply(reply)?;
            self.startup_hint = None;
            Ok(view)
        }

        pub(super) fn stop(&mut self) {
            if !self.stopped {
                self.stopped = true;
                if let Some(pid) = self.process.id() {
                    // SAFETY: setsid made the child group leader, and waitid
                    // below never reaps it, so its PID cannot have been reused.
                    unsafe { libc::kill(-(pid as libc::pid_t), libc::SIGKILL) };
                }
                let _ = self.process.start_kill();
            }
        }

        pub(super) fn exited(&self) -> bool {
            if self.stopped {
                return true;
            }
            let Some(pid) = self.process.id() else {
                return true;
            };
            // SAFETY: siginfo is writable and zeroed for WNOHANG. WNOWAIT
            // observes a dead leader without reaping it ahead of group cleanup.
            unsafe {
                let mut info: libc::siginfo_t = std::mem::zeroed();
                let status = libc::waitid(
                    libc::P_PID,
                    pid as libc::id_t,
                    &mut info,
                    libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
                );
                if status == -1 {
                    return io::Error::last_os_error().kind() != io::ErrorKind::Interrupted;
                }
                info.si_signo != 0
            }
        }
    }

    #[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
    mod tests {
        use super::*;

        #[tokio::test]
        async fn kills_group_after_leader_exits() {
            let mut child = spawn(Path::new("/bin/sh"), false).unwrap();
            // The background process inherits stdout, so it holds the pipe
            // open after the shell exits unless group cleanup reaches it.
            child
                .input
                .write_all(b"/bin/sleep 60 &\nexit\n")
                .await
                .unwrap();
            tokio::time::timeout(DEADLINE, async {
                while !child.exited() {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .expect("shell did not exit");
            child.stop();
            tokio::time::timeout(DEADLINE, child.output.read_to_end(&mut Vec::new()))
                .await
                .expect("descendant still holds the app pipe")
                .unwrap();
        }

        #[cfg(target_os = "macos")]
        #[test]
        fn seatbelt_denies_forks_network_and_writes() {
            let dir = Path::new("/Applications/iarsee.app/Contents/Resources/plugins/poll");
            let profile = seatbelt_profile(&dir.join("poll"), dir).unwrap();
            for rule in [
                "(deny default)",
                "(deny process-fork)",
                "(deny network*)",
                "(deny file-write*)",
            ] {
                assert!(profile.contains(rule));
            }
            assert!(seatbelt_profile(&dir.join("bad\"path"), dir).is_err());
        }
    }
}

#[cfg(windows)]
mod platform {
    use super::*;
    use sha2::{Digest, Sha256};
    use std::{
        ffi::{OsStr, c_void},
        fs::File,
        io::{BufRead as _, BufReader, Read as _, Write as _},
        mem::{size_of, size_of_val},
        os::windows::{
            ffi::OsStrExt as _,
            io::{AsRawHandle as _, FromRawHandle as _, OwnedHandle},
        },
        ptr::{null, null_mut},
        thread,
    };
    use tokio::sync::{mpsc, oneshot};
    use windows_sys::Win32::{
        Foundation::{
            HANDLE, HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE, LocalFree, SetHandleInformation,
            WAIT_TIMEOUT,
        },
        NetworkManagement::WindowsFirewall::NetworkIsolationGetAppContainerConfig,
        Security::{
            Authorization::ConvertSidToStringSidW,
            FreeSid, GetTokenInformation,
            Isolation::{
                CreateAppContainerProfile, DeriveAppContainerSidFromAppContainerName,
                GetAppContainerFolderPath,
            },
            PSID, SECURITY_ATTRIBUTES, SECURITY_CAPABILITIES, SID_AND_ATTRIBUTES,
            TOKEN_APPCONTAINER_INFORMATION, TOKEN_QUERY, TokenAppContainerSid,
        },
        Storage::FileSystem::{
            CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_GENERIC_WRITE, FILE_SHARE_READ,
            FILE_SHARE_WRITE, OPEN_EXISTING,
        },
        System::{
            Com::CoTaskMemFree,
            JobObjects::{
                CreateJobObjectW, JOB_OBJECT_CPU_RATE_CONTROL_ENABLE,
                JOB_OBJECT_CPU_RATE_CONTROL_HARD_CAP, JOB_OBJECT_LIMIT_ACTIVE_PROCESS,
                JOB_OBJECT_LIMIT_JOB_MEMORY, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
                JOBOBJECT_CPU_RATE_CONTROL_INFORMATION, JOBOBJECT_CPU_RATE_CONTROL_INFORMATION_0,
                JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectCpuRateControlInformation,
                JobObjectExtendedLimitInformation, SetInformationJobObject,
            },
            Memory::{GetProcessHeap, HeapFree},
            Pipes::CreatePipe,
            SystemInformation::GetWindowsDirectoryW,
            Threading::{
                CREATE_NO_WINDOW, CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, CreateProcessW,
                DETACHED_PROCESS, DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT,
                InitializeProcThreadAttributeList, LPPROC_THREAD_ATTRIBUTE_LIST, OpenProcessToken,
                PROC_THREAD_ATTRIBUTE_CHILD_PROCESS_POLICY, PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
                PROC_THREAD_ATTRIBUTE_JOB_LIST, PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES,
                PROCESS_INFORMATION, ResumeThread, STARTF_USESTDHANDLES, STARTUPINFOEXW,
                UpdateProcThreadAttribute, WaitForSingleObject,
            },
        },
    };

    // UpdateProcThreadAttribute's documented DWORD policy value, not exposed
    // by windows-sys 0.61.2.
    const PROCESS_CREATION_CHILD_PROCESS_RESTRICTED: u32 = 1;
    const PROFILE_ALREADY_EXISTS: i32 = 0x800700b7u32 as i32;

    struct Request {
        bytes: Vec<u8>,
        reply: oneshot::Sender<Result<View, String>>,
    }

    pub(super) struct Child {
        // The pipe worker cannot keep the job alive, even while blocked in I/O.
        job: Option<OwnedHandle>,
        process: OwnedHandle,
        requests: mpsc::Sender<Request>,
    }

    impl Child {
        pub(super) async fn exchange(&mut self, bytes: Vec<u8>) -> Result<View, String> {
            if self.exited() {
                return Err("Native app exited".into());
            }
            let (reply, result) = oneshot::channel();
            self.requests
                .try_send(Request { bytes, reply })
                .map_err(|_| "Native app I/O worker exited or is busy")?;
            result.await.map_err(|_| "Native app I/O worker exited")?
        }

        pub(super) fn stop(&mut self) {
            // KILL_ON_JOB_CLOSE also covers descendants that still hold the pipes.
            drop(self.job.take());
        }

        pub(super) fn exited(&self) -> bool {
            self.job.is_none()
                || unsafe { WaitForSingleObject(raw(&self.process), 0) } != WAIT_TIMEOUT
        }
    }

    fn raw(handle: &OwnedHandle) -> HANDLE {
        handle.as_raw_handle()
    }

    fn error(action: &str) -> String {
        format!("{action}: {}", io::Error::last_os_error())
    }

    fn owned(handle: HANDLE, action: &str) -> Result<OwnedHandle, String> {
        if handle.is_null() || handle == INVALID_HANDLE_VALUE {
            return Err(error(action));
        }
        // SAFETY: callers pass a newly created Win32 handle whose ownership transfers here.
        Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
    }

    fn job(isolated: bool) -> Result<OwnedHandle, String> {
        let job = owned(
            unsafe { CreateJobObjectW(null(), null()) },
            "Could not create native app job",
        )?;
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
            | JOB_OBJECT_LIMIT_ACTIVE_PROCESS
            | JOB_OBJECT_LIMIT_JOB_MEMORY;
        limits.BasicLimitInformation.ActiveProcessLimit = if isolated { 1 } else { 8 };
        limits.JobMemoryLimit = if isolated { 256 } else { 512 } * 1024 * 1024;
        let cpu = JOBOBJECT_CPU_RATE_CONTROL_INFORMATION {
            ControlFlags: JOB_OBJECT_CPU_RATE_CONTROL_ENABLE | JOB_OBJECT_CPU_RATE_CONTROL_HARD_CAP,
            Anonymous: JOBOBJECT_CPU_RATE_CONTROL_INFORMATION_0 {
                CpuRate: if isolated { 2_000 } else { 5_000 },
            },
        };
        if unsafe {
            SetInformationJobObject(
                raw(&job),
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                size_of_val(&limits) as u32,
            )
        } == 0
        {
            return Err(error("Could not set native app job limits"));
        }
        if unsafe {
            SetInformationJobObject(
                raw(&job),
                JobObjectCpuRateControlInformation,
                (&raw const cpu).cast(),
                size_of_val(&cpu) as u32,
            )
        } == 0
        {
            return Err(error("Could not set native app CPU limit"));
        }
        Ok(job)
    }

    fn pipe() -> Result<(OwnedHandle, OwnedHandle), String> {
        let (mut read, mut write) = (null_mut(), null_mut());
        if unsafe { CreatePipe(&mut read, &mut write, null(), 0) } == 0 {
            return Err(error("Could not create native app pipe"));
        }
        Ok((
            owned(read, "Missing pipe reader")?,
            owned(write, "Missing pipe writer")?,
        ))
    }

    fn serve(mut input: File, output: File, mut requests: mpsc::Receiver<Request>) {
        let mut output = BufReader::new(output);
        while let Some(Request { bytes, reply }) = requests.blocking_recv() {
            let result = (|| {
                input
                    .write_all(&bytes)
                    .map_err(|_| "Could not write app event")?;
                // These are synchronous Win32 pipes; WriteFile already submits all bytes.
                // FlushFileBuffers would block until the guest reads every byte.
                let mut frame = Vec::new();
                (&mut output)
                    .take((FRAME + 1) as u64)
                    .read_until(b'\n', &mut frame)
                    .map_err(|_| "Could not read native app reply")?;
                decode_reply(frame)
            })();
            let failed = result.is_err();
            if reply.send(result).is_err() || failed {
                break;
            }
        }
    }

    // Each value passed to UpdateProcThreadAttribute must outlive deletion of
    // its list. The borrowed values also tie the list to the SID's lifetime.
    struct Attributes<'a> {
        storage: Vec<usize>,
        _values: std::marker::PhantomData<&'a ()>,
    }

    impl<'a> Attributes<'a> {
        fn new(count: u32) -> Result<Self, String> {
            let mut bytes = 0;
            // The first call fails with the required allocation size.
            unsafe { InitializeProcThreadAttributeList(null_mut(), count, 0, &mut bytes) };
            if bytes == 0 {
                return Err(error("Could not size native app launch attributes"));
            }
            let mut storage = vec![0usize; bytes.div_ceil(size_of::<usize>())];
            if unsafe {
                InitializeProcThreadAttributeList(storage.as_mut_ptr().cast(), count, 0, &mut bytes)
            } == 0
            {
                return Err(error("Could not initialize native app launch attributes"));
            }
            Ok(Self {
                storage,
                _values: std::marker::PhantomData,
            })
        }

        fn ptr(&mut self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
            self.storage.as_mut_ptr().cast()
        }

        fn add<T>(&mut self, attribute: u32, value: &'a T) -> Result<(), String> {
            if unsafe {
                UpdateProcThreadAttribute(
                    self.ptr(),
                    0,
                    attribute as usize,
                    (value as *const T).cast(),
                    size_of_val(value),
                    null_mut(),
                    null_mut(),
                )
            } == 0
            {
                return Err(error("Could not set native app launch attribute"));
            }
            Ok(())
        }
    }

    impl Drop for Attributes<'_> {
        fn drop(&mut self) {
            unsafe { DeleteProcThreadAttributeList(self.ptr()) };
        }
    }

    struct AppSid(PSID);

    impl AppSid {
        fn register(name: &[u16]) -> Result<(Self, bool), String> {
            let mut sid = null_mut();
            let display: Vec<_> = "iarsee native app\0".encode_utf16().collect();
            let mut status = unsafe {
                CreateAppContainerProfile(
                    name.as_ptr(),
                    display.as_ptr(),
                    display.as_ptr(),
                    null(),
                    0,
                    &mut sid,
                )
            };
            let created = status == 0;
            if status == PROFILE_ALREADY_EXISTS {
                status =
                    unsafe { DeriveAppContainerSidFromAppContainerName(name.as_ptr(), &mut sid) };
            }
            if status < 0 || sid.is_null() {
                return Err(format!(
                    "Could not register native AppContainer profile (HRESULT {status:#010x})"
                ));
            }
            Ok((Self(sid), created))
        }

        fn sid_string(&self) -> Result<Vec<u16>, String> {
            let mut text = null_mut();
            if unsafe { ConvertSidToStringSidW(self.0, &mut text) } == 0 {
                return Err(error("Could not format native AppContainer SID"));
            }
            // SAFETY: conversion returned an allocated, NUL-terminated SID string.
            let result = unsafe { copy_wide(text) };
            unsafe { LocalFree(text.cast()) };
            Ok(result)
        }

        fn reject_loopback_exemption(&self) -> Result<(), String> {
            let mut count = 0;
            let mut entries: *mut SID_AND_ATTRIBUTES = null_mut();
            let status = unsafe { NetworkIsolationGetAppContainerConfig(&mut count, &mut entries) };
            if status != 0 {
                return Err(format!(
                    "Could not check native AppContainer loopback policy (Windows error {status})"
                ));
            }
            if entries.is_null() {
                return if count == 0 {
                    Ok(())
                } else {
                    Err("Missing native AppContainer loopback policy".into())
                };
            }
            // The networking API allocates the array and each SID on the process heap.
            let mut exempt = false;
            unsafe {
                let heap = GetProcessHeap();
                for entry in std::slice::from_raw_parts(entries, count as usize) {
                    if !entry.Sid.is_null() {
                        exempt |= windows_sys::Win32::Security::EqualSid(entry.Sid, self.0) != 0;
                        HeapFree(heap, 0, entry.Sid);
                    }
                }
                HeapFree(heap, 0, entries.cast());
            }
            if exempt {
                return Err("Native AppContainer has a Windows loopback exemption".into());
            }
            Ok(())
        }

        fn verify_token(&self, process: &OwnedHandle) -> Result<(), String> {
            let mut token = null_mut();
            if unsafe { OpenProcessToken(raw(process), TOKEN_QUERY, &mut token) } == 0 {
                return Err(error("Could not open native AppContainer token"));
            }
            let token = owned(token, "Missing native AppContainer token")?;
            let mut bytes = 0;
            unsafe {
                GetTokenInformation(raw(&token), TokenAppContainerSid, null_mut(), 0, &mut bytes)
            };
            if bytes < size_of::<TOKEN_APPCONTAINER_INFORMATION>() as u32 {
                return Err(error("Could not size native AppContainer token SID"));
            }
            let mut info = vec![0usize; (bytes as usize).div_ceil(size_of::<usize>())];
            if unsafe {
                GetTokenInformation(
                    raw(&token),
                    TokenAppContainerSid,
                    info.as_mut_ptr().cast(),
                    bytes,
                    &mut bytes,
                )
            } == 0
            {
                return Err(error("Could not read native AppContainer token SID"));
            }
            // SAFETY: the aligned output buffer holds the queried structure and its SID.
            let sid = unsafe {
                (*info.as_ptr().cast::<TOKEN_APPCONTAINER_INFORMATION>()).TokenAppContainer
            };
            if sid.is_null() || unsafe { windows_sys::Win32::Security::EqualSid(sid, self.0) } == 0
            {
                return Err("Native app did not receive its requested AppContainer token".into());
            }
            Ok(())
        }
    }

    impl Drop for AppSid {
        fn drop(&mut self) {
            unsafe { FreeSid(self.0) };
        }
    }

    fn profile_name(path: &[u16]) -> Vec<u16> {
        let mut hash = Sha256::new();
        for unit in path {
            hash.update(unit.to_le_bytes());
        }
        let hex = format!("{:x}", hash.finalize());
        format!("iarsee.native.{}\0", &hex[..40])
            .encode_utf16()
            .collect()
    }

    fn wide(value: &OsStr) -> Result<Vec<u16>, String> {
        let mut value: Vec<u16> = value.encode_wide().collect();
        if value.contains(&0) {
            return Err("Native app path contains a NUL".into());
        }
        value.push(0);
        Ok(value)
    }

    // SAFETY: caller passes a live, NUL-terminated Win32 UTF-16 string.
    unsafe fn copy_wide(text: *const u16) -> Vec<u16> {
        let len = (0..).take_while(|&n| unsafe { *text.add(n) } != 0).count();
        unsafe { std::slice::from_raw_parts(text, len + 1) }.to_vec()
    }

    fn environment(sid: Option<&[u16]>) -> Result<Vec<u16>, String> {
        let mut root = vec![0u16; 32_768];
        let len = unsafe { GetWindowsDirectoryW(root.as_mut_ptr(), root.len() as u32) } as usize;
        if len == 0 || len >= root.len() {
            return Err(error("Could not find the Windows directory"));
        }
        let mut env = Vec::new();
        if let Some(sid) = sid {
            let mut path = null_mut();
            let status = unsafe { GetAppContainerFolderPath(sid.as_ptr(), &mut path) };
            if status < 0 || path.is_null() {
                return Err(format!(
                    "Could not locate native AppContainer profile (HRESULT {status:#010x})"
                ));
            }
            env.extend("LOCALAPPDATA=".encode_utf16());
            env.extend(unsafe { copy_wide(path) });
            unsafe { CoTaskMemFree(path.cast()) };
        }
        for key in ["SystemRoot=", "WINDIR="] {
            env.extend(key.encode_utf16());
            env.extend_from_slice(&root[..len]);
            env.push(0);
        }
        env.push(0);
        Ok(env)
    }

    pub(super) fn spawn(exe: &Path, isolated: bool) -> Result<Child, String> {
        let (child, main_thread) = create_suspended(exe, isolated)?;
        if unsafe { ResumeThread(raw(&main_thread)) } != 1 {
            return Err(error("Could not resume native app"));
        }
        Ok(child)
    }

    fn create_suspended(exe: &Path, isolated: bool) -> Result<(Child, OwnedHandle), String> {
        if !exe.is_absolute() {
            return Err("Invalid native app path (expected an absolute path)".into());
        }
        let cwd = wide(exe.parent().ok_or("Invalid native app path")?.as_os_str())?;
        let exe = wide(exe.as_os_str())?;
        // CreateProcess gets the explicit image path separately; argv[0] is quoted.
        let quote = u16::from(b'"');
        let mut command = vec![quote];
        command.extend_from_slice(&exe[..exe.len() - 1]);
        command.extend_from_slice(&[quote, 0]);
        let sid = isolated
            .then(|| AppSid::register(&profile_name(&exe)).map(|(sid, _)| sid))
            .transpose()?;
        if let Some(sid) = &sid {
            sid.reject_loopback_exemption()?;
        }
        let sid_string = sid.as_ref().map(AppSid::sid_string).transpose()?;
        let env = environment(sid_string.as_deref())?;
        let caps = sid.as_ref().map(|sid| SECURITY_CAPABILITIES {
            AppContainerSid: sid.0,
            ..Default::default()
        });
        let job = job(isolated)?;
        let jobs = [raw(&job)];
        let (guest_in, input) = pipe()?;
        let (output, guest_out) = pipe()?;
        let nul = wide(OsStr::new(r"\\.\NUL"))?;
        let guest_err = owned(
            unsafe {
                CreateFileW(
                    nul.as_ptr(),
                    FILE_GENERIC_WRITE,
                    FILE_SHARE_READ | FILE_SHARE_WRITE,
                    null::<SECURITY_ATTRIBUTES>(),
                    OPEN_EXISTING,
                    FILE_ATTRIBUTE_NORMAL,
                    null_mut(),
                )
            },
            "Could not open NUL for native app stderr",
        )?;
        let handles = [raw(&guest_in), raw(&guest_out), raw(&guest_err)];
        let child_policy = PROCESS_CREATION_CHILD_PROCESS_RESTRICTED;
        let mut attrs = Attributes::new(if isolated { 4 } else { 2 })?;
        attrs.add(PROC_THREAD_ATTRIBUTE_HANDLE_LIST, &handles)?;
        // Atomic job assignment also protects against host failure while the guest is suspended.
        attrs.add(PROC_THREAD_ATTRIBUTE_JOB_LIST, &jobs)?;
        if let Some(caps) = &caps {
            attrs.add(PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES, caps)?;
            attrs.add(PROC_THREAD_ATTRIBUTE_CHILD_PROCESS_POLICY, &child_policy)?;
        }
        let startup = STARTUPINFOEXW {
            StartupInfo: windows_sys::Win32::System::Threading::STARTUPINFOW {
                cb: size_of::<STARTUPINFOEXW>() as u32,
                dwFlags: STARTF_USESTDHANDLES,
                hStdInput: handles[0],
                hStdOutput: handles[1],
                hStdError: handles[2],
                ..Default::default()
            },
            lpAttributeList: attrs.ptr(),
        };
        let (requests, receiver) = mpsc::channel(1);
        thread::Builder::new()
            .name("iarsee-native-io".into())
            .spawn(move || serve(input.into(), output.into(), receiver))
            .map_err(|_| "Could not start native app I/O worker")?;
        for handle in handles {
            if unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) }
                == 0
            {
                return Err(error("Could not make native app stdio inheritable"));
            }
        }
        let mut info = PROCESS_INFORMATION::default();
        // A hidden console can still need a console host. The isolated guest
        // has a one-process job and only uses its inherited stdio handles.
        let console = if isolated {
            DETACHED_PROCESS
        } else {
            CREATE_NO_WINDOW
        };
        if unsafe {
            CreateProcessW(
                exe.as_ptr(),
                command.as_mut_ptr(),
                null(),
                null(),
                1,
                CREATE_SUSPENDED
                    | console
                    | CREATE_UNICODE_ENVIRONMENT
                    | EXTENDED_STARTUPINFO_PRESENT,
                env.as_ptr().cast::<c_void>(),
                cwd.as_ptr(),
                &startup.StartupInfo,
                &mut info,
            )
        } == 0
        {
            let failure = error("Could not launch native app");
            return Err(match sid_string.as_ref() {
                Some(account) => {
                    let account = String::from_utf16_lossy(&account[..account.len() - 1]);
                    format!("{failure}. Check read/execute ACLs for AppContainer {account}.")
                }
                None => failure,
            });
        }
        drop((guest_in, guest_out, guest_err));
        let process = owned(info.hProcess, "Missing native app process handle")?;
        let main_thread = owned(info.hThread, "Missing native app thread handle")?;
        if let Some(sid) = &sid {
            sid.verify_token(&process)?;
        }
        Ok((
            Child {
                job: Some(job),
                process,
                requests,
            },
            main_thread,
        ))
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use windows_sys::Win32::{
            Foundation::WAIT_OBJECT_0,
            Security::Isolation::DeleteAppContainerProfile,
            System::{
                JobObjects::IsProcessInJob,
                Threading::{
                    GetExitCodeProcess, PROC_THREAD_ATTRIBUTE_PARENT_PROCESS, TerminateProcess,
                },
            },
        };

        #[tokio::test]
        async fn abandoning_an_inflight_call_kills_the_process_tree() {
            let exe = Path::new(&std::env::var_os("SystemRoot").unwrap())
                .join("System32")
                .join("cmd.exe");
            let (child, _suspended) = create_suspended(&exe, false).unwrap();
            let handle = child.process.try_clone().unwrap();
            let descendant = suspended_descendant(&exe, &child);
            let mut process = Process(child);
            assert!(
                tokio::time::timeout(Duration::from_millis(75), process.call(&Event::Open))
                    .await
                    .is_err()
            );
            assert!(process.exited());
            for process in [handle, descendant] {
                assert_eq!(
                    unsafe { WaitForSingleObject(raw(&process), 1000) },
                    WAIT_OBJECT_0
                );
            }
        }

        fn suspended_descendant(exe: &Path, parent: &Child) -> OwnedHandle {
            // Using the guest as the Win32 parent lets the test exercise real
            // job inheritance while keeping both processes suspended.
            let exe = wide(exe.as_os_str()).unwrap();
            let parent_handle = raw(&parent.process);
            let mut attrs = Attributes::new(1).unwrap();
            attrs
                .add(PROC_THREAD_ATTRIBUTE_PARENT_PROCESS, &parent_handle)
                .unwrap();
            let mut startup = STARTUPINFOEXW::default();
            startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
            startup.lpAttributeList = attrs.ptr();
            let mut info = PROCESS_INFORMATION::default();
            let env = environment(None).unwrap();
            assert_ne!(
                unsafe {
                    CreateProcessW(
                        exe.as_ptr(),
                        null_mut(),
                        null(),
                        null(),
                        0,
                        CREATE_SUSPENDED
                            | CREATE_NO_WINDOW
                            | CREATE_UNICODE_ENVIRONMENT
                            | EXTENDED_STARTUPINFO_PRESENT,
                        env.as_ptr().cast(),
                        null(),
                        &startup.StartupInfo,
                        &mut info,
                    )
                },
                0,
                "{}",
                error("Could not create test descendant")
            );
            let process = owned(info.hProcess, "Missing test descendant").unwrap();
            let _thread = owned(info.hThread, "Missing test descendant thread").unwrap();
            let mut in_job = 0;
            if unsafe {
                IsProcessInJob(
                    raw(&process),
                    raw(parent.job.as_ref().unwrap()),
                    &mut in_job,
                )
            } == 0
                || in_job == 0
            {
                // Don't leave a suspended test process if job inheritance failed.
                unsafe { TerminateProcess(raw(&process), 1) };
                panic!("Test descendant did not inherit the native app job");
            }
            process
        }

        struct TestProfile(Option<Vec<u16>>);

        impl Drop for TestProfile {
            fn drop(&mut self) {
                if let Some(name) = &self.0 {
                    unsafe { DeleteAppContainerProfile(name.as_ptr()) };
                }
            }
        }

        #[tokio::test]
        #[ignore = "build the SDK poll and spark Windows examples first"]
        async fn portable_examples_run_in_appcontainer_and_stop_on_drop() {
            let directory = std::env::var_os("IARSEE_NATIVE_TEST_DIR")
                .map(std::path::PathBuf::from)
                .unwrap_or_else(|| "target/sdk/release/examples".into());
            for name in ["poll.exe", "spark.exe"] {
                let exe = std::path::absolute(directory.join(name)).unwrap();
                let profile = profile_name(&wide(exe.as_os_str()).unwrap());
                let (sid, created) = AppSid::register(&profile).unwrap();
                let _cleanup = TestProfile(created.then_some(profile));
                // Match production: holding the reviewed executable open must
                // work with AppContainer process creation.
                let fingerprint = crate::plugins::native::fingerprint(&exe).unwrap();
                let _verified =
                    crate::plugins::native::verified_file(&exe, Some(&fingerprint)).unwrap();
                let mut process = crate::plugins::launcher::spawn(&exe, true).unwrap();
                let handle = process.0.process.try_clone().unwrap();
                let view = process.call(&Event::Open).await.unwrap_or_else(|error| {
                    let mut exit = 0;
                    unsafe { GetExitCodeProcess(raw(&handle), &mut exit) };
                    let mut account = sid.sid_string().unwrap();
                    account.pop();
                    panic!(
                        "{name}: {error} (exit {exit:#010x}, AppContainer {})",
                        String::from_utf16_lossy(&account)
                    );
                });
                assert!(!view.lines.is_empty());
                assert!(!process.exited());
                drop(process);
                assert_eq!(
                    unsafe { WaitForSingleObject(raw(&handle), 1000) },
                    WAIT_OBJECT_0
                );
            }
        }
    }
}
