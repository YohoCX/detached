use super::*;

/// What `text` gives as its last line, a value for `client.log`.
fn logged(text: &str) -> Result<String, String> {
    let (first, last) = text.rsplit_once('\n').unwrap_or(("", text));
    let script = Script::new(format!("{first}\nclient.log({last})"), (1, 0), true);
    if let Err((line, what)) = script.read {
        return Err(format!("{line}: {what}"));
    }
    let headers = [
        ("ETag", "7"),
        ("Content-Type", "application/json; charset=utf-8"),
    ];
    let headers = headers.map(|(name, value)| (name.to_owned(), value.to_owned()));
    let body = r#"{"id": 12345678901234567890, "data": {"access token": ["a", "b"], "n": null, "key": "⟦key⟧"}}"#;
    let response = Response::new(201, Some(body), headers.into());
    let around = Around {
        scope: Scope::default(),
        response: Some(&response),
    };
    let mut made = Made::default();
    match script.run(around, &mut made) {
        true => Ok(made.log.concat()),
        false => Err(made.checks.pop().and_then(|check| check.1).unwrap()),
    }
}

#[test]
fn values_are_as_in_javascript() {
    for (text, value) in [
        ("1 + 2 * 3 - -4 / 2", "9"),
        ("7 % 4 + 0.5", "3.5"),
        ("'a' + 1 + 2", "a12"),
        ("1 + 2 + 'a'", "3a"),
        ("1 < 2 && 'b' > 'a' && !(2 <= 1)", "true"),
        (
            "'1' == 1 && '1' !== 1 && null == undefined && null !== undefined",
            "true",
        ),
        ("null ?? 0 || 'x'", "x"),
        ("true ? 'a' : false ? 'b' : 'c'", "a"),
        ("`a${1 + 1}b${`${'c'}`}\\n`", "a2bc\n"),
        ("\"\\u0041\\\"\"", "A\""),
        (
            "parseInt('42px') + Number(' 1.5 ') + parseInt('ff', 16)",
            "298.5",
        ),
        ("parseInt('x') >= 0", "false"),
        (
            "' a,b '.trim().split(',').map((x, i) => x + i).join('-')",
            "a0-b1",
        ),
        (
            "[1, 2, 3].filter(function (x) { return x > 1 }).length",
            "2",
        ),
        ("[1, 2].includes(2) && 'abc'.includes('b')", "true"),
        (
            "'Bearer x'.slice(-1) + 'abc'.substring(2, 1) + 'abc'.slice(1, 2)",
            "xbb",
        ),
        (
            "'aXa'.replace('a', 'b').toLowerCase() + 'é'.toUpperCase()",
            "bxaÉ",
        ),
        (
            "'abc'.startsWith('a') && 'abc'.endsWith('c') && 'é'.length === 1",
            "true",
        ),
        (
            "JSON.stringify({b: 1, 'a': [null, 'x']})",
            r#"{"b":1,"a":[null,"x"]}"#,
        ),
        ("JSON.parse('{\"a\": {\"b\": 5}}').a['b']", "5"),
        ("response.body.id", "12345678901234567890"),
        ("response.body.data[\"access token\"][1]", "b"),
        ("response.body.data?.n?.x?.trim() === undefined", "true"),
        ("response.status + response.headers.valueOf('etag')", "2017"),
        ("response.contentType.mimeType", "application/json"),
        ("response.body.data.key !== ''", "true"),
        ("`Bearer ${response.body.data.key}`", "Bearer ⟦key⟧"),
        (
            "client.global.get('no') === null && client.global.isEmpty()",
            "true",
        ),
        (
            "const a = 1, b = x => x + a\nif (b(1) === 2) {\nconst a = 5\n}\nb(2) + a",
            "4",
        ),
        (
            "const f = (n) => {\nif (n > 1) return 'many';\nelse { return 'one' }\n}\nf(1) + f(2)",
            "onemany",
        ),
        (
            "crypto.md5().updateWithText('abc').digest().toHex()",
            "900150983cd24fb0d6963f7d28e17f72",
        ),
        (
            "crypto.sha1().updateWithText('a').updateWithText('bc').digest().toHex()",
            "a9993e364706816aba3e25717850c26c9cd0d89d",
        ),
        (
            "crypto.sha256().updateWithText('abc').digest().toBase64()",
            "ungWv48Bz+pBQUDeXa4iI7ADYaOWF3qctBD/YfIAFa0=",
        ),
        (
            "crypto.hmac.sha256().withTextSecret('key').updateWithText('The quick brown fox jumps over the lazy dog').digest().toHex()",
            "f7bc83f430538424b13298e6aa6fb143ef4d59a14946175997479dbc2d1a3cd8",
        ),
    ] {
        assert_eq!(logged(text).as_deref(), Ok(value), "{text}");
    }
}

#[test]
fn what_is_not_understood_is_named_with_its_line() {
    for (text, what) in [
        ("const a = 1\nfor (;;) {}\n1", "2: `for`"),
        ("client.exit()", "2: `client.exit`"),
        ("'a'.match(/b/)", "2: `match`"),
        ("new Date()", "2: `new`"),
        ("let i = 0\ni = 1\n1", "2: `=`"),
        ("if (true) { return 1 }\n1", "1: `return`"),
        ("(x) => y", "2: `y`"),
        ("'a", "2: `'a)`"),
        ("[1", "2: `)`"),
    ] {
        let said = logged(text).unwrap_err();
        assert_eq!(said, what, "{text}");
    }
    let before = Script::new("response.status".into(), (4, 0), false);
    assert_eq!(before.read.unwrap_err(), (4, "`response`".into()));
    let notes = Script::new(
        "client.assert(1, `HTTP ${2}`); client.global.set(`a${1}`, 1); client.global.clear('b')"
            .into(),
        (1, 0),
        true,
    );
    let notes = notes.read.unwrap();
    assert_eq!(
        notes.steps,
        ["checks “HTTP …”", "sets a variable", "clears b"]
    );
    assert!(notes.sets.is_empty());
}

#[test]
fn a_script_stops_in_words() {
    let key = "response.body.data.key";
    for (text, why) in [
        (format!("{key} === 'x'"), "the name of a secret"),
        (format!("{key} < 'x'"), "the name of a secret"),
        (format!("{key}.slice(1)"), "the name of a secret"),
        (format!("'x'.includes({key})"), "the name of a secret"),
        (
            format!("crypto.sha256().updateWithText('a' + {key})"),
            "the name of a secret",
        ),
        (
            format!("crypto.hmac.sha256().withTextSecret({key})"),
            "the name of a secret",
        ),
        ("response.body.no.id".into(), "nothing to take `id`"),
        ("'a'.map(x => x)".into(), "no `map`"),
        ("JSON.parse('{')".into(), "not JSON"),
        ("client.assert(false, 'why')".into(), "why"),
        ("const f = g => g(g)\nf(f)".into(), "this large"),
        (
            "const s = x => (x + x + x + x + x + x + x + x)\ns(s(s(s(s(s(s('a')))))))".into(),
            "this large",
        ),
        (
            format!("{}1{}", "(".repeat(100), ")".repeat(100)),
            "this large",
        ),
        (format!("1{}", " + 1".repeat(100_000)), "this large"),
    ] {
        let said = logged(&text).unwrap_err();
        assert!(said.contains(why), "{text:.80}: {said}");
    }
}
