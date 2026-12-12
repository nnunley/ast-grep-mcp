use ast_grep_mcp::{MatchStrictness, SearchParam};

#[test]
fn test_match_strictness_serialization() {
    // Test that MatchStrictness can be serialized/deserialized
    let strictness = MatchStrictness::Ast;
    let json = serde_json::to_string(&strictness).unwrap();
    assert_eq!(json, "\"ast\"");

    let deserialized: MatchStrictness = serde_json::from_str(&json).unwrap();
    assert_eq!(deserialized, MatchStrictness::Ast);
}

#[test]
fn test_search_param_with_strictness() {
    let param = SearchParam {
        code: "console.log('test')".to_string(),
        pattern: "console.log($ARG)".to_string(),
        language: "javascript".to_string(),
        strictness: Some(MatchStrictness::Relaxed),
        selector: None,
        context: None,
        context_before: None,
        context_after: None,
        context_lines: None,
    };

    let json = serde_json::to_string(&param).unwrap();
    assert!(json.contains("\"strictness\":\"relaxed\""));

    // Test that strictness is optional
    let param_without = SearchParam {
        code: "console.log('test')".to_string(),
        pattern: "console.log($ARG)".to_string(),
        language: "javascript".to_string(),
        strictness: None,
        selector: None,
        context: None,
        context_before: None,
        context_after: None,
        context_lines: None,
    };

    let json = serde_json::to_string(&param_without).unwrap();
    assert!(!json.contains("strictness"));
}

#[tokio::test]
async fn test_match_strictness_affects_results() {
    use ast_grep_mcp::ast_grep_service::AstGrepService;

    let service = AstGrepService::new();
    let count = |code: &str, strictness: Option<MatchStrictness>| {
        let param = SearchParam {
            code: code.to_string(),
            pattern: "foo(a)".to_string(),
            language: "javascript".to_string(),
            strictness,
            ..Default::default()
        };
        let service = &service;
        async move { service.search(param).await.unwrap().matches.len() }
    };

    // The default (smart) skips unnamed nodes such as a trailing comma; cst matches every node.
    let trailing_comma = "foo(a,)";
    assert_eq!(count(trailing_comma, None).await, 1);
    assert_eq!(count(trailing_comma, Some(MatchStrictness::Smart)).await, 1);
    assert_eq!(count(trailing_comma, Some(MatchStrictness::Cst)).await, 0);

    // Signature compares node kinds only, so a different identifier still matches.
    assert_eq!(count("foo(b)", Some(MatchStrictness::Smart)).await, 0);
    assert_eq!(count("foo(b)", Some(MatchStrictness::Signature)).await, 1);

    // ast does not skip comments; relaxed does.
    let commented = "foo(/* note */ a)";
    assert_eq!(count(commented, Some(MatchStrictness::Ast)).await, 0);
    assert_eq!(count(commented, Some(MatchStrictness::Relaxed)).await, 1);
}

#[tokio::test]
async fn test_replace_honours_strictness() {
    use ast_grep_mcp::{ReplaceParam, ast_grep_service::AstGrepService};

    let service = AstGrepService::new();
    let replace = |strictness: Option<MatchStrictness>| ReplaceParam {
        strictness,
        ..ReplaceParam::new("foo(a,)", "foo(a)", "bar()", "javascript")
    };

    // The default skips the trailing comma, so the call is rewritten.
    let result = service.replace(replace(None)).await.unwrap();
    assert_eq!(result.new_code, "bar()");

    // cst requires the comma to be in the pattern, so nothing changes.
    let result = service
        .replace(replace(Some(MatchStrictness::Cst)))
        .await
        .unwrap();
    assert_eq!(result.new_code, "foo(a,)");
}
