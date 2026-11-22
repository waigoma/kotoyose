use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    time::Duration,
};

pub enum Event {
    Connecting,
    Connected,
    Reconnecting(Duration),
    Unregistered,
    Stopped,
    RunnerStart,
    RunnerStop,
    RunnerFailure,
    #[cfg(any(windows, test))]
    PolicySaved,
    #[cfg(any(windows, test))]
    IdleSaved,
}

const LIMIT: u64 = 1024 * 1024;
const GENERATIONS: usize = 3;

pub fn folder(home: &Path) -> PathBuf {
    home.join("logs")
}

fn log_path(folder: &Path, generation: usize) -> PathBuf {
    folder.join(if generation == 0 {
        "child.log".to_owned()
    } else {
        format!("child.log.{generation}")
    })
}

fn append(home: &Path, line: &str) -> io::Result<()> {
    let folder = folder(home);
    let current = log_path(&folder, 0);
    if !folder.is_dir() {
        crate::state::private_dir(&folder)?;
    }
    if current
        .metadata()
        .is_ok_and(|meta| meta.len() + line.len() as u64 > LIMIT)
    {
        for generation in (1..GENERATIONS).rev() {
            let from = log_path(&folder, generation - 1);
            if from.try_exists()? {
                let to = log_path(&folder, generation);
                if to.try_exists()? {
                    fs::remove_file(&to)?;
                }
                fs::rename(from, to)?;
            }
        }
    }
    let mut open = OpenOptions::new();
    open.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        open.mode(0o600);
    }
    open.open(current)?.write_all(line.as_bytes())
}

pub fn record(home: &Path, event: Event) {
    let text = match event {
        Event::Connecting => "接続を試行中",
        Event::Connected => "接続済み",
        Event::Reconnecting(_) => "接続に失敗しました。再接続を待っています",
        Event::Unregistered => "登録が必要です",
        Event::Stopped => "接続停止",
        Event::RunnerStart => "Runner が起動しました",
        Event::RunnerStop => "Runner を停止しました",
        Event::RunnerFailure => "Runner の処理または回収に失敗しました",
        #[cfg(any(windows, test))]
        Event::PolicySaved => "方針を保存しました",
        #[cfg(any(windows, test))]
        Event::IdleSaved => "Runner の待機時間を保存しました",
    };
    let timestamp = time::OffsetDateTime::now_utc()
        .replace_nanosecond(0)
        .expect("zero nanoseconds");
    let line = match event {
        Event::Reconnecting(delay) => {
            format!("{timestamp} {text} ({:.1} 秒)\n", delay.as_secs_f32())
        }
        _ => format!("{timestamp} {text}\n"),
    };
    if let Err(error) = append(home, &line) {
        tracing::warn!("child log write failed: {}", error.kind());
    }
}

#[cfg(any(windows, test))]
pub fn tail(home: &Path) -> io::Result<Vec<String>> {
    use std::{
        collections::VecDeque,
        io::{BufRead, BufReader, Read},
    };

    let mut lines = VecDeque::with_capacity(100);
    let folder = folder(home);
    for generation in (0..GENERATIONS).rev() {
        let path = log_path(&folder, generation);
        let file = match fs::File::open(path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        for line in BufReader::new(file.take(LIMIT)).lines() {
            if lines.len() == 100 {
                lines.pop_front();
            }
            lines.push_back(line?);
        }
    }
    Ok(lines.into())
}
