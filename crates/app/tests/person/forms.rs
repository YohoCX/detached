//! What a plugin shows: files with marks to run and forms to fill in, and tables.

use std::env::{consts::EXE_SUFFIX, join_paths, split_paths};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::PathBuf;

use detached_core::git::testutil::Sandbox;
use detached_core::plugins::{self, Scope};
use detached_core::testutil;
use gpui_kit::{Modifiers, point, px};

use crate::common;
use crate::hand::{Look, Person, Place, everywhere};

const FORM: &str = "form
run Get a token
# Every other step needs it.
POST {{host}}/oauth/token
id: {{client_id}}
password: {{client_secret}}
sets auth
run Create the run
PUT {{host}}/runs
Authorization: {{auth}}
code json
1
2
3
4
5
6
7
8
9
10
end
run Read the run
GET {{host}}/runs/{{import}}
Authorization: {{auth}}
";

/// The plugin of `toml`, on, whose program has a name and is here.
fn installs(sb: &Sandbox, name: &str, program: (&str, PathBuf), toml: &str) {
    let bin = sb.path("bin");
    if !bin.exists() {
        fs::create_dir(&bin).unwrap();
        let to = bin.join(format!("{}{EXE_SUFFIX}", program.0));
        fs::copy(program.1, to).unwrap();
        let old = sb.state.env().path.clone();
        let all = join_paths([bin].into_iter().chain(split_paths(&old))).unwrap();
        sb.state.env.write().unwrap().path = all.into_string().unwrap();
    }
    let at = sb.path("src").join(name);
    let head = format!(
        "detached = 3\nid = \"{}\"\nname = \"{name}\"\n",
        name.to_lowercase()
    );
    common::write(&at, [("plugin.toml", head + toml)]);
    let plugin = plugins::install(&sb.state, &at, &Scope::Global).unwrap();
    plugins::set_on(&sb.state, &plugin, true).unwrap();
    plugins::accept(&sb.state, &plugin).unwrap();
}

/// The plugin `name`, which reads `.demo` files and keeps private ones under Requests.
fn plugin(sb: &Sandbox, name: &str) {
    let toml = format!(
        "[[files]]\nextensions = [\"demo\"]\n\
         run = [\"fake-files\", \"--tag\", \"{name}\"]\nprivate = \"Requests\"\n"
    );
    installs(sb, name, ("fake-files", testutil::fake_files()), &toml);
}

/// `text` as a file of `api`, with an environment `dev` that has a `host`.
fn seed(sb: &Sandbox, text: &str) {
    let api = common::pushed(sb, "api");
    let dev = r#"{"dev": {"host": "https://dev.test"}}"#;
    common::write(&api, [("flow.demo", text), ("http-client.env.json", dev)]);
    plugin(sb, "Demo");
}

fn opens(me: &mut Person) {
    me.goes_to("Repositories");
    me.press("api");
    me.press("flow.demo");
}

everywhere!(a_mark_runs_and_its_result_opens, |place| {
    let text = "run hello\nrun hang\nwarn careful\n";
    let me = &mut Person::at(place, |sb| seed(sb, text));
    opens(me);
    me.sees("careful");
    me.press("Demo: hello");
    me.press_tab("Meta");
    me.finds_written("pid");
    me.press("Demo: hang");
    me.sees("Running…");
    me.press("Cancel");
    me.sees_no("Running…");
    // The result of the other one does not stand for it.
    me.sees_no("Meta");
    me.press("Result of");
    me.key("down");
    me.key("enter");
    me.press_tab("Host");
    me.press("Close result");

    me.press("Edit");
    me.types("run new\n");
    let result = |me: &mut Person, of: &str| {
        me.comes_to(&format!("no result of {of}"), |look| look.times(of) == 2);
    };
    me.press("Demo: hello");
    result(me, "Demo: hello");
    me.press_field("Text of the file");
    me.key("secondary-a");
    me.key("left");
    me.key("secondary-enter");
    result(me, "Demo: new");
});

everywhere!(a_run_goes_on_while_one_reads_another_file, |place| {
    let me = &mut Person::at(place, |sb| seed(sb, "run hello\nrun hang\n"));
    opens(me);
    me.press("Demo: hang");
    me.sees("Running…");
    me.press("README.md");
    me.sees_no("Running…");
    me.press_tab("flow.demo");
    me.sees("Running…");
    me.press("Demo: hello");
    me.press_tab("Meta");
    me.press("Result of");
    me.key("down");
    me.key("down");
    me.key("enter");
    me.sees("Stopped");
});

everywhere!(
    a_form_asks_for_what_is_missing_and_runs_what_it_needs,
    |place| {
        let me = &mut Person::at(place, |sb| seed(sb, FORM));
        me.sizes(1400., 1400.);
        opens(me);
        let kept = |me: &Person| {
            let file = me.sb.path("repos/api/http-client.env.json");
            fs::read_to_string(file).unwrap()
        };
        me.press("client_id, no value");
        me.sees("Only this time");
        me.sees_no("Save to");
        me.key("escape");
        me.press_by(
            "Choose an environment to fill in 4 variables",
            "Environment",
        );
        me.press("dev");
        me.sees("https://dev.test");
        me.sees_no("Choose an environment");
        me.press_by("Create the run", "Send");
        me.sees("Fill in 2 values");
        me.types("orders");
        me.key("enter");
        me.types("hunter2");
        me.sees_no("hunter2");
        me.key("enter");
        let ran = |me: &mut Person, n| {
            me.comes_to(&format!("not {n} have run"), |look| {
                look.times("200 OK, 12 ms") == n
            });
        };
        ran(me, 2);
        assert!(kept(me).contains("orders") && !kept(me).contains("hunter2"));
        me.sees("client_secret, secret");
        me.press_by("Show all 10 lines", "200 OK, 12 ms");
        me.finds_written("Get a token, Create the run");
        me.key("secondary-enter");
        // What it needs is made by now.
        me.finds_written("Get a token, Create the run, Create the run");
        me.press_tab("Variables");
        me.sees("Made by a run");

        me.press("Show all 10 lines");
        me.sees("Show less");
        me.press("import, no value");
        me.sees("Save to dev");
        me.types("seventh");
        let busy = me.has_no_free_thread();
        me.press("Only this time");
        me.cannot("Only this time");
        drop(busy);
        me.sees_no("import, no value");
        assert!(!kept(me).contains("seventh"));
    }
);

everywhere!(values_are_kept_though_the_file_is_closed_at_once, |place| {
    let me = &mut Person::at(place, |sb| seed(sb, FORM));
    me.sizes(1400., 1400.);
    opens(me);
    me.press_by(
        "Choose an environment to fill in 4 variables",
        "Environment",
    );
    me.press("dev");
    me.press_by("Create the run", "Send");
    me.sees("Fill in 2 values");
    me.types("orders");
    me.key("enter");
    me.types("hunter2");
    me.keys_at_once(&["enter", "secondary-w"]);
    me.press("flow.demo");
    me.sees("client_secret, secret");
});

everywhere!(what_another_run_makes_is_made_first, |place| {
    let text = "form\nrun Get a token\nsets auth\nrun List the runs\nAuthorization: {{auth}}\n";
    let me = &mut Person::at(place, |sb| {
        seed(sb, text);
        let api = sb.path("repos/api");
        common::write(&api, [("bad.demo", text.replace("Get", "fail to get"))]);
    });
    opens(me);
    me.press("bad.demo");
    me.press_by("List the runs", "Send");
    me.sees("401 Unauthorized");
    me.comes_to_rest();
    me.sees_no("200 OK");
    me.press("flow.demo");
    me.press("auth, made by a run");
    me.sees("Made by “Get a token”");
    me.press("Run it now");
    me.sees("200 OK, 12 ms");
    me.press("auth, made by a run");
    me.sees("auth-1");
});

everywhere!(one_of_two_plugins_reads_a_file, |place| {
    let me = &mut Person::at(place, |sb| {
        seed(sb, "run one\n");
        plugin(sb, "Other");
    });
    opens(me);
    me.sees("More than one plugin can open this file.");
    me.press("Demo");
    me.sees("Demo: one");
    me.press("File options");
    me.press("Change…");
    me.press("Other");
    me.sees("Other: one");
});

everywhere!(private_files_stand_beside_those_of_a_repository, |place| {
    let me = &mut Person::at(place, |sb| seed(sb, "run one\n"));
    opens(me);
    me.press("Requests");
    me.press("New…");
    me.types("users");
    me.press("Create");
    me.sees("users.demo");
    me.press("New…");
    me.types("users");
    me.press("Create");
    me.sees("already");
    me.press("Cancel");
    me.press_field("Text of the file");
    me.types("r");
    me.sees("Run a demo line");
    me.key("enter");
    me.finds_written("run ");
    me.sees_no("Run a demo line");
});

#[test]
fn a_plugin_reads_a_file_once_the_line_is_back() {
    let me = &mut Person::at(Place::OtherMachine, |sb| seed(sb, "run one\n"));
    opens(me);
    me.sees("Demo: one");
    me.press("README.md");
    me.sees("hello");
    me.loses_the_line();
    me.press("flow.demo");
    me.comes_to_rest();
    me.has_the_line_again();
    me.sees("Demo: one");
    me.press("Edit");
    me.loses_the_line();
    me.types("run two\n");
    me.waits(2);
    me.comes_to_rest();
    me.has_the_line_again();
    me.sees("Demo: two");
}

#[test]
fn a_form_is_walked_with_the_keys_and_filled_from_its_text() {
    let text = "form\nrun One\nGET {{first}}\nrun Two\nGET {{second}}\nrun Three\nGET {{third}}\n";
    let me = &mut Person::at(Place::Here, |sb| seed(sb, text));
    me.sizes(1400., 1400.);
    opens(me);
    me.press_words("One");
    for key in ["down", "down", "up", "secondary-enter"] {
        me.key(key);
    }
    me.types("orders");
    me.key("enter");
    me.sees("second, secret");
    me.press("Edit");
    let (two, three) = (me.place_of("Two"), me.place_of("Three"));
    let under = |n: usize| three + point(px(8. * n as f32), (three.y - two.y) / 2.);
    let held = me.cx.update(|_, cx| Modifiers::secondary_key(cx));
    let asks = |me: &mut Person, n| {
        me.clicks(under(n), false);
        me.stands_still().buttons("Only this time") == 1
    };
    let name = (4..40).find(|n| {
        let mut asked = false;
        me.holding(held, |me| asked = asks(me, *n));
        asked
    });
    me.key("escape");
    assert!(!asks(me, name.unwrap()));
}

#[test]
fn a_table_is_walked_with_the_keys() {
    let me = &mut Person::at(Place::Here, |sb| {
        common::pushed(sb, "api");
        let toml = "[[tabs]]\nid = \"databases\"\ntitle = \"Databases\"\n\
                    source = [\"fake-pg\", \"list\", \"--json\"]\ncolumns = [[\"name\", \"Database\"]]\n";
        installs(sb, "Bases", ("fake-pg", testutil::fake_pg()), toml);
        // The first has nothing to show.
        let named = (1..60).map(|n| format!(r#"{{"name": "db-{n}"}}"#));
        let rows: Vec<_> = std::iter::once("{}".into()).chain(named).collect();
        common::write(
            &sb.path("bin"),
            [("dbs.json", format!("[{}]", rows.join(",")))],
        );
    });
    me.press("Search or run a command");
    me.types("Databases");
    me.key("enter");
    me.press("Database db-1");
    me.sees_no("Database db-59");
    me.key("up");
    // It is as high as the others.
    me.comes_to("the empty row is not picked", |look: &Look| {
        let next = look.called("Database db-1")[0].bounds();
        let mut all = look.things.iter().filter(|e| e.selected() == Some(true));
        all.any(|e| e.bounds().bottom() <= next.top() && e.bounds().size == next.size)
    });
    for _ in 0..59 {
        me.key("down");
    }
    me.sees("Copy selected row: Database db-59");
}

everywhere!(
    fill_keeps_long_and_referenced_values_intact_and_does_not_save_file_vars_to_env,
    |place| {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = server.local_addr().unwrap();
        let (tell, heard) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let (mut stream, _) = server.accept().unwrap();
            let mut lines = BufReader::new(stream.try_clone().unwrap());
            let mut head = String::new();
            while !head.ends_with("\r\n\r\n") && lines.read_line(&mut head).unwrap() > 0 {}
            let answer = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok";
            stream.write_all(answer).unwrap();
            tell.send(head).unwrap();
        });
        let token = "t".repeat(900);
        let env = serde_json::json!({
            "dev": {
                "host": format!("http://{}", addr),
                "endpoint": "{{host}}/check",
                "payload": token,
            }
        });
        let http = "@tag = from-file\n\n### Check\nGET {{endpoint}}\nX-Payload: {{payload}}\nX-Tag: {{tag}}\n";
        let toml = "[[files]]\nextensions = [\"http\"]\n\n[mcp]\nrun = [\"detached-http\"]\ntools = [\"requests\", \"send\", \"save\"]\n";
        let me = &mut Person::at(place, |sb| {
            let api = common::pushed(sb, "api");
            common::write(
                &api,
                [
                    ("flow.http", http),
                    ("http-client.env.json", &env.to_string()),
                ],
            );
            let bin = testutil::bin("detached-plugins-native", "detached-http");
            installs(sb, "HTTP", ("detached-http", bin), toml);
        });
        me.sizes(1400., 1400.);
        me.goes_to("Repositories");
        me.press("api");
        me.press("flow.http");
        me.press_by(
            "Choose an environment to fill in 2 variables",
            "Environment",
        );
        me.press("dev");
        me.sees("/check");
        me.press("Variables and result");

        me.press_page("payload");
        me.finds_written(&token);
        me.press("Save to dev");
        me.sees_no("Save to dev");

        me.press_page("endpoint");
        me.finds_written("{{host}}/check");
        me.press("Save to dev");
        me.sees_no("Save to dev");

        me.press_by("Check", "Send");
        me.sees("200 OK");

        let received = heard.recv().unwrap().to_ascii_lowercase();
        assert!(
            received.contains(&format!("x-payload: {token}")),
            "server received truncated payload: {received}"
        );
        let saved: serde_json::Value = serde_json::from_str(
            &fs::read_to_string(me.sb.path("repos/api/http-client.env.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(saved["dev"]["payload"], token);
        assert_eq!(saved["dev"]["endpoint"], "{{host}}/check");

        me.press_tab("Variables");
        me.press_page("tag");
        let look = me.stands_still();
        assert_eq!(
            look.buttons("Save to dev"),
            0,
            "file variable @tag must not offer saving into the environment{}",
            look.describe()
        );
        me.press("Edit in file");
        me.finds_written("@tag = from-file");
    }
);

everywhere!(
    a_form_asks_for_transitive_variables_and_runs_dependencies_in_order,
    |place| {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = server.local_addr().unwrap();
        let (tell, heard) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for _ in 0..3 {
                let Ok((mut stream, _)) = server.accept() else {
                    break;
                };
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut head = String::new();
                while !head.ends_with("\r\n\r\n") && reader.read_line(&mut head).unwrap() > 0 {}
                let len: usize = head
                    .lines()
                    .find_map(|l| {
                        let (k, v) = l.split_once(':')?;
                        k.eq_ignore_ascii_case("content-length")
                            .then(|| v.trim().parse().ok())
                            .flatten()
                    })
                    .unwrap_or(0);
                let mut body = vec![0u8; len];
                if len > 0 {
                    std::io::Read::read_exact(&mut reader, &mut body).unwrap();
                }
                let answer = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok";
                stream.write_all(answer).unwrap();
                let line = head.lines().next().unwrap_or_default().to_owned();
                tell.send((line, String::from_utf8_lossy(&body).into_owned()))
                    .unwrap();
            }
        });
        let env = serde_json::json!({
            "dev": {
                "endpoint": "{{base}}/target?t={{token}}"
            }
        });
        let http = "\
@base = http://{{host}}

### First
< {% client.global.get('flag'); %}
GET {{base}}/first?need={{step}}

> {% client.global.set('token', 'tok-1'); %}

### Step
GET {{base}}/step

> {% client.global.set('step', 'stp-1'); %}

### Target
POST {{endpoint}}
Content-Type: application/json

< ./payload.json
";
        let toml = "[[files]]\nextensions = [\"http\"]\n\n[mcp]\nrun = [\"detached-http\"]\ntools = [\"requests\", \"send\", \"save\"]\n";
        let me = &mut Person::at(place, |sb| {
            let api = common::pushed(sb, "api");
            common::write(
                &api,
                [
                    ("flow.http", http),
                    ("payload.json", r#"{"note": "{{note}}"}"#),
                    ("http-client.env.json", &env.to_string()),
                ],
            );
            let bin = testutil::bin("detached-plugins-native", "detached-http");
            installs(sb, "HTTP", ("detached-http", bin), toml);
        });
        me.sizes(1400., 1400.);
        me.goes_to("Repositories");
        me.press("api");
        me.press("flow.http");
        me.press_by(
            "Choose an environment to fill in 2 variables",
            "Environment",
        );
        me.press("dev");
        me.press_by("Target", "Send");
        me.sees("Fill in 3 values");
        for (name, value) in [
            ("host", addr.to_string()),
            ("flag", "ok".into()),
            ("note", "hi".into()),
        ] {
            me.press_field(name);
            me.types(&value);
        }
        me.press("Save to dev");
        me.comes_to("not all 3 ran", |look| look.times("200 OK") == 3);
        let got: Vec<_> = (0..3).map(|_| heard.recv().unwrap()).collect();
        assert!(got[0].0.starts_with("GET /step "), "{got:?}");
        assert!(got[1].0.starts_with("GET /first?need=stp-1 "), "{got:?}");
        assert!(got[2].0.starts_with("POST /target?t=tok-1 "), "{got:?}");
        assert_eq!(got[2].1, r#"{"note": "hi"}"#);
    }
);
