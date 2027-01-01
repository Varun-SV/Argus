//! The application in the tests of the command line. Its first argument says what it does.
#![allow(clippy::unwrap_used)] // a broken test should stop

use std::io::{BufRead as _, IsTerminal as _, Read as _, Write as _};
use std::process::{Command, Stdio, abort, exit};
use std::thread::sleep;
use std::time::Duration;
use std::{env, fs, io};

fn main() {
    let arguments: Vec<String> = env::args().skip(1).collect();
    let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
    match arguments.as_slice() {
        [] => talk(),
        ["say", texts @ ..] => texts.iter().for_each(|text| println!("<{text}>")),
        ["fail", code] => {
            println!("some output");
            eprintln!("some error");
            exit(code.parse().unwrap());
        }
        ["crash"] => abort(),
        ["raw"] => io::stdout().write_all(b"caf\xe9\r\nend").unwrap(),
        ["where"] => {
            let mut input = String::new();
            io::stdin().read_to_string(&mut input).unwrap();
            println!("{} {input:?}", env::current_dir().unwrap().display());
        }
        ["flood", bytes] => {
            let line = "x".repeat(99) + "\n";
            for _ in 0..bytes.parse::<usize>().unwrap() / line.len() {
                io::stdout().write_all(line.as_bytes()).unwrap();
            }
            println!("the end");
        }
        ["hang", file] => {
            print!("began");
            io::stdout().flush().unwrap();
            start("beat", file);
            sleep(Duration::from_secs(600));
        }
        ["terminal"] => terminal(),
        ["leave", file] => {
            start("beat", file);
            println!("left");
        }
        ["leave-a-loud-one", file] => start("shout", file),
        // Writes into the file as long as it runs. Only the second one prints something.
        [what @ ("beat" | "shout"), file] => loop {
            let mut options = fs::OpenOptions::new();
            let mut file = options.append(true).create(true).open(file).unwrap();
            file.write_all(b".").unwrap();
            if *what == "shout" {
                println!("still there");
            }
            sleep(Duration::from_millis(20));
        },
        other => panic!("{other:?}"),
    }
}

/// Start another program that goes on. Its output is that of this one.
fn start(what: &str, file: &str) {
    let mut command = Command::new(env::current_exe().unwrap());
    command.args([what, file]).stdin(Stdio::null());
    drop(command.spawn().unwrap());
}

/// Draw a menu on a screen of its own, and say what was chosen.
fn terminal() {
    let all = [
        io::stdin().is_terminal(),
        io::stdout().is_terminal(),
        io::stderr().is_terminal(),
    ];
    eprintln!("terminals: {all:?}");
    print!("\x1b]0;My menu\x07\x1b[?1049h\x1b[2J\x1b[3;5HFirst\x1b[4;5HSecond\x1b[1;1HMenu: ");
    io::stdout().flush().unwrap();
    let mut answer = String::new();
    io::stdin().read_line(&mut answer).unwrap();
    println!("\x1b[?1049lchosen: {answer:?}");
    let mut answer = String::new();
    while io::stdin().read_line(&mut answer).unwrap() > 0 {
        println!("more: {:?}", answer.trim_end());
        answer.clear();
    }
    println!("bye");
}

/// Talk to somebody until they leave.
fn talk() {
    let prompt = || {
        print!("> ");
        io::stdout().flush().unwrap();
    };
    prompt();
    let mut input = io::stdin().lock();
    loop {
        // On Windows, this isn't UTF-8 but the older encoding, as for most programs there.
        let mut line = Vec::new();
        if input.read_until(b'\n', &mut line).unwrap() == 0 {
            break;
        }
        let line = line.trim_ascii_end();
        let text = String::from_utf8_lossy(line);
        match text.split_once(' ').unwrap_or((&text, "")) {
            ("quit", code) => exit(code.parse().unwrap()),
            ("crash", _) => abort(),
            ("work", _) => {
                sleep(Duration::from_millis(900));
                eprintln!("worked");
            }
            ("sleep", _) => sleep(Duration::from_secs(600)),
            ("start", file) => start("beat", file),
            _ => {
                let answer = [b"you said \"", line, b"\"\n"].concat();
                io::stdout().write_all(&answer).unwrap();
            }
        }
        prompt();
    }
    println!("bye");
}
