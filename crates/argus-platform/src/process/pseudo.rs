//! Programs in a terminal that nobody sees, on Windows: a pseudo console (ConPTY).
//!
//! The standard library can't start a program in one, so this does it with the same rules for
//! the command line and the environment.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString, c_void};
use std::io::{self, PipeReader, PipeWriter};
use std::mem::{size_of, transmute};
use std::os::windows::ffi::OsStrExt as _;
use std::os::windows::io::{AsRawHandle as _, OwnedHandle};
use std::path::Path;
use std::process::Command;
use std::ptr::{from_ref, null, null_mut};
use std::thread;

use windows_sys::Win32::Foundation::{HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0};
use windows_sys::Win32::System::Console::{COORD, HPCON};
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows_sys::Win32::System::Threading::{
    CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, CreateProcessW, DeleteProcThreadAttributeList,
    EXTENDED_STARTUPINFO_PRESENT, GetExitCodeProcess, INFINITE, InitializeProcThreadAttributeList,
    PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, PROCESS_INFORMATION, STARTF_USESTDHANDLES, STARTUPINFOEXW,
    STARTUPINFOW, TerminateProcess, UpdateProcThreadAttribute, WaitForSingleObject,
};
use windows_sys::core::{HRESULT, s, w};

use super::Size;
use super::windows::{done, owned};

type Create = unsafe extern "system" fn(COORD, HANDLE, HANDLE, u32, *mut HPCON) -> HRESULT;
type Close = unsafe extern "system" fn(HPCON);

/// The console. Closing it also ends what still runs in it, sooner or later.
#[derive(Debug)]
pub(super) struct PseudoConsole {
    console: HPCON,
    close: Close,
}

impl PseudoConsole {
    /// Make one. The ends are for what is typed, and for what it shows.
    pub(super) fn new(size: Size) -> io::Result<(Self, PipeWriter, PipeReader)> {
        let (create, close) = functions().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::Unsupported,
                "a program in a terminal needs version 1809 of Windows 10, or a later one",
            )
        })?;
        let number = |number: u16| i16::try_from(number).unwrap_or(i16::MAX);
        let size = COORD {
            X: number(size.columns),
            Y: number(size.rows),
        };
        let (its_input, input) = io::pipe()?;
        let (output, its_output) = io::pipe()?;
        let mut console = 0;
        // SAFETY: the function has this form, both handles are open, and the pointer is that of
        // the value. Windows makes copies of the handles.
        #[allow(unsafe_code)]
        let result = unsafe {
            create(
                size,
                its_input.as_raw_handle(),
                its_output.as_raw_handle(),
                0,
                &raw mut console,
            )
        };
        if result < 0 {
            return Err(io::Error::from_raw_os_error(result));
        }
        Ok((Self { console, close }, input, output))
    }

    /// Close it on a thread of its own, because older versions of Windows wait until every
    /// program in it has ended. Each of them is told.
    pub(super) fn close_soon(self) {
        let closes = thread::Builder::new().name("argus-console".to_owned());
        // Without a thread it is closed here.
        let _ = closes.spawn(move || drop(self));
    }
}

impl Drop for PseudoConsole {
    fn drop(&mut self) {
        // SAFETY: the function has this form, and nobody else closes this console.
        #[allow(unsafe_code)]
        unsafe {
            (self.close)(self.console);
        }
    }
}

/// Windows has them since version 1809. Argus itself also runs on earlier ones.
fn functions() -> Option<(Create, Close)> {
    // SAFETY: both names end with a zero, and this library is always there. The functions have
    // had these forms since there are any.
    #[allow(unsafe_code)]
    unsafe {
        let library = GetModuleHandleW(w!("kernel32.dll"));
        let create = GetProcAddress(library, s!("CreatePseudoConsole"))?;
        let close = GetProcAddress(library, s!("ClosePseudoConsole"))?;
        Some((
            transmute::<unsafe extern "system" fn() -> isize, Create>(create),
            transmute::<unsafe extern "system" fn() -> isize, Close>(close),
        ))
    }
}

/// A program in a console.
#[derive(Debug)]
pub(super) struct Process {
    pub(super) handle: OwnedHandle,
    pub(super) id: u32,
}

impl Process {
    /// Start it, and let it wait until somebody wakes it.
    pub(super) fn start(command: &Command, console: &PseudoConsole) -> io::Result<Self> {
        let mut line = command_line(command)?;
        let environment = environment(command);
        let folder = command
            .get_current_dir()
            .map(|folder| wide(folder.as_ref()));
        let folder = folder.transpose()?;

        let mut size = 0;
        // SAFETY: without a list, this only tells the size that it needs.
        #[allow(unsafe_code)]
        unsafe {
            InitializeProcThreadAttributeList(null_mut(), 1, 0, &raw mut size);
        }
        // A list of addresses has the right place for whatever is in it.
        let mut list = vec![0_usize; size.div_ceil(size_of::<usize>())];
        let list = list.as_mut_ptr().cast::<c_void>();
        // SAFETY: the list has the size that Windows asked for, and is there until the end.
        #[allow(unsafe_code)]
        done(unsafe { InitializeProcThreadAttributeList(list, 1, 0, &raw mut size) })?;
        // The handles of Argus are for others. With none, a program takes those of its console.
        let about = STARTUPINFOEXW {
            StartupInfo: STARTUPINFOW {
                cb: u32::try_from(size_of::<STARTUPINFOEXW>()).map_err(io::Error::other)?,
                dwFlags: STARTF_USESTDHANDLES,
                hStdInput: INVALID_HANDLE_VALUE,
                hStdOutput: INVALID_HANDLE_VALUE,
                hStdError: INVALID_HANDLE_VALUE,
                ..Default::default()
            },
            lpAttributeList: list,
        };
        let mut process = PROCESS_INFORMATION::default();
        let flags = EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT | CREATE_SUSPENDED;
        // SAFETY: all pointers are those of values that are there during the calls, and the
        // texts end with a zero. This attribute takes the console itself and not its address.
        #[allow(unsafe_code)]
        let result = unsafe {
            let result = done(UpdateProcThreadAttribute(
                list,
                0,
                PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize,
                std::ptr::with_exposed_provenance(console.console.cast_unsigned()),
                size_of::<HPCON>(),
                null_mut(),
                null(),
            ))
            .and_then(|()| {
                done(CreateProcessW(
                    null(),
                    line.as_mut_ptr(),
                    null(),
                    null(),
                    0,
                    flags,
                    environment.as_ptr().cast(),
                    folder.as_ref().map_or(null(), Vec::as_ptr),
                    from_ref(&about).cast(),
                    &raw mut process,
                ))
            });
            DeleteProcThreadAttributeList(list);
            result
        };
        result?;
        drop(owned(process.hThread)?);
        Ok(Self {
            handle: owned(process.hProcess)?,
            id: process.dwProcessId,
        })
    }

    pub(super) fn exit_code(&self) -> io::Result<Option<u32>> {
        let mut code = 0;
        // SAFETY: the handle is open, and the pointer is that of the value.
        #[allow(unsafe_code)]
        unsafe {
            if WaitForSingleObject(self.handle.as_raw_handle(), 0) != WAIT_OBJECT_0 {
                return Ok(None);
            }
            done(GetExitCodeProcess(
                self.handle.as_raw_handle(),
                &raw mut code,
            ))?;
        }
        Ok(Some(code))
    }

    pub(super) fn end(&self) {
        // SAFETY: the handle is open.
        #[allow(unsafe_code)]
        unsafe {
            if TerminateProcess(self.handle.as_raw_handle(), 1) != 0 {
                WaitForSingleObject(self.handle.as_raw_handle(), INFINITE);
            }
        }
    }
}

/// A text as Windows wants it, with a zero at its end. So it can't have one inside.
fn wide(text: &OsStr) -> io::Result<Vec<u16>> {
    let mut wide: Vec<u16> = text.encode_wide().collect();
    if wide.contains(&0) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "a text for a program can't have a zero in it",
        ));
    }
    wide.push(0);
    Ok(wide)
}

/// The program and its arguments in one line, as programs on Windows get them.
fn command_line(command: &Command) -> io::Result<Vec<u16>> {
    let program = command.get_program();
    let extension = Path::new(program).extension().unwrap_or_default();
    let is_script = ["bat", "cmd"]
        .iter()
        .any(|name| extension.eq_ignore_ascii_case(name));
    let mut line = Vec::new();
    if !is_script {
        quote(program, true, &mut line);
        for argument in command.get_args() {
            line.push(u16::from(b' '));
            quote(argument, false, &mut line);
        }
        return wide(&from_wide(&line));
    }
    // `cmd` reads the line by rules of its own, and some letters would begin another command.
    const SPECIAL: &[u8] = b"\"%!^&|<>()\r\n";
    let is_plain = |text: &OsStr, allowed: &[u8]| {
        text.encode_wide().all(|unit| {
            let byte = u8::try_from(unit).unwrap_or(b'a');
            !SPECIAL.contains(&byte) || allowed.contains(&byte)
        })
    };
    let arguments = || command.get_args();
    if !is_plain(program, b"()&^!") || !arguments().all(|argument| is_plain(argument, b"")) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "a batch file can't get these arguments in a terminal, because Windows would read \
             more into them",
        ));
    }
    let text = |text: &str, line: &mut Vec<u16>| line.extend(text.encode_utf16());
    let system = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    let shell = Path::new(&system).join(r"System32\cmd.exe");
    quote(shell.as_os_str(), true, &mut line);
    text(" /e:ON /v:OFF /d /c \"", &mut line);
    quote(program, true, &mut line);
    for argument in arguments() {
        text(" \"", &mut line);
        line.extend(argument.encode_wide());
        text("\"", &mut line);
    }
    text("\"", &mut line);
    wide(&from_wide(&line))
}

fn from_wide(line: &[u16]) -> OsString {
    std::os::windows::ffi::OsStringExt::from_wide(line)
}

/// Write an argument so that a program reads just this one. Backslashes only count before a
/// quote.
fn quote(argument: &OsStr, always: bool, line: &mut Vec<u16>) {
    let [space, tab, quote, slash] = (*b" \t\"\\").map(u16::from);
    let units: Vec<u16> = argument.encode_wide().collect();
    let needs_quotes =
        always || units.is_empty() || units.iter().any(|unit| [space, tab].contains(unit));
    if needs_quotes {
        line.push(quote);
    }
    let mut slashes = 0;
    for unit in units {
        if unit == slash {
            slashes += 1;
        } else {
            if unit == quote {
                line.extend(std::iter::repeat_n(slash, slashes + 1));
            }
            slashes = 0;
        }
        line.push(unit);
    }
    if needs_quotes {
        line.extend(std::iter::repeat_n(slash, slashes));
        line.push(quote);
    }
}

/// All variables, each with a zero at its end, and one more zero after the last one.
fn environment(command: &Command) -> Vec<u16> {
    // Windows doesn't tell upper and lower case apart in their names.
    let key = |name: &OsStr| name.to_string_lossy().to_uppercase();
    let mut all: BTreeMap<String, (OsString, OsString)> = std::env::vars_os()
        .map(|(name, value)| (key(&name), (name, value)))
        .collect();
    for (name, value) in command.get_envs() {
        match value {
            Some(value) => all.insert(key(name), (name.to_owned(), value.to_owned())),
            None => all.remove(&key(name)),
        };
    }
    let mut block = Vec::new();
    for (name, value) in all.into_values() {
        block.extend(name.encode_wide());
        block.push(u16::from(b'='));
        block.extend(value.encode_wide());
        block.push(0);
    }
    // Without any variable there are two as well.
    if block.is_empty() {
        block.push(0);
    }
    block.push(0);
    block
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(program: &str, arguments: &[&str]) -> io::Result<String> {
        let mut command = Command::new(program);
        command.args(arguments);
        let line = command_line(&command)?;
        Ok(String::from_utf16_lossy(&line[..line.len() - 1]))
    }

    #[test]
    fn a_program_reads_the_arguments_that_it_gets() {
        for (arguments, written) in [
            (&["a", "b c", ""][..], r#""x.exe" a "b c" """#),
            (&[r#"say "hi""#], r#""x.exe" "say \"hi\"""#),
            (&[r"a\", r"b \", r#"\""#], r#""x.exe" a\ "b \\" \\\""#),
        ] {
            assert_eq!(line("x.exe", arguments).unwrap(), written);
        }
        let script = line(r"C:\a b\x.CMD", &["one two", "3"]).unwrap();
        assert!(script.ends_with(r#"cmd.exe" /e:ON /v:OFF /d /c ""C:\a b\x.CMD" "one two" "3"""#));
        for argument in ["a&b", "%PATH%", "\"", "a\nb"] {
            assert!(line("x.cmd", &[argument]).is_err(), "{argument}");
        }
        assert!(line("x.exe", &["a\0b"]).is_err());
    }
}
