//! Programs that Argus starts, and everything that they start (CLI-05).
//!
//! Each one gets a group of its own: a session on Linux and macOS, a job object on Windows.
//! So Argus can stop all of it, and never a program that isn't its own. The number of a
//! process says too little, because the system gives it to another one later.

use std::ffi::OsString;
use std::fmt;
use std::io::{self, PipeReader, PipeWriter, Read, Write};
use std::process::{ChildStderr, ChildStdin, ChildStdout, Command};
use std::thread;
use std::time::{Duration, Instant};

#[cfg(unix)]
mod unix;
#[cfg(unix)]
use unix as system;
#[cfg(windows)]
mod pseudo;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows as system;

/// Where a program of the command line runs on Windows. Elsewhere it makes no difference.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Console {
    /// In the console of Argus. Only there can it be [interrupted](Program::interrupt).
    Shared,
    /// In one that nobody sees.
    Hidden,
}

/// How many letters fit into a line of a terminal, and how many lines on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Size {
    /// Letters in a line.
    pub columns: u16,
    /// Lines.
    pub rows: u16,
}

/// A running program. When it is dropped, it is stopped with everything that it started.
#[derive(Debug)]
pub struct Program {
    child: system::Child,
    group: system::Group,
    /// Nothing of it runs any more, or it was let go.
    over: bool,
}

impl Program {
    /// Start a program. A command serves for one.
    ///
    /// On Linux it also ends when the thread that started it ends, so that nothing stays when
    /// Argus is killed.
    ///
    /// # Errors
    /// It can't be started. The kind is `NotFound` if there is no such program.
    pub fn start(mut command: Command, console: Console) -> io::Result<Self> {
        let (child, group) = system::start(&mut command, console)?;
        Ok(Self {
            child,
            group,
            over: false,
        })
    }

    /// Start a program in a terminal of its own, which nobody sees. What is written into the
    /// one end is typed there, and the other end says what it shows (CLI-04).
    ///
    /// # Errors
    /// It can't be started. The kind is `NotFound` if there is no such program, and
    /// `Unsupported` if the system has no such terminals: on Windows they came with version
    /// 1809 of Windows 10.
    pub fn start_in_terminal(
        command: Command,
        size: Size,
    ) -> io::Result<(
        Self,
        impl Write + Send + Sync + fmt::Debug + use<>,
        impl Read + Send + Sync + fmt::Debug + use<>,
    )> {
        let (child, group, input, output) = system::start_in_terminal(command, size)?;
        let program = Self {
            child,
            group,
            over: false,
        };
        Ok((program, input, output))
    }

    /// Start a program that is controlled over two more pipes, as browsers are. It reads from
    /// one and writes into the other. On Linux and macOS these are its files 3 and 4. On
    /// Windows `argument` tells it their numbers: where it reads, and where it writes.
    ///
    /// # Errors
    /// It can't be started. The kind is `NotFound` if there is no such program.
    pub fn start_controlled(
        mut command: Command,
        argument: impl FnOnce(usize, usize) -> OsString,
    ) -> io::Result<(Self, PipeWriter, PipeReader)> {
        let (its_input, input) = io::pipe()?;
        let (output, its_output) = io::pipe()?;
        let pipes = system::ControlPipes::new(its_input, its_output)?;
        pipes.give_to(&mut command, argument);
        let program = Self::start(command, Console::Hidden)?;
        Ok((program, input, output))
    }

    /// The ends of its pipes, for those that the command asked for. Once.
    pub fn pipes(&mut self) -> (Option<ChildStdin>, Option<ChildStdout>, Option<ChildStderr>) {
        system::pipes(&mut self.child)
    }

    /// With which code it ended, or `None` while it runs. A program that a signal ended has
    /// the number of the signal with a minus. On Windows the code is never negative.
    ///
    /// # Errors
    /// The system doesn't tell.
    pub fn exit_code(&mut self) -> io::Result<Option<i64>> {
        system::exit_code(&mut self.child)
    }

    /// The numbers of its processes that run now: its own and those of all that it has started.
    ///
    /// # Errors
    /// The system doesn't tell.
    #[cfg(windows)]
    pub fn processes(&self) -> io::Result<Vec<u32>> {
        self.group.processes()
    }

    /// Interrupt it, as Ctrl+C does in a terminal. On Windows it is Ctrl+Break, which ends
    /// most programs.
    ///
    /// # Errors
    /// The system refuses, as for a program in a hidden console.
    pub fn interrupt(&self) -> io::Result<()> {
        self.group.interrupt(&self.child)
    }

    /// Stop it and everything that it started. It gets this much time to end by itself.
    pub fn stop(&mut self, grace: Duration) {
        if self.over {
            return;
        }
        self.over = true;
        self.group.ask_to_end();
        let asked = Instant::now();
        while matches!(self.exit_code(), Ok(None)) && asked.elapsed() < grace {
            thread::sleep(Duration::from_millis(5));
        }
        self.group.end();
        // Without a program that runs, there is nothing to do but to forget it.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }

    /// Forget a program that has ended. What it started in the background goes on.
    pub fn let_go(mut self) {
        if matches!(self.exit_code(), Ok(Some(_))) && self.group.let_go().is_ok() {
            self.over = true;
            let _ = self.child.wait();
        }
    }
}

impl Drop for Program {
    fn drop(&mut self) {
        self.stop(Duration::ZERO);
    }
}
