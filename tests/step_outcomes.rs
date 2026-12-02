use rune_runtime::{
    builtins::Context,
    core::{execute_steps_inner, execute_steps_outcome, AppState, StepOutcome},
    rune_ast::{RuneDocument, Value},
    rune_parser::parse_rune,
};
use std::{collections::HashMap, path::PathBuf, sync::Arc};

fn state() -> AppState {
    AppState {
        doc: Arc::new(RuneDocument::new(vec![])),
        schemas: Arc::new(HashMap::new()),
        data_sources: Arc::new(HashMap::new()),
        path: PathBuf::new(),
    }
}

fn steps(body: &str) -> Vec<Value> {
    let doc = parse_rune(&format!("@Logic/test\nrun:\n{body}\n")).unwrap();
    doc.sections[0].series["run"].clone()
}

#[tokio::test]
async fn distinguishes_completion_http_response_and_builtin_failure() {
    let mut context = Context::new();
    let sequence = steps("    result = 5");
    assert_eq!(
        execute_steps_outcome(state(), &sequence, &mut context).await,
        StepOutcome::Completed
    );
    assert_eq!(context["result"], 5);
    let mut context = Context::new();
    assert_eq!(
        execute_steps_inner(state(), &sequence, &mut context).await,
        Some((200, "5".to_string()))
    );

    let mut context = Context::new();
    let response = steps("    respond 500 \"deliberate\"");
    assert_eq!(
        execute_steps_outcome(state(), &response, &mut context).await,
        StepOutcome::Responded(500, "deliberate".to_string())
    );
    let mut context = Context::new();
    let failure = steps("    load-rune");
    assert_eq!(
        execute_steps_outcome(state(), &failure, &mut context).await,
        StepOutcome::Failed("missing filename".to_string())
    );
    let mut context = Context::new();
    assert_eq!(
        execute_steps_inner(state(), &failure, &mut context).await,
        Some((500, "missing filename".to_string()))
    );
}

#[tokio::test]
async fn propagates_nested_condition_failures_and_responses_without_fallthrough() {
    for (body, expected) in [
        (
            "    if 1 == 1:\n        load-rune\n    result = 1",
            StepOutcome::Failed("missing filename".to_string()),
        ),
        (
            "    if 1 == 1:\n        respond 404 \"not found\"\n    result = 1",
            StepOutcome::Responded(404, "not found".to_string()),
        ),
    ] {
        let mut context = Context::new();
        assert_eq!(
            execute_steps_outcome(state(), &steps(body), &mut context).await,
            expected
        );
        assert!(!context.contains_key("result"));
    }

    let mut context = Context::new();
    let sequence = steps("    if 1 == 1:\n        value = 2\n    result = 3");
    assert_eq!(
        execute_steps_outcome(state(), &sequence, &mut context).await,
        StepOutcome::Completed
    );
    assert!(context.contains_key("result"));
}

#[tokio::test]
async fn function_failures_propagate_and_responses_remain_values() {
    let mut context = Context::new();
    let sequence = steps("    func check load-rune\n    check\n    later = 7");
    assert_eq!(
        execute_steps_outcome(state(), &sequence, &mut context).await,
        StepOutcome::Failed("missing filename".to_string())
    );
    assert!(!context.contains_key("later"));
    let mut context = Context::new();
    assert_eq!(
        execute_steps_inner(state(), &sequence, &mut context).await,
        Some((500, "missing filename".to_string()))
    );

    let mut context = Context::new();
    let nested = steps("    func inner load-rune\n    func outer inner\n    outer\n    later = 7");
    assert_eq!(
        execute_steps_outcome(state(), &nested, &mut context).await,
        StepOutcome::Failed("missing filename".to_string())
    );
    assert!(!context.contains_key("later"));

    let mut context = Context::new();
    let sequence =
        steps("    func reply respond 404 \"missing\"\n    answer = reply\n    after = 1");
    assert_eq!(
        execute_steps_outcome(state(), &sequence, &mut context).await,
        StepOutcome::Completed
    );
    assert_eq!(context["answer"], "missing");
    assert_eq!(context["after"], 1);
}

#[tokio::test]
async fn arithmetic_propagates_builtin_failures_and_explicit_responses() {
    for body in [
        "    result = load-rune missing.rune + 1\n    later = 7",
        "    result = 1 + load-rune missing.rune\n    later = 7",
        "    if 1 == 1:\n        result = load-rune missing.rune + 1\n    later = 7",
    ] {
        let mut context = Context::new();
        let outcome = execute_steps_outcome(state(), &steps(body), &mut context).await;
        assert!(
            matches!(outcome, StepOutcome::Failed(ref message) if message.contains("load-rune")),
            "{outcome:?}"
        );
        assert!(!context.contains_key("later"));
        assert!(!context
            .keys()
            .any(|key| key.starts_with("___arith_operand_")));
    }

    let mut context = Context::new();
    let sequence = steps("    result = 1 + respond 404 \"not found\"\n    later = 7");
    assert_eq!(
        execute_steps_outcome(state(), &sequence, &mut context).await,
        StepOutcome::Responded(404, "not found".to_string())
    );
    assert!(!context.contains_key("later"));

    let mut context = Context::new();
    let sequence =
        steps("    func failure load-rune\n    result = failure value + 1\n    later = 7");
    assert_eq!(
        execute_steps_outcome(state(), &sequence, &mut context).await,
        StepOutcome::Failed("missing filename".to_string())
    );
    assert!(!context.contains_key("later"));

    let mut context = Context::new();
    let sequence = steps("    result = to-string \"words\" + 1\n    later = 7");
    assert_eq!(
        execute_steps_outcome(state(), &sequence, &mut context).await,
        StepOutcome::Failed("Arithmetic operand `to-string` did not produce a number".to_string())
    );
    assert!(!context.contains_key("later"));
}

#[tokio::test]
async fn arithmetic_probing_does_not_consume_command_arguments_or_temporary_variables() {
    let mut context = Context::new();
    let sequence = steps(
        "    result = to-string \"a + b\"\n    endpoint = to-string \"https://example.test/a-b\"",
    );
    assert_eq!(
        execute_steps_outcome(state(), &sequence, &mut context).await,
        StepOutcome::Completed
    );
    assert_eq!(context["result"], "a + b");
    assert_eq!(context["endpoint"], "https://example.test/a-b");

    let mut context = Context::new();
    context.insert(
        "___arith_operand_left_1___".to_string(),
        serde_json::json!("kept"),
    );
    let sequence = steps("    result = to-number 2 + 1");
    assert_eq!(
        execute_steps_outcome(state(), &sequence, &mut context).await,
        StepOutcome::Completed
    );
    assert_eq!(context["result"], 3);
    assert_eq!(context["___arith_operand_left_1___"], "kept");

    let sequence = steps(
        "    signed = to-number -2\n    plus = to-number -2 + 5\n    minus = plus - to-number -2",
    );
    assert_eq!(
        execute_steps_outcome(state(), &sequence, &mut context).await,
        StepOutcome::Completed
    );
    assert_eq!(context["signed"].as_f64(), Some(-2.0));
    assert_eq!(context["plus"], 3);
    assert_eq!(context["minus"], 5);
}
