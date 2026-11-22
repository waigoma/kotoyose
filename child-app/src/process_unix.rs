#[cfg(target_os = "linux")]
use std::time::Duration;
use std::{io, path::Path, process::Stdio};

use anyhow::{Context, Result};
use tokio::process::{Child, Command};

use super::{Input, Output, STOP_TIMEOUT};

pub fn prepare() -> io::Result<()> {
    // PTY logins, quota and some adapters create new sessions. Adopt their
    // descendants when a runner dies so teardown also reaches escaped groups.
    #[cfg(target_os = "linux")]
    prctl_value(libc::PR_SET_CHILD_SUBREAPER, 1)?;
    Ok(())
}

#[cfg(target_os = "linux")]
fn prctl_value(option: libc::c_int, value: libc::c_ulong) -> io::Result<()> {
    let unused: libc::c_ulong = 0;
    if unsafe { libc::prctl(option, value, unused, unused, unused) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

pub struct Process {
    child: Child,
    group: Option<i32>,
}

pub fn spawn(python: &Path, home: &Path, temp: &Path) -> Result<(Process, Input, Output)> {
    let mut command = Command::new(python);
    command
        .args(["-I", "-m", "kotoyose.child_runner", "--home"])
        .arg(home)
        .arg("--temp")
        .arg(temp)
        .process_group(0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    #[cfg(target_os = "linux")]
    {
        let parent = unsafe { libc::getpid() };
        // prctl の直前に Link app が終了する場合に備え、設定後に親 PID を照合する。
        unsafe {
            command.pre_exec(move || {
                prctl_value(libc::PR_SET_PDEATHSIG, libc::SIGKILL as libc::c_ulong)?;
                if libc::getppid() != parent {
                    return Err(io::Error::from_raw_os_error(libc::ESRCH));
                }
                Ok(())
            });
        }
    }
    let mut child = command.spawn().context("cannot start runner")?;
    let group = child.id().map(|pid| pid as i32);
    let input = Box::new(child.stdin.take().expect("piped stdin"));
    let output = Box::new(child.stdout.take().expect("piped stdout"));
    Ok((Process { child, group }, input, output))
}

impl Process {
    fn kill_group(&mut self) {
        if let Some(group) = self.group.take() {
            // The direct child is still owned here, so its group ID cannot be reused.
            unsafe { libc::killpg(group, libc::SIGKILL) };
        }
    }

    pub async fn stop(&mut self) -> Result<()> {
        self.kill_group();
        tokio::time::timeout(STOP_TIMEOUT, async {
            self.child.wait().await?;
            #[cfg(target_os = "linux")]
            stop_adopted().await?;
            Ok(())
        })
        .await
        .context("runner tree did not exit within 5 seconds")?
    }

    pub fn reap_exited_descendants(&self) {
        #[cfg(target_os = "linux")]
        for pid in adopted() {
            if Some(pid) != self.group {
                // Do not reap the child owned by tokio.
                unsafe { libc::waitpid(pid, std::ptr::null_mut(), libc::WNOHANG) };
            }
        }
    }
}

#[cfg(target_os = "linux")]
async fn stop_adopted() -> io::Result<()> {
    // 親を回収するたびに、孤児になった子孫がこのスレッドの子になる。
    // procfs を読んでいる途中でプロセスが終了することがあるため、ECHILD まで回収する。
    loop {
        for pid in adopted() {
            unsafe { libc::kill(pid, libc::SIGKILL) };
        }
        let reaped = unsafe { libc::waitpid(-1, std::ptr::null_mut(), libc::WNOHANG) };
        if reaped < 0 {
            match io::Error::last_os_error() {
                error if error.raw_os_error() == Some(libc::ECHILD) => return Ok(()),
                error if error.kind() == io::ErrorKind::Interrupted => {}
                error => return Err(error),
            }
        }
        if reaped == 0 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        } else {
            tokio::task::yield_now().await;
        }
    }
}

#[cfg(target_os = "linux")]
fn adopted() -> Vec<i32> {
    std::fs::read_to_string("/proc/thread-self/children")
        .unwrap_or_default()
        .split_whitespace()
        .filter_map(|pid| pid.parse().ok())
        .collect()
}

impl Drop for Process {
    fn drop(&mut self) {
        self.kill_group();
    }
}
