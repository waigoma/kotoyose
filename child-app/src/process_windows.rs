use std::{
    ffi::OsStr,
    fs::OpenOptions,
    io,
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle},
    },
    path::Path,
    ptr::{null, null_mut},
    sync::Arc,
    time::Duration,
};

use anyhow::{Context, Result};
use windows_sys::Win32::{
    Foundation::{DUPLICATE_SAME_ACCESS, DuplicateHandle, HANDLE, WAIT_TIMEOUT},
    System::{
        Console::GetConsoleCP,
        JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            JOBOBJECT_BASIC_ACCOUNTING_INFORMATION, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
            JobObjectBasicAccountingInformation, JobObjectExtendedLimitInformation,
            QueryInformationJobObject, SetInformationJobObject, TerminateJobObject,
        },
        Threading::{
            CREATE_NO_WINDOW, CREATE_SUSPENDED, CreateProcessW, DeleteProcThreadAttributeList,
            EXTENDED_STARTUPINFO_PRESENT, GetCurrentProcess, InitializeProcThreadAttributeList,
            LPPROC_THREAD_ATTRIBUTE_LIST, PROC_THREAD_ATTRIBUTE_HANDLE_LIST, PROCESS_INFORMATION,
            ResumeThread, STARTF_USESTDHANDLES, STARTUPINFOEXW, TerminateProcess,
            UpdateProcThreadAttribute, WaitForSingleObject,
        },
    },
};

use super::{Input, Output, STOP_TIMEOUT};

pub fn prepare() -> io::Result<()> {
    Ok(())
}

pub struct Process {
    job: Option<Arc<OwnedHandle>>,
    process: OwnedHandle,
    pid: u32,
}

impl Process {
    pub fn id(&self) -> u32 {
        self.pid
    }

    pub async fn stop(&mut self) -> Result<()> {
        tokio::time::timeout(STOP_TIMEOUT, self.stop_job())
            .await
            .context("runner Job did not exit within 5 seconds")
    }

    async fn stop_job(&mut self) {
        if let Some(job) = self.job.take() {
            let handle = job.as_raw_handle();
            if unsafe { TerminateJobObject(handle, 1) } != 0 {
                let mut accounting = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
                while unsafe {
                    QueryInformationJobObject(
                        handle,
                        JobObjectBasicAccountingInformation,
                        (&raw mut accounting).cast(),
                        size_of_val(&accounting) as u32,
                        null_mut(),
                    )
                } != 0
                    && accounting.ActiveProcesses != 0
                {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            }
            // KILL_ON_JOB_CLOSE also covers failure above and an abrupt link-app exit.
            drop(job);
        }
        while unsafe { WaitForSingleObject(self.process.as_raw_handle(), 0) } == WAIT_TIMEOUT {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    pub fn reap_exited_descendants(&self) {}

    pub fn memory_probe(&self) -> crate::control::MemoryProbe {
        let job = self.job.as_ref().map(Arc::downgrade);
        Arc::new(move || {
            let job = job.as_ref()?.upgrade()?;
            // JobObjectMemoryUsageInformation returns current and peak commit in bytes.
            // The Windows 11 ABI uses two 64-bit values for this information class.
            const JOB_OBJECT_MEMORY_USAGE_INFORMATION: i32 = 28;
            let mut usage = [0u64; 2];
            let ok = unsafe {
                QueryInformationJobObject(
                    job.as_raw_handle(),
                    JOB_OBJECT_MEMORY_USAGE_INFORMATION,
                    usage.as_mut_ptr().cast(),
                    size_of_val(&usage) as u32,
                    null_mut(),
                )
            };
            (ok != 0).then_some(usage[0])
        })
    }
}

fn checked(success: bool) -> io::Result<()> {
    if success {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

fn job() -> Result<OwnedHandle> {
    // A null security-attributes pointer creates a non-inheritable handle.
    let raw = unsafe { CreateJobObjectW(null(), null()) };
    checked(!raw.is_null())?;
    let job = unsafe { OwnedHandle::from_raw_handle(raw) };
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    checked(
        unsafe {
            SetInformationJobObject(
                job.as_raw_handle(),
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                size_of_val(&limits) as u32,
            )
        } != 0,
    )?;
    Ok(job)
}

fn inheritable(source: RawHandle) -> Result<OwnedHandle> {
    let mut result: HANDLE = null_mut();
    checked(
        unsafe {
            let current = GetCurrentProcess();
            DuplicateHandle(
                current,
                source,
                current,
                &mut result,
                0,
                1,
                DUPLICATE_SAME_ACCESS,
            )
        } != 0,
    )?;
    Ok(unsafe { OwnedHandle::from_raw_handle(result) })
}

struct Attributes {
    address: LPPROC_THREAD_ATTRIBUTE_LIST,
    _storage: Vec<usize>,
}

impl Attributes {
    fn handles(handles: &[HANDLE]) -> Result<Self> {
        let mut size = 0;
        // The first call returns the required size. The second uses aligned storage.
        unsafe { InitializeProcThreadAttributeList(null_mut(), 1, 0, &mut size) };
        let mut storage = vec![0; size.div_ceil(size_of::<usize>())];
        let address = storage.as_mut_ptr().cast();
        checked(unsafe { InitializeProcThreadAttributeList(address, 1, 0, &mut size) } != 0)?;
        let attributes = Self {
            address,
            _storage: storage,
        };
        checked(
            unsafe {
                UpdateProcThreadAttribute(
                    attributes.address,
                    0,
                    PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
                    handles.as_ptr().cast(),
                    size_of_val(handles),
                    null_mut(),
                    null_mut(),
                )
            } != 0,
        )?;
        Ok(attributes)
    }
}

impl Drop for Attributes {
    fn drop(&mut self) {
        // The list must be destroyed before its backing storage is released.
        unsafe { DeleteProcThreadAttributeList(self.address) };
    }
}

fn quote(output: &mut Vec<u16>, arg: &OsStr) {
    const BACKSLASH: u16 = b'\\' as u16;
    const QUOTE: u16 = b'"' as u16;
    output.push(QUOTE);
    let mut slashes = 0;
    for character in arg.encode_wide() {
        if character == BACKSLASH {
            slashes += 1;
            continue;
        }
        output.extend(std::iter::repeat_n(BACKSLASH, slashes));
        if character == QUOTE {
            output.extend(std::iter::repeat_n(BACKSLASH, slashes + 1));
        }
        output.push(character);
        slashes = 0;
    }
    output.extend(std::iter::repeat_n(BACKSLASH, slashes * 2));
    output.push(QUOTE);
}

pub fn spawn(python: &Path, home: &Path, temp: &Path) -> Result<(Process, Input, Output)> {
    let job = job().context("cannot create runner job")?;
    let (child_input, input) = io::pipe()?;
    let (output, child_output) = io::pipe()?;
    let stderr = OpenOptions::new().write(true).open("NUL")?;
    let child_input = inheritable(child_input.as_raw_handle())?;
    let child_output = inheritable(child_output.as_raw_handle())?;
    let stderr = inheritable(stderr.as_raw_handle())?;
    let handles = [
        child_input.as_raw_handle(),
        child_output.as_raw_handle(),
        stderr.as_raw_handle(),
    ];
    let attributes = Attributes::handles(&handles)?;
    let mut startup = STARTUPINFOEXW::default();
    startup.StartupInfo.cb = size_of_val(&startup) as u32;
    startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    startup.StartupInfo.hStdInput = handles[0];
    startup.StartupInfo.hStdOutput = handles[1];
    startup.StartupInfo.hStdError = handles[2];
    startup.lpAttributeList = attributes.address;
    let path: Vec<u16> = python.as_os_str().encode_wide().chain([0]).collect();
    let mut command = Vec::new();
    quote(&mut command, python.as_os_str());
    for argument in ["-I", "-m", "kotoyose.child_runner", "--home"]
        .map(OsStr::new)
        .into_iter()
        .chain([home.as_os_str(), OsStr::new("--temp"), temp.as_os_str()])
    {
        command.push(b' ' as u16);
        quote(&mut command, argument);
    }
    command.push(0);
    let mut flags = CREATE_SUSPENDED | EXTENDED_STARTUPINFO_PRESENT;
    if unsafe { GetConsoleCP() } == 0 {
        flags |= CREATE_NO_WINDOW;
    }
    let mut info = PROCESS_INFORMATION::default();
    checked(
        unsafe {
            CreateProcessW(
                path.as_ptr(),
                command.as_mut_ptr(),
                null(),
                null(),
                1,
                flags,
                null(),
                null(),
                &startup.StartupInfo,
                &mut info,
            )
        } != 0,
    )
    .context("cannot start runner")?;
    let process = unsafe { OwnedHandle::from_raw_handle(info.hProcess) };
    let thread = unsafe { OwnedHandle::from_raw_handle(info.hThread) };
    let start = checked(
        unsafe { AssignProcessToJobObject(job.as_raw_handle(), process.as_raw_handle()) } != 0,
    )
    .context("cannot assign runner job")
    .and_then(|()| {
        checked(unsafe { ResumeThread(thread.as_raw_handle()) } != u32::MAX)
            .context("cannot resume runner")
    });
    if let Err(error) = start {
        // Assignment failure leaves the process suspended outside the job.
        unsafe {
            TerminateProcess(process.as_raw_handle(), 1);
            WaitForSingleObject(process.as_raw_handle(), 5000);
        }
        return Err(error);
    }
    let input = std::fs::File::from(OwnedHandle::from(input));
    let output = std::fs::File::from(OwnedHandle::from(output));
    Ok((
        Process {
            job: Some(Arc::new(job)),
            process,
            pid: info.dwProcessId,
        },
        Box::new(tokio::fs::File::from_std(input)),
        Box::new(tokio::fs::File::from_std(output)),
    ))
}
