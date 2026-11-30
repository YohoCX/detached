//! A scripted `pg-dev` for the tests; its databases are `dbs.json` beside its executable:
//! `list --json` prints them, `drop [--] <name>` drops one, `args …` prints its arguments as JSON,
//! `env` the names in its env, and `sleep` writes its pid to `sleep.pid` and runs until killed.

use std::path::Path;
use std::process::exit;

use serde_json::{Value, json};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let db = std::env::current_exe().unwrap().with_file_name("dbs.json");
    match args.first().map(String::as_str) {
        Some("list") if args[1..] == ["--json"] => print!("{}", read(&db)),
        Some("drop") => {
            let name = args
                .iter()
                .skip(1)
                .find(|a| *a != "--")
                .cloned()
                .unwrap_or_default();
            let mut dbs = read(&db);
            let all = dbs.as_array_mut().unwrap();
            let before = all.len();
            all.retain(|d| d["name"] != name.as_str());
            if all.len() == before {
                eprintln!("pg-dev: no database {name}");
                exit(1);
            }
            std::fs::write(&db, dbs.to_string()).unwrap();
        }
        Some("create-checkout" | "drop-checkout") => {
            let cwd = std::env::current_dir().unwrap();
            let name = cwd.file_name().unwrap().to_string_lossy();
            let mut dbs = read(&db);
            let all = dbs.as_array_mut().unwrap();
            all.retain(|d| d["name"] != name.as_ref());
            if args[0] == "create-checkout" {
                all.push(json!({"name": name}));
                println!("{}", json!({"DATABASE_NAME": name}));
            }
            std::fs::write(&db, dbs.to_string()).unwrap();
        }
        Some("tui") => {
            println!("Database console ready");
            println!(
                "Owner socket {}",
                if std::env::var_os("DETACHED_SOCKET").is_some() {
                    "present"
                } else {
                    "absent"
                }
            );
            for line in std::io::stdin().lines().map_while(Result::ok) {
                println!("received {line}");
            }
        }
        Some("args") => print!("{}", json!(args[1..])),
        Some("env") => print!(
            "{}",
            json!(
                std::env::vars_os()
                    .map(|(k, _)| k.to_string_lossy().into_owned())
                    .collect::<Vec<_>>()
            )
        ),
        Some("sleep") => {
            let part = db.with_file_name("sleep.part");
            std::fs::write(&part, std::process::id().to_string()).unwrap();
            std::fs::rename(part, db.with_file_name("sleep.pid")).unwrap();
            loop {
                std::thread::park();
            }
        }
        _ => {
            eprintln!("pg-dev: unknown command {args:?}");
            exit(2);
        }
    }
}

fn read(db: &Path) -> Value {
    std::fs::read(db).map_or(json!([]), |b| serde_json::from_slice(&b).unwrap())
}
