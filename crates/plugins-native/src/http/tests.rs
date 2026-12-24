use std::io::{self, BufRead, BufReader, Cursor, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::{fs, thread};

use serde_json::{Value, json};

use super::fill::{iso_utc, placeholders};
use super::parse::{Body, HttpFile, parse};
use super::read::{complete, read};
use super::run::run;
use super::script::{Source, captures};
use super::server::{Host, serve};
use super::{State, tools};

struct Dir(PathBuf);

impl Dir {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("detached-http-{}-{n}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn write(&self, name: &str, text: impl AsRef<[u8]>) -> PathBuf {
        let path = self.0.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, text).unwrap();
        path
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Fake {
    answers: Vec<Result<Value, String>>,
    /// What came to `host/send`, or was written.
    sent: Vec<Value>,
    private: Vec<(String, PathBuf)>,
}

impl Fake {
    fn new(answers: impl IntoIterator<Item = Result<Value, String>>) -> Self {
        let mut answers: Vec<_> = answers.into_iter().collect();
        answers.reverse();
        Self {
            answers,
            sent: Vec::new(),
            private: Vec::new(),
        }
    }
}

impl Host for Fake {
    fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        match method {
            "host/environments" => Ok(json!({"environments": [
                {"name": "dev", "values": {"host": "dev.test", "base": "https://{{host}}/v1", "both": "plain"},
                 "secrets": ["key", "both"]},
                {"name": "prod", "values": {"host": "prod.test"}, "secrets": []},
            ]})),
            "host/send" => {
                self.sent.push(params);
                self.answers.pop().expect("an answer")
            }
            "host/private/list" => {
                let files = self.private.iter();
                let files = files.map(|(name, path)| json!({"name": name, "path": path}));
                Ok(json!({"files": files.collect::<Vec<_>>()}))
            }
            "host/private/write" => {
                self.sent.push(params);
                Ok(json!({"path": "/store/x.http"}))
            }
            _ => panic!("the plugin asked for {method}"),
        }
    }
}

fn answer(status: u16, body: &str) -> Result<Value, String> {
    Ok(json!({
        "status": status, "reason": if status == 200 { "OK" } else { "" }, "url": "", "ms": 340,
        "headers": [["Content-Type", "text/plain"], ["X-Id", "7"]],
        "body": body, "base64": false, "cut": false,
    }))
}

/// Runs the request at `mark` in the environment `dev`.
fn run_at(
    state: &mut State,
    host: &mut Fake,
    path: &Path,
    text: &str,
    mark: usize,
) -> Result<Value, String> {
    let params = json!({"path": path, "text": text, "mark": mark, "environment": "dev"});
    run(state, host, &params)
}

/// What Detached is asked to send for the only request of `text`.
fn sent(text: &str) -> Value {
    let mut host = Fake::new([answer(200, "")]);
    run_at(
        &mut State::default(),
        &mut host,
        Path::new("/none/a.http"),
        text,
        1,
    )
    .unwrap();
    host.sent.remove(0)
}

fn problems(file: &HttpFile) -> Vec<(usize, bool, &str)> {
    file.problems
        .iter()
        .map(|p| {
            (
                p.line,
                p.error,
                p.text.split(['`', ';']).next().unwrap().trim(),
            )
        })
        .collect()
}

const SAMPLE: &str = r##"@host = https://api.example.com
// The sign in
@api={{host}}/v1

### Sign in
# @name login
# @timeout 5
// @no-redirect
POST {{api}}/token HTTP/1.1
Content-Type: application/json
# a comment among the headers
X-Time: 10:30

{
  "user": "{{user}}",

  "note": "# not a ### comment"
}

> {%
  // keep it
  client.global.set("token", response.body.data["access token"][0]);
  client.global.set('code', response.status);
%}

### Список
{{api}}/items HTTP/1.1
    ?page=1
    // a comment
    &size=20
Accept: */*
###
PUT {{api}}/file

< ./data/file.bin

# about the next one
###
GET {{api}}

# about nothing"##;

#[test]
fn reads_the_format() {
    let crlf = format!("\u{feff}{}", SAMPLE.replace('\n', "\r\n"));
    for text in [SAMPLE, &crlf] {
        let file = parse(text);
        assert_eq!(problems(&file), []);
        assert_eq!(file.variables["api"], (3, "{{host}}/v1".into()));
        let [login, list, put, last] = &file.requests[..] else {
            panic!("{:?}", file.requests);
        };
        assert_eq!((login.title().as_str(), login.line), ("login", 9));
        assert_eq!((&*login.method, &*login.url()), ("POST", "{{api}}/token"));
        let header = |line, name: &str, value: &str| (line, name.to_owned(), value.to_owned());
        assert_eq!(
            login.headers,
            [
                header(10, "Content-Type", "application/json"),
                header(12, "X-Time", "10:30"),
            ]
        );
        let Body::Text(body) = &login.body else {
            panic!("{:?}", login.body);
        };
        assert_eq!((body.len(), body[0].0), (5, 14));
        assert_eq!(body[3].1, "  \"note\": \"# not a ### comment\"");
        assert_eq!((login.timeout_ms, login.redirects), (Some(5000), false));
        assert_eq!(
            login.captures,
            [
                ("token".into(), Source::Body("/data/access token/0".into())),
                ("code".into(), Source::Status),
            ]
        );
        assert_eq!((list.title().as_str(), &*list.method), ("Список", "GET"));
        assert_eq!(list.url(), "{{api}}/items?page=1&size=20");
        assert_eq!((list.timeout_ms, list.redirects), (None, true));
        assert_eq!(put.title(), "PUT /file");
        assert_eq!(put.body, Body::File(35, "./data/file.bin".into()));
        assert_eq!(
            (last.title().as_str(), &last.body),
            ("GET {{api}}", &Body::None)
        );
    }
}

#[test]
fn names_what_is_wrong_and_goes_on() {
    let file = parse(
        "@no value\n# @timeout soon\nGET http://a.example/users\nnot a header\n{\"a\": 1}\n\n<root>\n> quoted\n>> ./out.json\n<> old.json\n\
         ###\nGET\n###\nGRPC a.example/Call\n###\nPOST http://b.example\n\ntext\n< ./part\n### only a title\n\
         ###\n< {%\nrequest.variables.set('a', 1)\n%}\nGET http://c.example\n\n> ./check.js\n###\nGET http://d.example\n\n> {% never closed",
    );
    assert_eq!(
        problems(&file),
        [
            (1, true, "A variable is written"),
            (2, true, "A timeout is written"),
            (4, true, "A header is written"),
            (5, true, "A header is written"),
            (9, false, "Saving a response to a file is not supported"),
            (12, true, "The request has no URL"),
            (14, true, "Only HTTP requests are supported"),
            (19, true, "A file is sent only as the whole body, by"),
            (22, false, "A script before a request is not supported"),
            (27, false, "Only"),
            (31, false, "Only"),
        ]
    );
    let titles: Vec<_> = file.requests.iter().map(|r| r.title()).collect();
    assert_eq!(titles, ["GET /users", "POST /", "GET /", "GET /"]);
    assert_eq!(file.requests[0].headers, []);
    assert!(parse("").requests.is_empty());
}

#[test]
fn understands_only_what_it_can_keep() {
    let kept =
        |script: &str| captures(script).map(|found| found.into_iter().map(|c| c.1).collect());
    let set = |value: &str| kept(&format!("client.global.set ( 'a', {value} )"));
    let body = |at: &str| Some(vec![Source::Body(at.into())]);
    assert_eq!(set("response.body"), body(""));
    assert_eq!(set("response.body.a[0]['b/c'].d"), body("/a/0/b~1c/d"));
    assert_eq!(
        kept(
            "client.global.set('a', response.status) /* and */ client.global.set('b', response.headers.valueOf(\"ETag\"));"
        ),
        Some(vec![Source::Status, Source::Header("ETag".into())])
    );
    for other in [
        "'1'",
        "response.body[i]",
        "response.body.a.trim()",
        "response.statusText",
        "response.body.a + 1",
    ] {
        assert_eq!(set(other), None, "{other}");
    }
    assert_eq!(kept("client.test('ok', function() {})"), None);
    assert_eq!(kept(" // nothing"), None);
}

#[test]
fn fills_names_and_leaves_secrets_to_detached() {
    let sent = sent(
        "POST {{base}}/{{ key }}?at={{$timestamp}}\nX-Key: Bearer {{auth}}\nX-Both: {{both}}\n\n{\"a\":{\"b\":{{n}}}}\n###\n@auth = {{key}}\n@n = 5\n",
    );
    let url = sent["url"].as_str().unwrap();
    assert!(url.starts_with("https://dev.test/v1/{{key}}?at=1"), "{url}");
    let headers = json!([["X-Key", "Bearer {{key}}"], ["X-Both", "{{both}}"]]);
    assert_eq!(sent["headers"], headers);
    assert_eq!(sent["body"], "{\"a\":{\"b\":5}}");
    assert_eq!(sent["environment"], "dev");
    assert_eq!(sent["redirects"], true);
    assert!(sent.get("timeout_ms").is_none());

    assert_eq!(iso_utc(0), "1970-01-01T00:00:00Z");
    for seconds in [1_709_209_845, 1_735_689_599, 4_107_542_400] {
        let read = crate::parse_rfc3339(&iso_utc(seconds));
        assert_eq!(read, Some(seconds as i64));
    }
    let names = |text| {
        placeholders(text)
            .into_iter()
            .map(|p| p.1)
            .collect::<Vec<_>>()
    };
    assert_eq!(names(r#"{"a":{"b":{}}}{{{x}}}{{ y }}{{}}{{z"#), ["x", "y"]);
}

#[test]
fn builtins_differ_each_time() {
    let sent =
        sent("GET a.test\nA: {{$uuid}}\nB: {{$uuid}}\nC: {{$randomInt}}\nD: {{$isoTimestamp}}\n");
    let value = |at: usize| sent["headers"][at][1].as_str().unwrap();
    let parts: Vec<_> = value(0).split('-').map(str::len).collect();
    assert_eq!(parts, [8, 4, 4, 4, 12]);
    assert_eq!(&value(0)[14..15], "4");
    assert_ne!(value(0), value(1));
    assert!(value(2).parse::<u32>().unwrap() < 1000);
    assert!(crate::parse_rfc3339(value(3)).is_some());
}

#[test]
fn sends_bodies_as_their_type_wants() {
    let form = sent(
        "POST localhost:8080/x\r\nContent-Type: application/x-www-form-urlencoded\r\n\r\nname = {{host}} &\r\n  b = 2&c=3",
    );
    assert_eq!(form["url"], "http://localhost:8080/x");
    assert_eq!(form["body"], "name=dev.test&b=2&c=3");
    let parts = sent(
        "POST http://a.test\nContent-Type: multipart/form-data; boundary=x\n\n--x\n\n1\n--x--\n",
    );
    assert_eq!(parts["body"], "--x\r\n\r\n1\r\n--x--");
    assert_eq!(sent("POST http://a.test\n\na\n\nb\n\n")["body"], "a\n\nb");
}

#[test]
fn stops_with_words_before_it_sends() {
    let mut state = State::default();
    let mut host = Fake::new([]);
    let mut stop = |text: &str, environment: Value| {
        let params =
            json!({"path": "/none/a.http", "text": text, "mark": 1, "environment": environment});
        run(&mut state, &mut host, &params).unwrap_err()
    };
    assert_eq!(
        stop(
            "GET http://{{host}}\nA: {{nope}}\n\n{{a}}\n###\n@a = {{b}}\n@b = {{a}}",
            json!("dev")
        ),
        "Line 2: Unknown variable `nope`\nLine 7: Variable `a` refers to itself"
    );
    assert_eq!(
        stop("GET http://{{host}}", Value::Null),
        "Line 1: Unknown variable `host`\nChoose an environment: dev, prod"
    );
    assert_eq!(
        stop("GET http://a.test", json!("x")),
        "There is no environment `x`"
    );
    let lost_body = stop("POST http://a.test\n{\"a\": 1}", Value::Null);
    assert!(
        lost_body.starts_with("Line 2: A header is written"),
        "{lost_body}"
    );
    assert_eq!(stop("GET\n", Value::Null), "Line 1: The request has no URL");
    assert_eq!(stop("\n\n", Value::Null), "Line 1 has no request");
}

#[test]
fn keeps_values_for_the_next_requests_of_the_repository() {
    let dir = Dir::new();
    let private = dir.write("main/.git/detached/local/login.http", "");
    dir.write("main/.git/worktrees/fix/HEAD", "");
    let gitdir = dir.0.join("main/.git/worktrees/fix");
    dir.write("fix/.git", format!("gitdir: {}\n", gitdir.display()));
    let worktree = dir.write("fix/api/users.http", "");

    let login = "POST http://a.test\n\n> {%\n client.global.set('token', response.body.t[0]);\n client.global.set('id', response.headers.valueOf('x-id'));\n%}";
    let mut state = State::default();
    let mut host = Fake::new([
        answer(200, r#"{"t": ["abc"]}"#),
        answer(200, ""),
        answer(200, "{}"),
        answer(200, r#"{"t": ["⟦key⟧"]}"#),
    ]);
    let mut run = |path: &Path, text: &str| run_at(&mut state, &mut host, path, text, 1);
    assert_eq!(run(&private, login).unwrap()["state"], "good");
    let users = "GET http://a.test/{{token}}/{{id}}";
    run(&worktree, users).unwrap();
    let other = run(Path::new("/none/a.http"), users).unwrap_err();
    assert!(other.contains("Unknown variable `token`"), "{other}");

    let missed = run(&worktree, login).unwrap();
    assert_eq!(missed["state"], "warns");
    assert_eq!(missed["title"], "200 OK, 340 ms, 2 B, no value for `token`");
    run(&worktree, login).unwrap();
    let hidden = run(&worktree, users).unwrap_err();
    assert!(hidden.contains("a response with a secret"), "{hidden}");
    assert_eq!(host.sent[1]["url"], "http://a.test/abc/7");
}

#[test]
fn tells_the_answer() {
    let mut image = answer(200, &format!("{}==", "A".repeat(4094))).unwrap();
    image["base64"] = json!(true);
    image["headers"] = json!([["content-type", "image/png"]]);
    let json = r#"{"z":1.10,"a":[{},[ ],"{\\\"[,:"],"k":"⟦key⟧"}"#;
    let mut host = Fake::new([
        answer(200, json),
        answer(302, ""),
        answer(304, ""),
        answer(404, "no"),
        Err("connection refused".into()),
        Ok(image),
        answer(200, &"é".repeat(5 << 19)),
    ]);
    let text =
        "###\n# @timeout 250 ms\n# @no-redirect\nPOST http://a.test\nA: {{key}}\n\nhi {{key}}\n";
    let mut state = State::default();
    let mut run = || run_at(&mut state, &mut host, Path::new("/none/a.http"), text, 4).unwrap();
    let ok = run();
    assert_eq!(
        (&ok["title"], &ok["state"]),
        (&json!("200 OK, 340 ms, 50 B"), &json!("good"))
    );
    assert_eq!(ok["parts"][0]["kind"], "json");
    let shown = "{\n  \"z\": 1.10,\n  \"a\": [\n    {},\n    [],\n    \"{\\\\\\\"[,:\"\n  ],\n  \"k\": \"⟦key⟧\"\n}";
    assert_eq!(ok["parts"][0]["text"], shown);
    assert_eq!(ok["parts"][1]["rows"][1], json!(["X-Id", "7"]));
    assert_eq!(
        ok["parts"][2]["text"],
        "POST http://a.test\nA: {{key}}\n\nhi {{key}}"
    );

    let moved = run();
    assert_eq!(
        (&moved["title"], &moved["state"]),
        (&json!("302, 340 ms, 0 B"), &json!("warns"))
    );
    assert_eq!(run()["state"], "good");
    assert_eq!(run()["state"], "bad");
    let failed = run();
    assert_eq!(
        (&failed["title"], &failed["state"]),
        (&json!("Not sent"), &json!("bad"))
    );
    assert_eq!(failed["parts"][0]["text"], "connection refused");
    assert_eq!(run()["parts"][0]["text"], "image/png, 3 KB");
    let big = run();
    assert_eq!(big["title"], "200 OK, 340 ms, 5.0 MB");
    let shown = big["parts"][0]["text"].as_str().unwrap();
    assert!(shown.ends_with("é\n… 2.0 MB of 5.0 MB"));

    assert_eq!(host.sent[0]["timeout_ms"], 250);
    assert_eq!(host.sent[0]["redirects"], false);
}

#[test]
fn a_body_file_stays_inside_the_repository() {
    let dir = Dir::new();
    dir.write("secret.txt", "secret");
    dir.write("repo/.git/HEAD", "");
    dir.write(
        "repo/data/body.json",
        "{\"k\": \"{{key}}\", \"h\": \"{{host}}\"}\n",
    );
    dir.write("repo/data/bytes", [0xff, 0xfe]);
    dir.write("repo/data/odd", "{{nope}}");
    let file = dir.write("repo/api/a.http", "");
    let mut state = State::default();
    let mut host = Fake::new([answer(200, ""), answer(200, "")]);
    let mut run = |body: &str| {
        run_at(
            &mut state,
            &mut host,
            &file,
            &format!("POST http://a.test\n\n< {body}"),
            1,
        )
    };
    run("../data/body.json").unwrap();
    let absolute = dir.0.join("repo/data/body.json");
    run(absolute.to_str().unwrap()).unwrap();

    let refused = vec![
        (
            "../../secret.txt",
            "`../../secret.txt` is outside the repository's folder",
        ),
        ("../data", "`../data` is not a file"),
        ("../data/bytes", "`../data/bytes` is not text"),
        ("../data/odd", "Unknown variable `nope`"),
        ("./missing", "`./missing` cannot be read"),
    ];
    #[cfg(unix)]
    let refused = {
        std::os::unix::fs::symlink(dir.0.join("secret.txt"), dir.0.join("repo/api/file")).unwrap();
        std::os::unix::fs::symlink(&dir.0, dir.0.join("repo/api/up")).unwrap();
        let links = vec![
            ("./file", "`./file` is outside"),
            ("./up/secret.txt", "`./up/secret.txt` is outside"),
        ];
        [refused, links].concat()
    };
    for (body, why) in refused {
        let said = run(body).unwrap_err();
        assert!(said.starts_with(&format!("Line 3: {why}")), "{said}");
    }
    assert_eq!(host.sent.len(), 2);
    assert_eq!(
        host.sent[0]["body"],
        "{\"k\": \"{{key}}\", \"h\": \"dev.test\"}\n"
    );
}

#[test]
fn reads_marks_colors_and_problems() {
    let text = "### Café\n# @timeout 5\nPOST https://é{{host}}/a HTTP/1.1\nX-Key: {{key}}{{nope}}\n\n{\"id\": {{$uuid}}, \"t\": {{later}}}\n> {% client.global.set('later', response.status) %}\n###\nGET {{host}}\n\n< ./gone\n###\n// @no-redirect\n@v = 1\nGET a.test\n> {% alert() %}";
    let mut host = Fake::new([]);
    let params = json!({"path": "/none/a.http", "text": text});
    let got = read(&State::default(), &mut host, &params).unwrap();
    assert_eq!(got["environments"], true);
    assert_eq!(
        got["marks"],
        json!([
            {"line": 3, "title": "Café"},
            {"line": 9, "title": "GET {{host}}"},
            {"line": 15, "title": "GET /"},
        ])
    );
    let problems = got["problems"].as_array().unwrap().iter();
    let problems: Vec<_> = problems
        .map(|p| (p["line"].as_u64().unwrap(), &p["level"]))
        .collect();
    let (error, warning) = (json!("error"), json!("warning"));
    assert_eq!(problems, [(4, &error), (11, &error), (16, &warning)]);

    let colors = got["colors"].as_array().unwrap();
    let on = |line: u64| -> Vec<_> {
        let of_line = colors.iter().filter(|c| c["line"] == line);
        of_line
            .map(|c| {
                (
                    c["start"].as_u64().unwrap(),
                    c["end"].as_u64().unwrap(),
                    c["kind"].as_str().unwrap(),
                )
            })
            .collect()
    };
    assert_eq!(on(1), [(0, 3, "keyword"), (3, 8, "name")]);
    assert_eq!(
        on(2),
        [(0, 2, "comment"), (2, 10, "keyword"), (10, 12, "string")]
    );
    assert_eq!(
        on(3),
        [
            (0, 4, "keyword"),
            (4, 14, "string"),
            (14, 22, "variable"),
            (22, 24, "string"),
            (24, 33, "keyword")
        ]
    );
    assert_eq!(on(4)[0], (0, 5, "name"));
    assert_eq!(on(6), [(7, 16, "variable"), (23, 32, "variable")]);
    assert_eq!(on(7)[0].2, "comment");
    assert_eq!(on(11), [(0, 1, "keyword"), (1, 8, "string")]);
    assert_eq!(on(14), [(0, 3, "variable"), (4, 6, "string")]);
}

#[test]
fn completes_names_headers_and_methods() {
    let text = "@local = 1\n\nPO\n###\nGET https://a.test\nauth\n\nbo\n###\nGET https://{{h\n###\nGET {{}}\n\n> {% client.global.set('later', response.status) %}\n";
    let mut host = Fake::new([]);
    let mut at = |line: usize, column: usize| -> Vec<(String, String)> {
        let params = json!({"path": "/none/a.http", "text": text, "line": line, "column": column});
        let got = complete(&State::default(), &mut host, &params).unwrap();
        let items = got["items"].as_array().unwrap().iter();
        let word = |v: &Value| v.as_str().unwrap().to_owned();
        items
            .map(|i| (word(&i["label"]), word(&i["insert"])))
            .collect()
    };
    let word = |label: &str, insert: &str| (label.to_owned(), insert.to_owned());
    assert_eq!(at(3, 2), [word("POST", "POST ")]);
    assert_eq!(at(6, 4), [word("Authorization", "Authorization: ")]);
    assert_eq!(at(8, 2), []);
    assert_eq!(at(10, 15), [word("host", "host}}")]);
    let all: Vec<_> = at(12, 6)
        .into_iter()
        .map(|(label, insert)| {
            assert_eq!(label, insert);
            label
        })
        .collect();
    assert_eq!(
        all,
        [
            "local",
            "later",
            "key",
            "both",
            "base",
            "host",
            "$uuid",
            "$timestamp",
            "$isoTimestamp",
            "$randomInt"
        ]
    );
    assert_eq!(at(99, 5), []);
}

fn tool(host: &mut Fake, name: &str, arguments: Value) -> Result<String, String> {
    let params = json!({"name": name, "arguments": arguments});
    let got = tools::call(&mut State::default(), host, &params);
    let text = got["content"][0]["text"].as_str().unwrap().to_owned();
    if got["isError"] == true {
        Err(text)
    } else {
        Ok(text)
    }
}

#[test]
fn agents_list_requests() {
    let dir = Dir::new();
    let git = std::process::Command::new("git")
        .args(["init", "-q"])
        .arg(&dir.0)
        .status();
    assert!(git.unwrap().success());
    let users = dir.write(
        "api/пользователи.http",
        "### List\nGET http://{{host}}/users\n###\nGET a.test/x\n",
    );
    dir.write("ignored.http", "GET a.test");
    dir.write("broken.rest", [0xff, b'\n']);
    dir.write(".gitignore", "ignored.http");
    let login = dir.write(".git/detached/local/login.http", "POST a.test/login");
    let mut host = Fake::new([]);
    host.private = vec![("login.http".into(), login.clone())];

    let private = format!("{}\n  POST /login: POST a.test/login", login.display());
    let listed = tool(&mut host, "requests", json!({"path": dir.0})).unwrap();
    let list = "  List: GET http://{{host}}/users\n  GET /x: GET a.test/x";
    assert_eq!(listed, format!("{}\n{list}\n{private}", users.display()));
    let one = tool(&mut host, "requests", json!({"path": users})).unwrap();
    assert_eq!(one, listed);
    let no_path = tool(&mut host, "requests", json!({})).unwrap();
    assert!(
        no_path.starts_with(&private) && no_path.contains("Give `path`"),
        "{no_path}"
    );
    assert!(tool(&mut host, "requests", json!({"path": dir.0.join("none")})).is_err());

    dir.write("many.rest", "GET a.test\n###\n".repeat(600));
    let many = tool(&mut host, "requests", json!({"path": dir.0})).unwrap();
    assert_eq!(many.matches("GET").count(), 2 * 500 - 1);
    assert!(many.ends_with("Only the first 500 requests are listed."));
}

#[test]
fn agents_send_and_save() {
    let dir = Dir::new();
    dir.write(".git/HEAD", "");
    let text = "### List\nGET http://{{host}}/users\nA: {{key}}\n###\nDELETE a.test/x\n";
    let file = dir.write("a.http", text);
    dir.write("body", "from a file");
    let mut host = Fake::new([
        answer(200, "x⟦key⟧"),
        answer(200, &"y".repeat(5 << 20)),
        answer(200, ""),
        Err("Access was refused".into()),
    ]);
    host.private = vec![("login.http".into(), file.clone())];

    let list = json!({"file": file, "name": "List", "environment": "dev"});
    let short = tool(&mut host, "send", list).unwrap();
    assert_eq!(
        short,
        "200 OK, 340 ms, 10 B\ncontent-type: text/plain\n\nx⟦key⟧"
    );
    assert_eq!(host.sent[0]["headers"], json!([["A", "{{key}}"]]));
    let private = json!({"file": "login", "name": "DELETE /x"});
    let long = tool(&mut host, "send", private).unwrap();
    assert!(long.len() < 21 * 1024 && long.ends_with("\n… 20 KB of 5.0 MB"));
    let with_file = "POST a.test\n\n< ./body";
    tool(&mut host, "send", json!({"text": with_file, "path": dir.0})).unwrap();
    assert_eq!(host.sent[2]["body"], "from a file");
    let failed = tool(&mut host, "send", json!({"text": "GET a.test"}));
    assert_eq!(failed, Err("Access was refused".into()));

    for (args, why) in [
        (
            json!({"file": file}),
            "2 requests fit, `name` must be the title of one. There are: List, DELETE /x",
        ),
        (
            json!({"file": "a.http"}),
            "There is no private file `a.http`",
        ),
        (json!({"text": "GET a.test", "file": file}), "Give either"),
        (json!({"text": "GET"}), "Line 1: The request has no URL"),
        (
            json!({"text": with_file}),
            "Line 3: A body from a file needs `path`",
        ),
    ] {
        let said = tool(&mut host, "send", args).unwrap_err();
        assert!(said.starts_with(why), "{said}");
    }

    host.sent.clear();
    for name in ["../a", "a/b.http", "a\\b", "C:a", "..", ".git", " "] {
        assert!(
            tool(
                &mut host,
                "save",
                json!({"name": name, "text": "GET a.test"})
            )
            .is_err(),
            "{name}"
        );
    }
    let saved = tool(
        &mut host,
        "save",
        json!({"name": "login", "text": "GET a.test"}),
    );
    assert_eq!(saved, Ok("Saved /store/x.http".into()));
    assert_eq!(
        host.sent,
        [json!({"name": "login.http", "text": "GET a.test"})]
    );
}

/// Serves `lines` and gives what the plugin wrote.
fn served(lines: &[&[u8]]) -> Vec<Value> {
    let mut out = Vec::new();
    serve(Cursor::new(lines.join(&b'\n')), &mut out);
    let lines = out.split(|&b| b == b'\n').filter(|line| !line.is_empty());
    lines
        .map(|line| serde_json::from_slice(line).unwrap())
        .collect()
}

#[test]
fn other_lines_wait_in_their_order() {
    let (input, mut to) = io::pipe().unwrap();
    let (output, from) = io::pipe().unwrap();
    let plugin = thread::spawn(move || serve(BufReader::new(input), from));
    let mut from = BufReader::new(output);
    let mut say = |msg: Value| writeln!(to, "{msg}").unwrap();
    let mut hear = || {
        let mut line = String::new();
        from.read_line(&mut line).unwrap();
        serde_json::from_str::<Value>(&line).unwrap()
    };
    say(json!({"id": 1, "method": "initialize"}));
    assert_eq!(hear()["result"]["serverInfo"]["name"], "detached-http");
    say(json!({"method": "notifications/initialized"}));
    let run =
        json!({"path": "/none/a.http", "text": "GET {{host}}", "mark": 1, "environment": "dev"});
    say(json!({"id": 2, "method": "files/run", "params": run}));
    let asked = hear();
    assert_eq!(asked["method"], "host/environments");
    say(json!({"id": asked["id"], "method": "ping"}));
    say(json!({"id": 77, "result": "an old answer"}));
    say(json!({"id": 4, "method": "nope"}));
    say(
        json!({"id": asked["id"], "result": {"environments": [{"name": "dev", "values": {"host": "a.test"}}]}}),
    );
    let send = hear();
    assert_eq!(
        (&send["method"], &send["params"]["url"]),
        (&json!("host/send"), &json!("http://a.test"))
    );
    say(json!({"id": 5, "method": "ping"}));
    say(json!({"id": send["id"], "error": {"code": 1, "message": "Cancelled"}}));

    let done = hear();
    assert_eq!(
        (&done["id"], &done["result"]["parts"][0]["text"]),
        (&json!(2), &json!("Cancelled"))
    );
    assert_eq!(hear()["id"], asked["id"]);
    let unknown = hear();
    assert_eq!(
        (&unknown["id"], &unknown["error"]["code"]),
        (&json!(4), &json!(-32601))
    );
    assert_eq!(hear()["id"], 5);
    drop(to);
    plugin.join().unwrap();
}

#[test]
fn a_broken_or_huge_line_stops_nothing() {
    let ping = br#"{"id": 9, "method": "ping"}"#;
    let huge = json!({"id": 1, "method": "files/read", "params": {"text": "GET a.test\n\n".to_owned() + &"x".repeat(9 << 20)}});
    let deep = "[".repeat(1 << 20);
    let said = served(&[
        b"{",
        b"\xff\xfe",
        deep.as_bytes(),
        b"[1]",
        b"7",
        b"",
        huge.to_string().as_bytes(),
        ping,
    ]);
    assert_eq!(said.len(), 2);
    assert_eq!(said[0]["result"]["marks"][0]["title"], "GET /");
    assert_eq!(said[1]["id"], 9);

    let send = json!({"id": 1, "method": "tools/call", "params": {"name": "send", "arguments": {"text": "GET a.test"}}});
    let send = send.to_string();
    let said = served(&[send.as_bytes(), b"{\"id\": 1, \xff", ping]);
    let text = said[1]["result"]["content"][0]["text"].as_str().unwrap();
    assert!(
        text.starts_with("Detached's answer cannot be read"),
        "{text}"
    );
    assert_eq!(said[2]["id"], 9);
    let said = served(&[send.as_bytes()]);
    assert_eq!(said[1]["result"]["content"][0]["text"], "Detached is gone");
}
