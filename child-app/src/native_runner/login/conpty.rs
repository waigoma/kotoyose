use super::terminal_args::{attribute_words, quote_arg, terminal_code};
use kotoyose_runtime::login::{LoginSpec, login_environment};
use std::{
    ffi::OsStr,
    fs::File,
    io::{self, Read, Write},
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
        process::ExitStatusExt,
    },
    path::{Path, PathBuf},
    process::ExitStatus,
    ptr::{null, null_mut},
    sync::Arc,
};
use tokio::{sync::mpsc, task::JoinHandle};
use windows_sys::Win32::{
    Foundation::{ERROR_INSUFFICIENT_BUFFER, WAIT_OBJECT_0},
    System::{
        Console::{COORD, ClosePseudoConsole, CreatePseudoConsole, HPCON},
        JobObjects::*,
        Pipes::CreatePipe,
        Threading::*,
    },
};

/// 認証 URL は 600 字を超えるため、1 行に収まる幅にして折り返しで URL が切れないようにする。
const COLUMNS: i16 = 2000;

pub(in crate::native_runner::login) struct Terminal {
    pub(super) output: mpsc::Receiver<String>,
    input: Option<File>,
    process: Arc<OwnedHandle>,
    job: Arc<OwnedHandle>,
    exit: JoinHandle<io::Result<ExitStatus>>,
}

struct Console(HPCON);

impl Drop for Console {
    fn drop(&mut self) {
        unsafe { ClosePseudoConsole(self.0) };
    }
}

struct Attributes(Vec<usize>);

impl Attributes {
    fn as_ptr(&mut self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        self.0.as_mut_ptr().cast()
    }

    fn new(console: &Console) -> io::Result<Self> {
        let mut bytes = 0;
        unsafe { InitializeProcThreadAttributeList(null_mut(), 1, 0, &mut bytes) };
        let error = io::Error::last_os_error();
        if error.raw_os_error() != Some(ERROR_INSUFFICIENT_BUFFER as i32) || bytes == 0 {
            return Err(error);
        }
        let mut storage = vec![0usize; attribute_words(bytes)];
        check(unsafe {
            InitializeProcThreadAttributeList(storage.as_mut_ptr().cast(), 1, 0, &mut bytes)
        })?;
        let mut list = Self(storage);
        check(unsafe {
            UpdateProcThreadAttribute(
                list.as_ptr(),
                0,
                PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize,
                console.0 as _,
                size_of::<HPCON>(),
                null_mut(),
                null_mut(),
            )
        })?;
        Ok(list)
    }
}

impl Drop for Attributes {
    fn drop(&mut self) {
        unsafe { DeleteProcThreadAttributeList(self.as_ptr()) };
    }
}

fn check(result: i32) -> io::Result<()> {
    if result == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn pipe() -> io::Result<(File, File)> {
    let (mut read, mut write) = (null_mut(), null_mut());
    check(unsafe { CreatePipe(&mut read, &mut write, null(), 0) })?;
    Ok(unsafe { (File::from_raw_handle(read), File::from_raw_handle(write)) })
}

fn kill_on_close_job() -> io::Result<OwnedHandle> {
    let handle = unsafe { CreateJobObjectW(null(), null()) };
    if handle.is_null() {
        return Err(io::Error::last_os_error());
    }
    let job = unsafe { OwnedHandle::from_raw_handle(handle) };
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    check(unsafe {
        SetInformationJobObject(
            job.as_raw_handle(),
            JobObjectExtendedLimitInformation,
            (&raw const limits).cast(),
            size_of_val(&limits) as u32,
        )
    })?;
    Ok(job)
}

fn wide(value: &OsStr) -> io::Result<Vec<u16>> {
    let mut value: Vec<_> = value.encode_wide().collect();
    if value.contains(&0) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    value.push(0);
    Ok(value)
}

fn executable_and_arguments(prefix: &[String], spec: &LoginSpec) -> io::Result<(PathBuf, String)> {
    let (binary, args) = prefix.split_first().ok_or(io::ErrorKind::InvalidInput)?;
    let path = Path::new(binary);
    let binary = if path.is_absolute() || path.components().count() > 1 {
        std::path::absolute(path)?
    } else {
        crate::state::path_executable(binary).ok_or(io::ErrorKind::NotFound)?
    };
    let args = args
        .iter()
        .map(String::as_str)
        .chain(spec.command.iter().copied());
    if binary
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("cmd") || ext.eq_ignore_ascii_case("bat"))
    {
        // cmd.exe の展開や構文に使われる文字を shim の引数から除外する。
        let tail = std::iter::once(binary.to_str().ok_or(io::ErrorKind::InvalidInput)?)
            .chain(args)
            .map(|arg| {
                if arg.contains(['"', '%', '!', '^', '&', '|', '<', '>', '(', ')', '\r', '\n']) {
                    return Err(io::ErrorKind::InvalidInput);
                }
                Ok(format!("\"{arg}\""))
            })
            .collect::<Result<Vec<_>, _>>()?
            .join(" ");
        let cmd = PathBuf::from(std::env::var_os("SystemRoot").ok_or(io::ErrorKind::NotFound)?)
            .join("System32")
            .join("cmd.exe");
        return Ok((cmd, format!("cmd.exe /D /V:OFF /S /C \"{tail}\"")));
    }
    let command = std::iter::once(binary.to_str().ok_or(io::ErrorKind::InvalidInput)?)
        .chain(args)
        .map(quote_arg)
        .collect::<Vec<_>>()
        .join(" ");
    Ok((binary, command))
}

impl Terminal {
    pub(super) fn spawn(
        prefix: &[String],
        spec: &LoginSpec,
        env: &[(String, String)],
    ) -> io::Result<Self> {
        let (binary, command) = executable_and_arguments(prefix, spec)?;
        let application = wide(binary.as_os_str())?;
        let mut command = wide(OsStr::new(&command))?;
        let directory = tempfile::tempdir()?;
        let cwd = wide(directory.path().as_os_str())?;
        let mut environment = Vec::new();
        let mut entries: Vec<_> = login_environment(env)?.into_iter().collect();
        entries.sort_by_cached_key(|(key, _)| key.to_string_lossy().to_ascii_uppercase());
        for (mut key, value) in entries {
            key.push("=");
            key.push(value);
            environment.extend(wide(&key)?);
        }
        environment.push(0);

        let job = Arc::new(kill_on_close_job()?);
        let (pty_input, input) = pipe()?;
        let (mut reader, pty_output) = pipe()?;
        let mut console = 0;
        let result = unsafe {
            CreatePseudoConsole(
                COORD { X: COLUMNS, Y: 30 },
                pty_input.as_raw_handle(),
                pty_output.as_raw_handle(),
                0,
                &mut console,
            )
        };
        if result < 0 {
            return Err(io::Error::other(format!(
                "CreatePseudoConsole failed ({result:#x})"
            )));
        }
        let console = Console(console);
        drop((pty_input, pty_output));

        let (tx, output) = mpsc::channel(32);
        // 古い Windows では ClosePseudoConsole と並行して出力を読み切る必要がある。
        tokio::task::spawn_blocking(move || {
            let mut buffer = [0; 4096];
            while let Ok(count @ 1..) = reader.read(&mut buffer) {
                let _ = tx.blocking_send(String::from_utf8_lossy(&buffer[..count]).into_owned());
            }
        });

        let mut attributes = Attributes::new(&console)?;
        let mut startup = STARTUPINFOEXW::default();
        startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
        startup.lpAttributeList = attributes.as_ptr();
        let mut info = PROCESS_INFORMATION::default();
        check(unsafe {
            CreateProcessW(
                application.as_ptr(),
                command.as_mut_ptr(),
                null(),
                null(),
                0,
                EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT | CREATE_SUSPENDED,
                environment.as_ptr().cast(),
                cwd.as_ptr(),
                &startup.StartupInfo,
                &mut info,
            )
        })?;
        let process = Arc::new(unsafe { OwnedHandle::from_raw_handle(info.hProcess) });
        let thread = unsafe { OwnedHandle::from_raw_handle(info.hThread) };
        // 子が起動直後に生成するプロセスも Job に含める。
        if let Err(error) =
            check(unsafe { AssignProcessToJobObject(job.as_raw_handle(), info.hProcess) }).and_then(
                |()| {
                    if unsafe { ResumeThread(thread.as_raw_handle()) } == u32::MAX {
                        Err(io::Error::last_os_error())
                    } else {
                        Ok(())
                    }
                },
            )
        {
            unsafe { TerminateProcess(info.hProcess, 1) };
            drop(output);
            return Err(error);
        }
        let exit_process = process.clone();
        let exit_job = job.clone();
        let exit = tokio::task::spawn_blocking(move || {
            let process = exit_process.as_raw_handle();
            let status = if unsafe { WaitForSingleObject(process, INFINITE) } == WAIT_OBJECT_0 {
                let mut code = 0;
                check(unsafe { GetExitCodeProcess(process, &mut code) })
                    .map(|()| ExitStatus::from_raw(code))
            } else {
                Err(io::Error::last_os_error())
            };
            unsafe { TerminateJobObject(exit_job.as_raw_handle(), 1) };
            drop(console);
            drop(directory);
            status
        });
        Ok(Self {
            output,
            input: Some(input),
            process,
            job,
            exit,
        })
    }

    pub(super) async fn submit_code(&mut self, code: &str) -> io::Result<()> {
        let data = terminal_code(code)?;
        let mut input = self.input.take().ok_or(io::ErrorKind::BrokenPipe)?;
        let (input, result) = tokio::task::spawn_blocking(move || {
            let result = input.write_all(&data);
            (input, result)
        })
        .await?;
        self.input = Some(input);
        result
    }

    pub(super) async fn wait(&mut self) -> io::Result<ExitStatus> {
        (&mut self.exit).await?
    }

    pub(super) fn stop(&mut self) {
        self.output.close();
        unsafe {
            TerminateProcess(self.process.as_raw_handle(), 1);
            TerminateJobObject(self.job.as_raw_handle(), 1);
        }
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        self.stop();
    }
}
