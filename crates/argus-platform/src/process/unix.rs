use std::ffi::OsString;
use std::fs::File;
use std::io::{self, PipeReader, PipeWriter};
use std::mem::forget;
use std::os::fd::{AsRawFd as _, FromRawFd as _, OwnedFd};
use std::os::unix::process::CommandExt as _;
use std::process::{Child, Command};
use std::thread;
use std::time::Duration;

use rustix::process::{Pid, Signal, WaitId, WaitIdOptions};

use super::Console;

/// The session of a program. Its number belongs to it as long as nobody has waited for the
/// program, even when the program itself has ended.
#[derive(Debug)]
pub(super) struct Group(Pid);

pub(super) fn start(command: &mut Command, _: Console) -> io::Result<(Child, Group)> {
    let begin = || {
        // Without the terminal of Argus, which the program would otherwise ask for passwords.
        rustix::process::setsid()?;
        #[cfg(target_os = "linux")]
        rustix::process::set_parent_process_death_signal(Some(Signal::KILL))?;
        Ok(())
    };
    // SAFETY: between `fork` and `exec`, only calls that are safe in a signal handler are
    // allowed. These are two plain system calls, which neither allocate nor lock.
    #[allow(unsafe_code)]
    unsafe {
        command.pre_exec(begin);
    }
    let child = spawn(command)?;
    let group = Group(Pid::from_child(&child));
    Ok((child, group))
}

/// The pipes over which a program is controlled. They become its files 3 and 4.
#[derive(Debug)]
pub(super) struct ControlPipes {
    input: OwnedFd,
    output: OwnedFd,
    /// Keeps 3 and 4 taken until the program runs. A file there that the system needs for the
    /// start would otherwise be overwritten.
    _taken: Vec<File>,
}

impl ControlPipes {
    pub(super) fn new(input: PipeReader, output: PipeWriter) -> io::Result<Self> {
        let mut taken = Vec::new();
        loop {
            let file = File::open("/dev/null")?;
            if file.as_raw_fd() > 4 {
                break;
            }
            taken.push(file);
        }
        // Above 4, neither can be overwritten by the other.
        let above = |file: OwnedFd| rustix::io::fcntl_dupfd_cloexec(file, 5);
        Ok(Self {
            input: above(input.into())?,
            output: above(output.into())?,
            _taken: taken,
        })
    }

    pub(super) fn give_to(self, command: &mut Command, _: impl FnOnce(usize, usize) -> OsString) {
        let give = move || {
            for (from, to) in [(&self.input, 3), (&self.output, 4)] {
                // SAFETY: whatever is open there is replaced, and only in the new process,
                // which doesn't use it. It is never closed by this name.
                #[allow(unsafe_code)]
                let mut to = unsafe { OwnedFd::from_raw_fd(to) };
                let done = rustix::io::dup2(from, &mut to);
                forget(to);
                done?;
            }
            Ok(())
        };
        // SAFETY: as in `start`. This too makes two plain system calls.
        #[allow(unsafe_code)]
        unsafe {
            command.pre_exec(give);
        }
    }
}

/// A program that was written just now can still be open for a moment, in another program that
/// is being started at the same time.
fn spawn(command: &mut Command) -> io::Result<Child> {
    for _ in 0..20 {
        match command.spawn() {
            Err(error) if error.kind() == io::ErrorKind::ExecutableFileBusy => {
                thread::sleep(Duration::from_millis(50));
            }
            spawned => return spawned,
        }
    }
    command.spawn()
}

pub(super) fn exit_code(child: &mut Child) -> io::Result<Option<i64>> {
    // It is only looked at, so that its number stays taken.
    let options = WaitIdOptions::EXITED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT;
    let status = rustix::process::waitid(WaitId::Pid(Pid::from_child(child)), options)?;
    Ok(status.and_then(|status| {
        let signal = || status.terminating_signal().map(|signal| -signal);
        status.exit_status().or_else(signal).map(i64::from)
    }))
}

impl Group {
    fn signal(&self, signal: Signal) -> io::Result<()> {
        Ok(rustix::process::kill_process_group(self.0, signal)?)
    }

    pub(super) fn interrupt(&self, _: &Child) -> io::Result<()> {
        self.signal(Signal::INT)
    }

    pub(super) fn ask_to_end(&self) {
        // An error means that nothing of it runs.
        let _ = self.signal(Signal::TERM);
    }

    pub(super) fn end(&self) {
        let _ = self.signal(Signal::KILL);
    }

    #[allow(clippy::unused_self)]
    pub(super) fn let_go(&self) -> io::Result<()> {
        Ok(())
    }
}
