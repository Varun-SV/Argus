use std::ffi::OsString;
use std::fs::File;
use std::io::{self, PipeReader, PipeWriter};
use std::mem::forget;
use std::os::fd::{AsRawFd as _, FromRawFd as _, OwnedFd};
use std::os::unix::process::CommandExt as _;
use std::process::{ChildStderr, ChildStdin, ChildStdout, Command};
use std::thread;
use std::time::Duration;

use rustix::process::{Pid, Signal, WaitId, WaitIdOptions};
use rustix::pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt};
use rustix::termios::{InputModes, OptionalActions, Winsize};

pub(super) use std::process::Child;

use super::{Console, Size};

/// The session of a program. Its number belongs to it as long as nobody has waited for the
/// program, even when the program itself has ended.
#[derive(Debug)]
pub(super) struct Group {
    leader: Pid,
    /// It has a terminal, and a shell there gives each of its commands a group of its own.
    has_terminal: bool,
}

pub(super) fn start(command: &mut Command, _: Console) -> io::Result<(Child, Group)> {
    begin(command, false)
}

fn begin(command: &mut Command, has_terminal: bool) -> io::Result<(Child, Group)> {
    let begin = move || {
        // Without the terminal of Argus, which the program would otherwise ask for passwords.
        rustix::process::setsid()?;
        #[cfg(target_os = "linux")]
        rustix::process::set_parent_process_death_signal(Some(Signal::KILL))?;
        if has_terminal {
            rustix::process::ioctl_tiocsctty(rustix::stdio::stdin())?;
        }
        Ok(())
    };
    // SAFETY: between `fork` and `exec`, only calls that are safe in a signal handler are
    // allowed. These are plain system calls, which neither allocate nor lock.
    #[allow(unsafe_code)]
    unsafe {
        command.pre_exec(begin);
    }
    let child = spawn(command)?;
    let group = Group {
        leader: Pid::from_child(&child),
        has_terminal,
    };
    Ok((child, group))
}

/// Start a program in a terminal of its own. Both ends here are the same file.
pub(super) fn start_in_terminal(
    mut command: Command,
    size: Size,
) -> io::Result<(Child, Group, File, File)> {
    let flags = OpenptFlags::RDWR | OpenptFlags::NOCTTY;
    #[cfg(target_os = "linux")]
    let flags = flags | OpenptFlags::CLOEXEC;
    let mine = openpt(flags)?;
    // Another program with this file would keep the terminal alive.
    rustix::io::fcntl_setfd(&mine, rustix::io::FdFlags::CLOEXEC)?;
    grantpt(&mine)?;
    unlockpt(&mine)?;
    let name = ptsname(&mine, Vec::new())?;
    let name = name.to_str().map_err(io::Error::other)?;
    let options = rustix::fs::OFlags::NOCTTY.bits().cast_signed();
    let mut its = File::options();
    std::os::unix::fs::OpenOptionsExt::custom_flags(&mut its, options);
    let its = its.read(true).write(true).open(name)?;
    let mut modes = rustix::termios::tcgetattr(&its)?;
    // So that one key takes back a whole letter.
    modes.input_modes.insert(InputModes::IUTF8);
    rustix::termios::tcsetattr(&its, OptionalActions::Now, &modes)?;
    let size = Winsize {
        ws_col: size.columns,
        ws_row: size.rows,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    rustix::termios::tcsetwinsize(&its, size)?;
    command.stdin(its.try_clone()?).stdout(its.try_clone()?);
    command.stderr(its);
    let (child, group) = begin(&mut command, true)?;
    let mine = File::from(mine);
    Ok((child, group, mine.try_clone()?, mine))
}

pub(super) fn pipes(
    child: &mut Child,
) -> (Option<ChildStdin>, Option<ChildStdout>, Option<ChildStderr>) {
    (child.stdin.take(), child.stdout.take(), child.stderr.take())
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
        Ok(rustix::process::kill_process_group(self.leader, signal)?)
    }

    pub(super) fn interrupt(&self, _: &Child) -> io::Result<()> {
        self.signal(Signal::INT)
    }

    pub(super) fn ask_to_end(&self) {
        // An error means that nothing of it runs. A shell in a terminal doesn't listen to the
        // usual request, but it does when the terminal goes away.
        if self.has_terminal {
            let _ = self.signal(Signal::HUP);
        }
        let _ = self.signal(Signal::TERM);
    }

    pub(super) fn end(&self) {
        let _ = self.signal(Signal::KILL);
        if self.has_terminal {
            self.end_all();
        }
    }

    /// End every group of the session. Nobody has waited for the leader yet, so no other
    /// session has its number.
    fn end_all(&self) {
        // One that is ending can have started another one just before.
        for _ in 0..3 {
            let mut is_any = false;
            for process in processes() {
                if process != self.leader && session_of(process) == Some(self.leader) {
                    is_any |= rustix::process::kill_process(process, Signal::KILL).is_ok();
                }
            }
            if !is_any {
                return;
            }
            thread::sleep(Duration::from_millis(5));
        }
    }

    #[allow(clippy::unused_self)]
    pub(super) fn let_go(&self) -> io::Result<()> {
        Ok(())
    }
}

/// The numbers of all processes that run now.
fn processes() -> Vec<Pid> {
    let number = |text: &str| Pid::from_raw(text.trim().parse().ok()?);
    if cfg!(target_os = "linux") {
        let all = std::fs::read_dir("/proc").into_iter().flatten().flatten();
        return all
            .filter_map(|entry| number(entry.file_name().to_str()?))
            .collect();
    }
    let all = Command::new("/bin/ps").args(["-A", "-o", "pid="]).output();
    let all = all.map(|output| output.stdout).unwrap_or_default();
    let all = String::from_utf8_lossy(&all);
    // The first one starts all others, and belongs to nobody.
    let all = all.lines().filter_map(number);
    all.filter(|process| !process.is_init()).collect()
}

/// The leader of the session that a process belongs to.
#[cfg(target_os = "linux")]
fn session_of(process: Pid) -> Option<Pid> {
    // `getsid` says 0 for processes outside of a container, and that is no process.
    let path = format!("/proc/{}/stat", process.as_raw_nonzero());
    let stat = std::fs::read_to_string(path).ok()?;
    // The name of the program can have spaces and brackets in it.
    let (_, rest) = stat.rsplit_once(')')?;
    Pid::from_raw(rest.split_whitespace().nth(3)?.parse().ok()?)
}

#[cfg(not(target_os = "linux"))]
fn session_of(process: Pid) -> Option<Pid> {
    rustix::process::getsid(Some(process)).ok()
}
