//! Only the isolated helper parses untrusted component bytes. It receives no
//! paths, compiled artifacts or runtime handles. One job per enabled guest.
use super::{Permission, Plugin, apps, engine, native, plain_notice};
use iarsee_sdk::View;
#[cfg(windows)]
use std::os::windows::io::{FromRawHandle, OwnedHandle};
use std::{
    io::{self, Read, Write},
    process::Stdio,
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::{Child, ChildStdin, ChildStdout},
    time::timeout,
};
#[cfg(windows)]
use windows_sys::Win32::System::JobObjects::*;

const ARG: &str = "--iarsee-wasm-worker";
const LIMIT: usize = 4 * 1024 * 1024;
const FRAME: usize = 32 * 1024;
type Result<T> = std::result::Result<T, String>;

pub(crate) fn maybe_run() -> bool {
    if std::env::args_os().nth(1).is_none_or(|arg| arg != ARG) {
        return false;
    }
    let _ = serve(io::stdin().lock(), io::stdout().lock());
    true
}

fn read(input: &mut impl Read, max: usize) -> io::Result<Vec<u8>> {
    let mut len = [0; 4];
    input.read_exact(&mut len)?;
    let n = u32::from_le_bytes(len) as usize;
    if n == 0 || n > max {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut bytes = vec![0; n];
    input.read_exact(&mut bytes)?;
    Ok(bytes)
}

fn reply(output: &mut impl Write, value: Result<View>) -> io::Result<()> {
    let bytes = serde_json::to_vec(&value)?;
    if bytes.len() > FRAME {
        return Err(io::ErrorKind::InvalidData.into());
    }
    output.write_all(&(bytes.len() as u32).to_le_bytes())?;
    output.write_all(&bytes)?;
    output.flush()
}

fn serve(mut input: impl Read, mut output: impl Write) -> io::Result<()> {
    let mut version = [0];
    input.read_exact(&mut version)?;
    let bytes = read(&mut input, LIMIT)?;
    let invalid = || io::Error::from(io::ErrorKind::InvalidData);
    match version[0] {
        3 => {
            let mut guest = apps::Wasm::from_bytes(&bytes).map_err(|_| invalid())?;
            reply(&mut output, Ok(View::new()))?;
            loop {
                let event = serde_json::from_slice(&read(&mut input, FRAME)?)?;
                reply(&mut output, guest.call(&event))?;
            }
        }
        v @ (1 | 2) => {
            let permission = (v == 1).then_some(Permission::DemoChannelChat);
            let mut guest = Plugin::load(&engine().map_err(|_| invalid())?, &bytes, permission)
                .map_err(|_| invalid())?;
            reply(&mut output, Ok(View::new()))?;
            loop {
                let data = read(&mut input, FRAME)?;
                let mut view = View::new();
                if v == 1 {
                    let (channel, nick, text, highlight): (String, String, String, bool) =
                        serde_json::from_slice(&data)?;
                    if let Some(notice) = guest
                        .message(&channel, &nick, &text, highlight)
                        .map_err(|_| invalid())?
                    {
                        view.lines.push(plain_notice(&notice));
                    }
                } else {
                    guest
                        .invoke(serde_json::from_slice(&data)?)
                        .map_err(|_| invalid())?;
                    view.lines.clone_from(&guest.panel);
                }
                reply(&mut output, Ok(view))?;
            }
        }
        _ => Err(invalid()),
    }
}

#[cfg(windows)]
type Containment = OwnedHandle;

#[cfg(windows)]
fn contain(child: &Child) -> io::Result<Containment> {
    // The trusted helper waits for a frame. No component data can reach it
    // until both limits and job membership have been successfully installed.
    unsafe {
        let handle = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        let job = OwnedHandle::from_raw_handle(handle);
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
            | JOB_OBJECT_LIMIT_ACTIVE_PROCESS
            | JOB_OBJECT_LIMIT_JOB_MEMORY;
        info.BasicLimitInformation.ActiveProcessLimit = 1;
        info.JobMemoryLimit = 512 * 1024 * 1024;
        if SetInformationJobObject(
            handle,
            JobObjectExtendedLimitInformation,
            (&info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            std::mem::size_of_val(&info) as u32,
        ) == 0
            || AssignProcessToJobObject(
                handle,
                child.raw_handle().ok_or(io::ErrorKind::BrokenPipe)?,
            ) == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(job)
    }
}

#[cfg(unix)]
struct ProcessGroup(i32);

#[cfg(unix)]
impl Drop for ProcessGroup {
    fn drop(&mut self) {
        if self.0 > 0 {
            unsafe extern "C" {
                fn kill(pid: i32, sig: i32) -> i32;
            }
            const SIGKILL: i32 = 9;
            unsafe {
                kill(-self.0, SIGKILL);
            }
        }
    }
}

#[cfg(unix)]
type Containment = ProcessGroup;

#[cfg(unix)]
fn apply_unix_limits() -> io::Result<()> {
    #[repr(C)]
    struct Rlimit {
        rlim_cur: u64,
        rlim_max: u64,
    }
    unsafe extern "C" {
        fn setpgid(pid: i32, pgid: i32) -> i32;
        fn setrlimit(resource: i32, rlp: *const Rlimit) -> i32;
    }
    #[cfg(target_os = "macos")]
    const RLIMIT_FSIZE: i32 = 1;
    #[cfg(target_os = "macos")]
    const RLIMIT_CORE: i32 = 4;
    #[cfg(target_os = "macos")]
    const RLIMIT_NOFILE: i32 = 8;
    #[cfg(not(target_os = "macos"))]
    const RLIMIT_FSIZE: i32 = 1;
    #[cfg(not(target_os = "macos"))]
    const RLIMIT_CORE: i32 = 4;
    #[cfg(not(target_os = "macos"))]
    const RLIMIT_NOFILE: i32 = 7;

    unsafe {
        if setpgid(0, 0) != 0 {
            return Err(io::Error::last_os_error());
        }
        for (res, limit) in [(RLIMIT_CORE, 0), (RLIMIT_FSIZE, 0), (RLIMIT_NOFILE, 64)] {
            let rl = Rlimit {
                rlim_cur: limit,
                rlim_max: limit,
            };
            let _ = setrlimit(res, &rl);
        }
    }
    Ok(())
}

#[cfg(unix)]
fn contain(child: &Child) -> io::Result<Containment> {
    let pid = child.id().ok_or(io::ErrorKind::BrokenPipe)? as i32;
    Ok(ProcessGroup(pid))
}

pub(super) struct Worker {
    _job: Containment,
    _child: Child,
    input: ChildStdin,
    output: ChildStdout,
    pub version: u8,
    pub panel: Vec<String>,
}

impl Worker {
    pub async fn start(bytes: &[u8], version: u8) -> Result<Self> {
        let err = "Could not isolate the Wasm worker";
        if bytes.is_empty() || bytes.len() > LIMIT {
            return Err("Invalid component size".into());
        }
        let mut cmd = native::command(&std::env::current_exe().map_err(|_| err)?);
        cmd.arg(ARG)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        #[cfg(windows)]
        cmd.creation_flags(0x08000000);
        #[cfg(unix)]
        unsafe {
            cmd.pre_exec(apply_unix_limits);
        }
        let mut child = cmd.spawn().map_err(|_| err)?;
        let job = contain(&child).map_err(|_| err)?;
        let mut worker = Self {
            _job: job,
            input: child.stdin.take().ok_or(err)?,
            output: child.stdout.take().ok_or(err)?,
            _child: child,
            version,
            panel: vec![],
        };
        timeout(Duration::from_secs(10), async {
            worker.input.write_u8(version).await?;
            worker.exchange(bytes).await
        })
        .await
        .map_err(|_| "Wasm compilation timed out")?
        .map_err(|_| "Invalid component, missing export or Wasm resource limit exceeded")??;
        Ok(worker)
    }

    async fn exchange(&mut self, data: &[u8]) -> io::Result<Result<View>> {
        self.input.write_u32_le(data.len() as u32).await?;
        self.input.write_all(data).await?;
        self.input.flush().await?;
        let n = self.output.read_u32_le().await? as usize;
        if n == 0 || n > FRAME {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut bytes = vec![0; n];
        self.output.read_exact(&mut bytes).await?;
        Ok(serde_json::from_slice(&bytes)?)
    }

    async fn call(&mut self, event: &impl serde::Serialize) -> Result<View> {
        let bytes = serde_json::to_vec(event).map_err(|_| "Cannot encode Wasm event")?;
        if bytes.len() > FRAME {
            return Err("Oversized Wasm event".into());
        }
        timeout(Duration::from_secs(3), self.exchange(&bytes))
            .await
            .map_err(|_| "Wasm reply timed out")?
            .map_err(|_| "Wasm worker stopped")?
    }
    #[cfg(not(test))]
    pub async fn event(&mut self, event: &iarsee_sdk::Event) -> Result<View> {
        self.call(event).await
    }
    pub async fn invoke(&mut self, input: String) -> Result<()> {
        if self.version == 2 {
            self.panel = self
                .call(&input)
                .await?
                .lines
                .iter()
                .take(6)
                .map(|s| plain_notice(s))
                .collect();
        }
        Ok(())
    }
    pub async fn message(
        &mut self,
        channel: &str,
        nick: &str,
        text: &str,
        highlight: bool,
    ) -> Result<Option<String>> {
        if self.version != 1 {
            return Ok(None);
        }
        Ok(self
            .call(&(channel, nick, text, highlight))
            .await?
            .lines
            .into_iter()
            .next())
    }
}
