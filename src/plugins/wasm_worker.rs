//! Only the isolated helper parses untrusted component bytes. It receives no
//! paths, compiled artifacts or runtime handles. One process per enabled guest.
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

#[cfg(unix)]
mod unix;

const ARG: &str = "--iarsee-wasm-worker";
const LIMIT: usize = 4 * 1024 * 1024;
const FRAME: usize = 32 * 1024;
type Result<T> = std::result::Result<T, String>;

pub(crate) fn maybe_run() -> bool {
    if std::env::args_os().nth(1).is_none_or(|arg| arg != ARG) {
        return false;
    }
    #[cfg(unix)]
    if unix::limit_worker().is_err() {
        return true;
    }
    let _ = serve(io::stdin().lock(), io::stdout().lock());
    true
}

#[cfg(unix)]
pub(super) fn configure_engine(config: &mut wasmtime::Config) {
    // Linux counts Wasmtime's copy-on-write memfd image against RLIMIT_FSIZE.
    // Initialize guest memory directly so workers can keep a zero file limit.
    #[cfg(target_os = "linux")]
    config.memory_init_cow(false);
    // Wasmtime's default 4 GiB reservation and 2 GiB growth reservation
    // cannot fit our address-space budget. Leave guard pages, fuel and
    // StoreLimits intact.
    config
        .memory_reservation(16 * 1024 * 1024)
        .memory_reservation_for_growth(16 * 1024 * 1024);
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
fn contain(child: &Child) -> io::Result<OwnedHandle> {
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

struct Process {
    #[cfg(windows)]
    _job: OwnedHandle,
    child: Child,
}

#[cfg(unix)]
impl Drop for Process {
    fn drop(&mut self) {
        unix::kill_group(&self.child);
    }
}

struct Transport {
    _process: Process,
    input: ChildStdin,
    output: ChildStdout,
}

pub(super) struct Worker {
    transport: Option<Transport>,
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
        #[cfg(windows)]
        cmd.creation_flags(0x08000000);
        #[cfg(unix)]
        unix::prepare(&mut cmd);
        let child = cmd
            .arg(ARG)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|_| err)?;
        let mut process = Process {
            #[cfg(windows)]
            _job: contain(&child).map_err(|_| err)?,
            child,
        };
        let mut transport = Transport {
            input: process.child.stdin.take().ok_or(err)?,
            output: process.child.stdout.take().ok_or(err)?,
            _process: process,
        };
        timeout(Duration::from_secs(10), async {
            transport.input.write_u8(version).await?;
            transport.exchange(bytes).await
        })
        .await
        .map_err(|_| "Wasm compilation timed out")?
        .map_err(|_| "Invalid component, missing export or Wasm resource limit exceeded")??;
        Ok(Self {
            transport: Some(transport),
            version,
            panel: vec![],
        })
    }

    async fn call(&mut self, event: &impl serde::Serialize) -> Result<View> {
        let bytes = serde_json::to_vec(event).map_err(|_| "Cannot encode Wasm event")?;
        if bytes.len() > FRAME {
            return Err("Oversized Wasm event".into());
        }
        // Dropping a call after any I/O may leave a partial frame. The call
        // owns the transport until a complete, valid reply is received.
        let mut transport = self.transport.take().ok_or("Wasm worker stopped")?;
        let result = timeout(Duration::from_secs(3), transport.exchange(&bytes))
            .await
            .map_err(|_| "Wasm reply timed out")?
            .map_err(|_| "Wasm worker stopped")?;
        self.transport = Some(transport);
        result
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

impl Transport {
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
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::future::ready;
    use tokio::process::Command;

    #[tokio::test]
    async fn cancelled_exchange_cannot_reuse_worker() {
        let mut cmd = Command::new("/bin/sleep");
        unix::prepare(&mut cmd);
        let mut process = Process {
            child: cmd
                .arg("30")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .kill_on_drop(true)
                .spawn()
                .unwrap(),
        };
        let mut worker = Worker {
            transport: Some(Transport {
                input: process.child.stdin.take().unwrap(),
                output: process.child.stdout.take().unwrap(),
                _process: process,
            }),
            version: 2,
            panel: vec![],
        };
        // Poll the call once so it owns the transport, then cancel without a reply.
        tokio::select! {
            biased;
            reply = worker.call(&"first") => panic!("unexpected reply: {reply:?}"),
            () = ready(()) => {}
        }
        assert_eq!(
            worker.call(&"second").await.unwrap_err(),
            "Wasm worker stopped"
        );
    }
}
