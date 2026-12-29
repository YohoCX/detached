#[test]
fn an_older_hosts_stale_doc_row_still_decodes() {
    let row = r#"{"Doc":{"path":"docs/a.md","title":"a","details":{"covers":[],"newer":1,"latest":"x"}}}"#;
    assert!(matches!(
        serde_json::from_str(row),
        Ok(super::RowKind::Doc(_))
    ));
}

#[test]
fn fix_review_decodes_with_and_without_optional_range_fields() {
    let legacy: super::FixReview =
        serde_json::from_str(r#"{"branch":"fix/a","head":"abc","mergeable":true}"#).unwrap();
    assert_eq!(legacy.oldest, None);
    assert_eq!(legacy.file, None);

    let full = super::FixReview {
        branch: "fix/a".into(),
        head: "def".into(),
        mergeable: false,
        oldest: Some("abc".into()),
        file: Some("src/lib.rs".into()),
    };
    let encoded = serde_json::to_string(&full).unwrap();
    assert_eq!(
        serde_json::from_str::<super::FixReview>(&encoded).unwrap(),
        full
    );
}
