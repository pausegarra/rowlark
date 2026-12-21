use std::{
    env,
    net::IpAddr,
    path::PathBuf,
    process::{ExitStatus, Stdio},
    sync::{Arc, Mutex},
    time::Duration,
};

use async_trait::async_trait;
use tokio::{
    io::AsyncReadExt,
    net::TcpStream,
    process::{Child, Command},
    sync::watch,
    task::JoinHandle,
    time::{sleep, timeout},
};

use super::super::{
    application::{with_cleanup, RunningCommand},
    domain::{Failure, Profile, Result},
};

const STARTUP_TIMEOUT: Duration = Duration::from_secs(30);
const LOGIN_TIMEOUT: Duration = Duration::from_secs(300);
const CLEANUP_TIMEOUT: Duration = Duration::from_secs(30);
const POLL_INTERVAL: Duration = Duration::from_millis(100);
const STDERR_LIMIT: usize = 2048;
static FORWARD_PORTS: Mutex<Vec<u16>> = Mutex::new(Vec::new());

struct ForwardPort(u16);

impl ForwardPort {
    fn reserve(host: &str, port: u16) -> Result<Self> {
        let mut ports = FORWARD_PORTS.lock().unwrap();
        if ports.contains(&port) {
            return Err(Stage::BeforeConnect.error(format!(
                "requires a free local port, but {host}:{port} is reserved by another connection."
            )));
        }
        ports.push(port);
        Ok(Self(port))
    }
}

impl Drop for ForwardPort {
    fn drop(&mut self) {
        FORWARD_PORTS.lock().unwrap().retain(|port| *port != self.0);
    }
}

#[derive(Clone, Copy)]
enum Stage {
    BeforeConnect,
    AfterDisconnect,
}

impl Stage {
    fn error(self, detail: impl std::fmt::Display) -> Failure {
        let (code, label) = match self {
            Self::BeforeConnect => ("beforeConnect", "Before-connect command"),
            Self::AfterDisconnect => ("afterDisconnect", "After-disconnect command"),
        };
        Failure::new(code, format!("{label} {detail}"))
    }
}

struct ShellProcess {
    child: Mutex<Child>,
    group: Option<i32>,
    stderr: Arc<Mutex<Vec<u8>>>,
    reader: JoinHandle<()>,
    stage: Stage,
    _forward_port: Option<ForwardPort>,
}

impl ShellProcess {
    fn spawn(script: &str, stage: Stage, forward_port: Option<ForwardPort>) -> Result<Self> {
        let mut path =
            env::split_paths(&env::var_os("PATH").unwrap_or_default()).collect::<Vec<_>>();
        path.extend(["/opt/homebrew/bin".into(), "/usr/local/bin".into()]);
        let home = env::var_os("HOME").map(PathBuf::from);
        if let Some(home) = &home {
            path.extend([home.join(".docker/bin"), home.join(".local/bin")]);
        }
        let mut command = Command::new("/bin/zsh");
        command
            .args(["-l", "-c", script])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .process_group(0)
            .kill_on_drop(true);
        if let Ok(path) = env::join_paths(path) {
            command.env("PATH", path);
        }
        if let Some(home) = home {
            command.current_dir(home);
        }

        let mut child = command
            .spawn()
            .map_err(|error| stage.error(format!("could not start. {error}")))?;
        let group = child.id().map(|id| id as i32);
        let stderr = Arc::new(Mutex::new(Vec::new()));
        let reader = {
            let stderr = stderr.clone();
            let mut pipe = child.stderr.take().expect("piped command stderr");
            tokio::spawn(async move {
                let mut buffer = [0; STDERR_LIMIT];
                while let Ok(count @ 1..) = pipe.read(&mut buffer).await {
                    let mut output = stderr.lock().unwrap();
                    let excess = (output.len() + count).saturating_sub(STDERR_LIMIT);
                    output.drain(..excess);
                    output.extend_from_slice(&buffer[..count]);
                }
            })
        };
        Ok(Self {
            child: Mutex::new(child),
            group,
            stderr,
            reader,
            stage,
            _forward_port: forward_port,
        })
    }

    fn error(&self, detail: impl std::fmt::Display) -> Failure {
        let stderr = self.stderr.lock().unwrap();
        let stderr = String::from_utf8_lossy(&stderr);
        match stderr.trim() {
            "" => self.stage.error(detail),
            output => self.stage.error(format!("{detail}\n{output}")),
        }
    }

    async fn exit_error(&mut self, status: ExitStatus) -> Failure {
        let _ = timeout(POLL_INTERVAL, &mut self.reader).await;
        self.error(format!("exited with {status}."))
    }

    async fn wait(&mut self, time_limit: Duration) -> Result<()> {
        let status = timeout(time_limit, self.child.get_mut().unwrap().wait())
            .await
            .map_err(|_| self.error(format!("timed out after {} seconds.", time_limit.as_secs())))?
            .map_err(|error| self.error(format!("could not finish. {error}")))?;
        if status.success() {
            Ok(())
        } else {
            Err(self.exit_error(status).await)
        }
    }

    async fn check_running(&mut self) -> Result<()> {
        if let Some(status) = self
            .child
            .get_mut()
            .unwrap()
            .try_wait()
            .map_err(|error| self.error(format!("could not start. {error}")))?
        {
            return Err(self.exit_error(status).await);
        }
        Ok(())
    }

    async fn ready(&mut self, forward: Option<(&str, u16)>) -> Result<()> {
        if let Some((host, port)) = forward {
            timeout(STARTUP_TIMEOUT, async {
                loop {
                    self.check_running().await?;
                    if TcpStream::connect((host, port)).await.is_ok() {
                        return self.check_running().await;
                    }
                    sleep(POLL_INTERVAL).await;
                }
            })
            .await
            .map_err(|_| self.error(format!("did not open {host}:{port} within 30 seconds.")))?
        } else {
            sleep(POLL_INTERVAL).await;
            self.check_running().await
        }
    }

    fn signal(&self, signal: i32) -> bool {
        self.group.is_some_and(|group| {
            // The PID is also the isolated process group created by process_group(0).
            unsafe { libc::killpg(group, signal) == 0 }
        })
    }

    async fn stop_group(&mut self) {
        if self.signal(libc::SIGTERM) {
            let _ = timeout(Duration::from_millis(500), async {
                let _ = self.child.get_mut().unwrap().wait().await;
                while self.signal(0) {
                    sleep(Duration::from_millis(20)).await;
                }
            })
            .await;
            self.signal(libc::SIGKILL);
        }
        self.group = None;
        let _ = self.child.get_mut().unwrap().wait().await;
    }
}

impl Drop for ShellProcess {
    fn drop(&mut self) {
        self.signal(libc::SIGKILL);
        self.reader.abort();
    }
}

#[async_trait]
impl RunningCommand for ShellProcess {
    fn is_running(&self) -> bool {
        matches!(self.child.lock().unwrap().try_wait(), Ok(None))
    }

    async fn stop(mut self: Box<Self>) {
        self.stop_group().await;
    }
}

fn local_forward(profile: &Profile) -> Option<(&str, u16)> {
    let host = profile.host.as_str();
    let loopback = host.eq_ignore_ascii_case("localhost")
        || host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback());
    (profile.engine.uses_password() && profile.ssh.is_none() && loopback)
        .then_some((host, profile.port))
}

pub(super) async fn before_connect(
    profile: &Profile,
    mut shutdown: watch::Receiver<bool>,
) -> Result<Option<Box<dyn RunningCommand>>> {
    let script = profile.hooks.before_connect.trim();
    if script.is_empty() {
        return Ok(None);
    }
    let stage = Stage::BeforeConnect;
    let forward = if profile.hooks.keep_running {
        local_forward(profile)
    } else {
        None
    };
    let reservation = if let Some((host, port)) = forward {
        let reservation = ForwardPort::reserve(host, port)?;
        if TcpStream::connect((host, port)).await.is_ok() {
            return Err(stage.error(format!(
                "requires a free local port, but {host}:{port} is already in use."
            )));
        }
        Some(reservation)
    } else {
        None
    };

    let mut process = ShellProcess::spawn(script, stage, reservation)?;
    let result = tokio::select! {
        _ = shutdown.wait_for(|requested| *requested) => {
            Err(Failure::new("shutdown", "Rowlark is quitting."))
        }
        result = async {
            if profile.hooks.keep_running {
                process.ready(forward).await
            } else {
                process.wait(LOGIN_TIMEOUT).await
            }
        } => result,
    };
    if result.is_ok() && profile.hooks.keep_running {
        return Ok(Some(Box::new(process)));
    }
    process.stop_group().await;
    if let Err(error) = result {
        return with_cleanup(Err(error), after_disconnect(profile).await);
    }
    Ok(None)
}

pub(super) async fn after_disconnect(profile: &Profile) -> Result<()> {
    let script = profile.hooks.after_disconnect.trim();
    if script.is_empty() {
        return Ok(());
    }
    let mut process = ShellProcess::spawn(script, Stage::AfterDisconnect, None)?;
    let result = process.wait(CLEANUP_TIMEOUT).await;
    process.stop_group().await;
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn background_command_waits_for_the_local_port_and_releases_it_on_close() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let mut process = ShellProcess::spawn(
            &format!("sleep 0.2; /usr/bin/nc -dlk 127.0.0.1 {port}"),
            Stage::BeforeConnect,
            Some(ForwardPort::reserve("127.0.0.1", port).unwrap()),
        )
        .unwrap();

        assert!(ForwardPort::reserve("localhost", port).is_err());
        process.ready(Some(("127.0.0.1", port))).await.unwrap();
        assert!(TcpStream::connect(("127.0.0.1", port)).await.is_ok());
        process.stop_group().await;
        drop(process);
        assert!(ForwardPort::reserve("localhost", port).is_ok());
        assert!(TcpStream::connect(("127.0.0.1", port)).await.is_err());
    }
}
