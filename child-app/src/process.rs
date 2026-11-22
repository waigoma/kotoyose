use std::{path::Path, time::Duration};

use anyhow::Result;
use tokio::io::{AsyncRead, AsyncWrite};

#[cfg(unix)]
#[path = "process_unix.rs"]
mod platform;
#[cfg(windows)]
#[path = "process_windows.rs"]
mod platform;

pub use platform::{Process, prepare};

const STOP_TIMEOUT: Duration = Duration::from_secs(5);

pub type Input = Box<dyn AsyncWrite + Unpin>;
pub type Output = Box<dyn AsyncRead + Unpin>;

pub fn spawn(python: &Path, home: &Path, temp: &Path) -> Result<(Process, Input, Output)> {
    platform::spawn(python, home, temp)
}
