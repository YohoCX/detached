//! A scripted hook binary for tests: `record <log> [reply]` appends stdin JSON to `<log>` and
//! prints `<reply>` (as file contents when it exists, else literally); `sleep` blocks until killed.

use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::exit;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("record") => {
            let mut input = String::new();
            let _ = std::io::stdin().read_to_string(&mut input);
            if let Some(log) = args.get(1) {
                let mut f = OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(PathBuf::from(log))
                    .unwrap();
                // One write: concurrent hooks append to the same file, and writeln! may split a line.
                f.write_all(format!("{}\n", input.trim()).as_bytes())
                    .unwrap();
            }
            if let Some(reply) = args.get(2) {
                match fs::read_to_string(reply) {
                    Ok(text) => print!("{text}"),
                    Err(_) => print!("{reply}"),
                }
            }
        }
        Some("sleep") => loop {
            std::thread::park();
        },
        Some("gate") => {
            let dir = PathBuf::from(args.get(1).unwrap());
            let release = PathBuf::from(args.get(2).unwrap());
            let marker = dir.join(std::process::id().to_string());
            fs::write(&marker, "").unwrap();
            while !release.exists() {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            let _ = fs::remove_file(&marker);
        }
        _ => {
            eprintln!("fake-hook: unknown command {args:?}");
            exit(2);
        }
    }
}
