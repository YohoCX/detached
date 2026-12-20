use super::*;

fn first_field<'d, 'a>(doc: &'d Document<'a>) -> &'d Field<'a> {
    let Definition::Operation(Operation::Query(q)) = &doc.definitions[0] else {
        panic!("expected query");
    };
    let Selection::Field(f) = &q.selection_set[0] else {
        panic!("expected field");
    };
    f
}

#[test]
fn parses_literals_escapes_comments_and_commas() {
    let q = concat!(
        "\u{FEFF}# leading comment\r\n",
        "query ReadIt {\r\n",
        "  a: f(",
        r#"s: "hi\n\t\"\\\/\b\f\r\u0041\uD83D\uDE00", "#,
        r#"i: -42, z: 0, fl: -3.5e+2, t: true, f: false, n: null, e: OPENED, "#,
        r#"l: [1, "x", [true]], o: { k: 1, nested: { b: null } }"#,
        ") { id, name }\r\n",
        "} # trailing comment",
    );
    let doc = parse_query(q).unwrap();
    let field = first_field(&doc);
    assert_eq!(field.position, Pos { line: 3, column: 3 });
    assert_eq!(field.alias, Some("a"));
    assert_eq!(field.name, "f");
    assert_eq!(
        field.arguments,
        vec![
            ("s", Value::String("hi\n\t\"\\/\u{8}\u{c}\rA😀".into())),
            ("i", Value::Int(-42)),
            ("z", Value::Int(0)),
            ("fl", Value::Float(-350.0)),
            ("t", Value::Boolean(true)),
            ("f", Value::Boolean(false)),
            ("n", Value::Null),
            ("e", Value::Enum("OPENED")),
            (
                "l",
                Value::List(vec![
                    Value::Int(1),
                    Value::String("x".into()),
                    Value::List(vec![Value::Boolean(true)]),
                ])
            ),
            (
                "o",
                Value::Object(vec![
                    ("k", Value::Int(1)),
                    ("nested", Value::Object(vec![("b", Value::Null)])),
                ])
            ),
        ]
    );
    assert_eq!(field.selection_set.len(), 2);
}

#[test]
fn parses_rejected_subset_constructs_for_validator() {
    let doc = parse_query("{ ...F } fragment F on Query { schema }").unwrap();
    assert_eq!(doc.definitions.len(), 2);
    assert!(matches!(doc.definitions[1], Definition::Fragment));

    let doc = parse_query("{ w { ... on W { a } ... { b } } }").unwrap();
    let f = first_field(&doc);
    assert!(matches!(f.selection_set[0], Selection::InlineFragment(_)));
    assert!(matches!(f.selection_set[1], Selection::InlineFragment(_)));

    let doc = parse_query("query Q($p: [String!] = [\"a\"]) @dir { r(p: $p) }").unwrap();
    let Definition::Operation(Operation::Query(q)) = &doc.definitions[0] else {
        panic!("expected query");
    };
    assert!(q.has_variables && q.has_directives);
    let Selection::Field(r) = &q.selection_set[0] else {
        panic!("expected field");
    };
    assert_eq!(r.arguments, vec![("p", Value::Variable("p"))]);

    assert!(matches!(
        parse_query("mutation { a }").unwrap().definitions[0],
        Definition::Operation(Operation::Mutation)
    ));
    assert!(matches!(
        parse_query("subscription { a }").unwrap().definitions[0],
        Definition::Operation(Operation::Subscription)
    ));
    assert!(first_field(&parse_query("{ schema @include(if: true) }").unwrap()).has_directives);
}

#[test]
fn parses_the_host_sdl_and_formats_types() {
    let schema = parse_schema(include_str!("../schema.graphql")).unwrap();
    let query = schema.objects.iter().find(|o| o.name == "Query").unwrap();
    let avail = query
        .fields
        .iter()
        .find(|f| f.name == "availableSearch")
        .unwrap();
    assert_eq!(avail.field_type.to_string(), "[Match!]");
    assert_eq!(avail.arguments[0].value_type.to_string(), "String!");
    let playbooks = query.fields.iter().find(|f| f.name == "playbooks").unwrap();
    assert_eq!(playbooks.field_type.to_string(), "[PlaybookInfo!]!");
    let stage = schema
        .enums
        .iter()
        .find(|e| e.name == "MissionStage")
        .unwrap();
    assert_eq!(stage.values, vec!["NEW", "DRAFT", "AGREED"]);
}

#[test]
fn reports_error_positions_and_rejects_malformed_input() {
    let err = parse_query("{\n  a(x: 01)\n}").unwrap_err();
    assert_eq!(err.pos, Pos { line: 2, column: 8 });
    let err = parse_query("{\n  a(x: \"unterminated\n\")\n}").unwrap_err();
    assert_eq!(err.pos, Pos { line: 2, column: 8 });
    let err = parse_query("{ a(x: \"\\q\") }").unwrap_err();
    assert_eq!(err.pos, Pos { line: 1, column: 9 });

    for bad in [
        "",
        "# only comment",
        "{}",
        "{ a() }",
        "{ a(x: 1.) }",
        "{ a(x: 1e) }",
        "{ a(x: 123abc) }",
        "{ a(x: \"\\u123\") }",
        "{ a(x: \"\\uD83D\") }",
        "{ a(x: \"\\uD83D\\u0041\") }",
        "{ a(x: \"\\uDC00\") }",
        "{ . }",
        "{ .. }",
        "fragment on on Query { a }",
        "query() { a }",
    ] {
        assert!(parse_query(bad).is_err(), "{bad} should fail");
    }
    assert!(parse_schema("").is_err());
    assert!(parse_schema("type T { a: String!! }").is_err());
    assert!(parse_schema("enum E { true }").is_err());
}

#[test]
fn rejects_excessive_nesting_without_stack_overflow() {
    let deep = "{ a ".repeat(80) + &"} ".repeat(80);
    assert!(parse_query(&deep).is_err());
}
