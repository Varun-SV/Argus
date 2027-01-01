use std::ffi::OsString;
use std::io::{self, PipeReader, PipeWriter};
use std::mem::{offset_of, size_of};
use std::os::windows::io::{AsRawHandle as _, FromRawHandle as _, OwnedHandle};
use std::os::windows::process::CommandExt as _;
use std::process::{self, ChildStderr, ChildStdin, ChildStdout, Command};
use std::ptr::{from_ref, null, null_mut};

use windows_sys::Win32::Foundation::{
    ERROR_MORE_DATA, HANDLE, HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE, SetHandleInformation,
};
use windows_sys::Win32::System::Console::{CTRL_BREAK_EVENT, GenerateConsoleCtrlEvent};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_BASIC_PROCESS_ID_LIST, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectBasicProcessIdList, JobObjectExtendedLimitInformation, QueryInformationJobObject,
    SetInformationJobObject, TerminateJobObject,
};
use windows_sys::Win32::System::Threading::{
    CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW, CREATE_SUSPENDED, OpenThread, ResumeThread,
    THREAD_SUSPEND_RESUME,
};

use super::pseudo::{Process, PseudoConsole};
use super::{Console, Size};

/// A program that runs.
#[derive(Debug)]
pub(super) enum Child {
    WithPipes(process::Child),
    InTerminal(Process),
}

impl Child {
    fn handle(&self) -> HANDLE {
        match self {
            Self::WithPipes(child) => child.as_raw_handle(),
            Self::InTerminal(process) => process.handle.as_raw_handle(),
        }
    }

    fn id(&self) -> u32 {
        match self {
            Self::WithPipes(child) => child.id(),
            Self::InTerminal(process) => process.id,
        }
    }

    pub(super) fn kill(&mut self) -> io::Result<()> {
        match self {
            Self::WithPipes(child) => child.kill(),
            Self::InTerminal(process) => {
                process.end();
                Ok(())
            }
        }
    }

    /// Wait for its end, if that is needed to forget it.
    pub(super) fn wait(&mut self) -> io::Result<()> {
        if let Self::WithPipes(child) = self {
            child.wait()?;
        }
        Ok(())
    }
}

/// The job object that a program runs in, with all that it starts. Windows ends them when the
/// last handle goes away, even if Argus is killed.
#[derive(Debug)]
pub(super) struct Group {
    job: OwnedHandle,
    /// The console that it runs in, if that is its own.
    console: Option<PseudoConsole>,
}

pub(super) fn start(command: &mut Command, console: Console) -> io::Result<(Child, Group)> {
    let group = Group::new()?;
    let window = match console {
        Console::Shared => 0,
        Console::Hidden => CREATE_NO_WINDOW,
    };
    // It waits until it is in the job. Otherwise it could start something outside of it.
    command.creation_flags(CREATE_SUSPENDED | CREATE_NEW_PROCESS_GROUP | window);
    let child = Child::WithPipes(command.spawn()?);
    Ok((group.begin(child)?, group))
}

/// Start a program in a terminal of its own. It shares no group with Argus, so a Ctrl+C that is
/// typed there reaches only what runs in it.
pub(super) fn start_in_terminal(
    command: Command,
    size: Size,
) -> io::Result<(Child, Group, PipeWriter, PipeReader)> {
    let mut group = Group::new()?;
    let (console, input, output) = PseudoConsole::new(size)?;
    let process = Process::start(&command, &console)?;
    group.console = Some(console);
    let child = group.begin(Child::InTerminal(process))?;
    Ok((child, group, input, output))
}

pub(super) fn pipes(
    child: &mut Child,
) -> (Option<ChildStdin>, Option<ChildStdout>, Option<ChildStderr>) {
    match child {
        Child::WithPipes(child) => (child.stdin.take(), child.stdout.take(), child.stderr.take()),
        Child::InTerminal(_) => (None, None, None),
    }
}

/// The pipes over which a program is controlled. It inherits their handles.
#[derive(Debug)]
pub(super) struct ControlPipes {
    input: PipeReader,
    output: PipeWriter,
}

impl ControlPipes {
    pub(super) fn new(input: PipeReader, output: PipeWriter) -> io::Result<Self> {
        for handle in [input.as_raw_handle(), output.as_raw_handle()] {
            // SAFETY: the handle is open.
            #[allow(unsafe_code)]
            done(unsafe {
                SetHandleInformation(handle, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT)
            })?;
        }
        Ok(Self { input, output })
    }

    /// The pipes have to live until the program runs, and no longer.
    pub(super) fn give_to(
        &self,
        command: &mut Command,
        argument: impl FnOnce(usize, usize) -> OsString,
    ) {
        command.arg(argument(
            self.input.as_raw_handle().addr(),
            self.output.as_raw_handle().addr(),
        ));
    }
}

/// Windows keeps the number of a process for it while the child here exists.
pub(super) fn exit_code(child: &mut Child) -> io::Result<Option<i64>> {
    let code = match child {
        Child::WithPipes(child) => {
            let code = child.try_wait()?.and_then(|status| status.code());
            code.map(i32::cast_unsigned)
        }
        Child::InTerminal(process) => process.exit_code()?,
    };
    Ok(code.map(i64::from))
}

pub(super) fn done(result: i32) -> io::Result<()> {
    if result == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Take over a handle that a call has just made.
pub(super) fn owned(handle: HANDLE) -> io::Result<OwnedHandle> {
    if handle.is_null() || handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the handle is open, and nobody else has it.
    #[allow(unsafe_code)]
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}

/// Let a program go on that was started suspended.
fn wake(child: &Child) -> io::Result<()> {
    // SAFETY: this takes plain numbers, and the result is checked.
    #[allow(unsafe_code)]
    let threads = owned(unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) })?;
    let mut thread = THREADENTRY32 {
        dwSize: u32::try_from(size_of::<THREADENTRY32>()).map_err(io::Error::other)?,
        ..Default::default()
    };
    let mut woken = false;
    // SAFETY: the snapshot is open, and the entry has the size that it names.
    #[allow(unsafe_code)]
    let mut more = unsafe { Thread32First(threads.as_raw_handle(), &raw mut thread) };
    while more != 0 {
        if thread.th32OwnerProcessID == child.id() {
            // SAFETY: this takes plain numbers, and the result is checked.
            #[allow(unsafe_code)]
            let handle =
                owned(unsafe { OpenThread(THREAD_SUSPEND_RESUME, 0, thread.th32ThreadID) })?;
            // SAFETY: the handle is open, and it may resume the thread.
            #[allow(unsafe_code)]
            if unsafe { ResumeThread(handle.as_raw_handle()) } == u32::MAX {
                return Err(io::Error::last_os_error());
            }
            woken = true;
        }
        // SAFETY: as above.
        #[allow(unsafe_code)]
        {
            more = unsafe { Thread32Next(threads.as_raw_handle(), &raw mut thread) };
        }
    }
    if !woken {
        return Err(io::Error::other("the program has no thread to start"));
    }
    Ok(())
}

impl Group {
    fn new() -> io::Result<Self> {
        // SAFETY: both pointers may be null. The result is checked.
        #[allow(unsafe_code)]
        let job = owned(unsafe { CreateJobObjectW(null(), null()) })?;
        let group = Self { job, console: None };
        group.limit(JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE)?;
        Ok(group)
    }

    fn limit(&self, flags: u32) -> io::Result<()> {
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = flags;
        let size = size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>();
        // SAFETY: the handle is open, and the pointer and the size are those of the limits,
        // which Windows only reads.
        #[allow(unsafe_code)]
        done(unsafe {
            SetInformationJobObject(
                self.job.as_raw_handle(),
                JobObjectExtendedLimitInformation,
                from_ref(&limits).cast(),
                u32::try_from(size).map_err(io::Error::other)?,
            )
        })
    }

    /// Take a program in that waits, and wake it.
    fn begin(&self, mut child: Child) -> io::Result<Child> {
        // SAFETY: both handles are open.
        #[allow(unsafe_code)]
        let taken =
            done(unsafe { AssignProcessToJobObject(self.job.as_raw_handle(), child.handle()) });
        if let Err(error) = taken.and_then(|()| wake(&child)) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(error);
        }
        Ok(child)
    }

    #[allow(clippy::unused_self)]
    pub(super) fn interrupt(&self, child: &Child) -> io::Result<()> {
        // SAFETY: this takes plain numbers. The child still exists, so the number is its own.
        #[allow(unsafe_code)]
        done(unsafe { GenerateConsoleCtrlEvent(CTRL_BREAK_EVENT, child.id()) })
    }

    /// Windows has no such request for every program. The end of its input is one for most, and
    /// so is that of its console.
    pub(super) fn ask_to_end(&mut self) {
        if let Some(console) = self.console.take() {
            console.close_soon();
        }
    }

    pub(super) fn end(&self) {
        // SAFETY: the handle is open.
        #[allow(unsafe_code)]
        unsafe {
            TerminateJobObject(self.job.as_raw_handle(), 1);
        }
    }

    /// The numbers of all processes in the job now. They are its own as long as they are in it.
    pub(super) fn processes(&self) -> io::Result<Vec<u32>> {
        let start = offset_of!(JOBOBJECT_BASIC_PROCESS_ID_LIST, ProcessIdList) / size_of::<usize>();
        // Two small numbers and then the list. A list of addresses has the right place for both.
        let mut answer = vec![0_usize; start + 64];
        loop {
            let size =
                u32::try_from(answer.len() * size_of::<usize>()).map_err(io::Error::other)?;
            // SAFETY: the handle is open, and the pointer and the size are those of the list.
            #[allow(unsafe_code)]
            let result = unsafe {
                QueryInformationJobObject(
                    self.job.as_raw_handle(),
                    JobObjectBasicProcessIdList,
                    answer.as_mut_ptr().cast(),
                    size,
                    null_mut(),
                )
            };
            let error = io::Error::last_os_error();
            if result != 0 {
                break;
            }
            let is_short = error.raw_os_error().map(i32::cast_unsigned) == Some(ERROR_MORE_DATA);
            if !is_short || answer.len() > 1 << 20 {
                return Err(error);
            }
            answer.resize(answer.len() * 2, 0);
        }
        // SAFETY: Windows has filled in the beginning, which is larger than this, and it has the
        // place that it needs.
        #[allow(unsafe_code)]
        let about = unsafe { &*answer.as_ptr().cast::<JOBOBJECT_BASIC_PROCESS_ID_LIST>() };
        let count = usize::try_from(about.NumberOfProcessIdsInList).map_err(io::Error::other)?;
        let all = answer.iter().skip(start).take(count);
        Ok(all
            .filter_map(|number| u32::try_from(*number).ok())
            .collect())
    }

    pub(super) fn let_go(&self) -> io::Result<()> {
        self.limit(0)
    }
}

impl Drop for Group {
    fn drop(&mut self) {
        self.ask_to_end();
    }
}
