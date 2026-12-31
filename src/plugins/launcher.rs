//! Windows native apps run in a kill-on-close job. Isolated apps additionally
//! use a capability-free AppContainer with no child processes.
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
/// across this call to keep the approved image unchanged during launch.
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

#[cfg(target_os = "macos")]
mod platform {
    use super::*;
    use std::{process::Stdio, sync::Mutex};
    use tokio::{
        io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader},
        process::{ChildStdin, ChildStdout},
    };

    const SANDBOX_EXEC: &str = "/usr/bin/sandbox-exec";

    pub(super) struct Child {
        process: Mutex<tokio::process::Child>,
        pgid: i32,
        input: ChildStdin,
        output: BufReader<ChildStdout>,
        stopped: bool,
    }

    impl Drop for Child {
        fn drop(&mut self) {
            self.kill_group();
        }
    }

    fn kill_pgid(pgid: i32) {
        if pgid > 0 {
            unsafe extern "C" {
                fn kill(pid: i32, sig: i32) -> i32;
            }
            const SIGKILL: i32 = 9;
            unsafe {
                kill(-pgid, SIGKILL);
            }
        }
    }

    fn seatbelt_escape(value: &str) -> Result<String, String> {
        if value.contains('\0')
            || value.contains('"')
            || value.contains('\\')
            || value.contains('\n')
        {
            return Err("Unsafe path characters for macOS sandbox profile".into());
        }
        Ok(value.to_owned())
    }

    fn seatbelt_profile(exe: &Path) -> Result<String, String> {
        let exe_str = seatbelt_escape(exe.to_str().ok_or("Non-UTF-8 native app path")?)?;
        let dir_str = seatbelt_escape(
            exe.parent()
                .and_then(Path::to_str)
                .ok_or("Invalid native app directory")?,
        )?;
        // Deny network, file writes, and arbitrary process execution by default.
        Ok(format!(
            concat!(
                "(version 1)",
                "(deny default)",
                "(allow process-exec (literal \"{exe}\"))",
                "(allow file-read* (subpath \"/usr/lib\") (subpath \"/System/Library\") ",
                "(subpath \"/Library/Apple\") (literal \"/dev/null\") (literal \"/dev/urandom\") ",
                "(subpath \"{dir}\"))",
                "(allow file-read-metadata (literal \"/\") (literal \"/usr\") (literal \"/System\") ",
                "(literal \"/Library\") (literal \"/dev\"))",
                "(allow sysctl-read)",
                "(deny network*)",
                "(deny file-write*)"
            ),
            exe = exe_str,
            dir = dir_str,
        ))
    }

    fn apply_macos_limits() -> io::Result<()> {
        #[repr(C)]
        struct Rlimit {
            rlim_cur: u64,
            rlim_max: u64,
        }
        unsafe extern "C" {
            fn setpgid(pid: i32, pgid: i32) -> i32;
            fn setrlimit(resource: i32, rlp: *const Rlimit) -> i32;
        }
        const RLIMIT_CORE: i32 = 4;
        unsafe {
            if setpgid(0, 0) != 0 {
                return Err(io::Error::last_os_error());
            }
            let zero = Rlimit {
                rlim_cur: 0,
                rlim_max: 0,
            };
            let _ = setrlimit(RLIMIT_CORE, &zero);
        }
        Ok(())
    }

    pub(super) fn spawn(exe: &Path, isolated: bool) -> Result<Child, String> {
        if !exe.is_absolute() {
            return Err("Invalid native app path (expected an absolute path)".into());
        }
        let parent = exe.parent().ok_or("Invalid native app path")?;
        let mut cmd = if isolated {
            if !Path::new(SANDBOX_EXEC).is_file() {
                return Err("macOS sandbox-exec is unavailable; refusing unisolated launch".into());
            }
            let profile = seatbelt_profile(exe)?;
            let mut c = super::super::native::command(Path::new(SANDBOX_EXEC));
            c.arg("-p").arg(profile).arg(exe);
            c
        } else {
            super::super::native::command(exe)
        };
        cmd.current_dir(parent)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        unsafe {
            cmd.pre_exec(apply_macos_limits);
        }
        let mut process = cmd.spawn().map_err(|_| {
            if isolated {
                "Could not launch isolated native app under macOS sandbox-exec"
            } else {
                "Could not launch native app"
            }
        })?;
        let pgid = process.id().unwrap_or(0) as i32;
        let input = process.stdin.take().ok_or("Missing app input")?;
        let output = BufReader::new(process.stdout.take().ok_or("Missing app output")?);
        Ok(Child {
            process: Mutex::new(process),
            pgid,
            input,
            output,
            stopped: false,
        })
    }

    impl Child {
        fn kill_group(&mut self) {
            kill_pgid(self.pgid);
            self.pgid = 0;
        }

        pub(super) async fn exchange(&mut self, request: Vec<u8>) -> Result<View, String> {
            if self.stopped {
                return Err("Native app exited".into());
            }
            self.input
                .write_all(&request)
                .await
                .map_err(|_| "Could not write app event")?;
            self.input
                .flush()
                .await
                .map_err(|_| "Could not flush app event")?;
            let mut reply = Vec::new();
            (&mut self.output)
                .take((FRAME + 1) as u64)
                .read_until(b'\n', &mut reply)
                .await
                .map_err(|_| "Could not read native app reply")?;
            decode_reply(reply)
        }

        pub(super) fn stop(&mut self) {
            self.stopped = true;
            self.kill_group();
            let _ = self.process.get_mut().unwrap().start_kill();
        }

        pub(super) fn exited(&self) -> bool {
            self.stopped || !matches!(self.process.lock().unwrap().try_wait(), Ok(None))
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn seatbelt_profile_denies_network_and_writes_and_rejects_quotes() {
            let profile = seatbelt_profile(Path::new(
                "/Applications/iarsee.app/Contents/Resources/plugins/poll/poll",
            ))
            .unwrap();
            assert!(profile.contains("(deny default)"));
            assert!(profile.contains("(deny network*)"));
            assert!(profile.contains("(deny file-write*)"));
            assert!(profile.contains("(allow process-exec (literal \"/Applications/iarsee.app/Contents/Resources/plugins/poll/poll\"))"));
            assert!(seatbelt_profile(Path::new("/tmp/bad\"path/poll")).is_err());
        }
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
mod platform {
    use super::*;
    use std::{process::Stdio, sync::Mutex};
    use tokio::{
        io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader},
        process::{ChildStdin, ChildStdout},
    };

    pub(super) struct Child {
        process: Mutex<tokio::process::Child>,
        input: ChildStdin,
        output: BufReader<ChildStdout>,
        stopped: bool,
    }

    pub(super) fn spawn(exe: &Path, isolated: bool) -> Result<Child, String> {
        if isolated {
            return Err("Native AppContainer isolation requires Windows".into());
        }
        if !exe.is_absolute() {
            return Err("Invalid native app path (expected an absolute path)".into());
        }
        let mut process = super::super::native::command(exe)
            .current_dir(exe.parent().ok_or("Invalid native app path")?)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|_| "Could not launch native app")?;
        let input = process.stdin.take().ok_or("Missing app input")?;
        let output = BufReader::new(process.stdout.take().ok_or("Missing app output")?);
        Ok(Child {
            process: Mutex::new(process),
            input,
            output,
            stopped: false,
        })
    }

    impl Child {
        pub(super) async fn exchange(&mut self, request: Vec<u8>) -> Result<View, String> {
            if self.stopped {
                return Err("Native app exited".into());
            }
            self.input
                .write_all(&request)
                .await
                .map_err(|_| "Could not write app event")?;
            self.input
                .flush()
                .await
                .map_err(|_| "Could not flush app event")?;
            let mut reply = Vec::new();
            (&mut self.output)
                .take((FRAME + 1) as u64)
                .read_until(b'\n', &mut reply)
                .await
                .map_err(|_| "Could not read native app reply")?;
            decode_reply(reply)
        }

        pub(super) fn stop(&mut self) {
            self.stopped = true;
            let _ = self.process.get_mut().unwrap().start_kill();
        }

        pub(super) fn exited(&self) -> bool {
            self.stopped || !matches!(self.process.lock().unwrap().try_wait(), Ok(None))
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
