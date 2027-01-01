use std::io;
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
