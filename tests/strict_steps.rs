#![cfg(not(target_arch = "wasm32"))]

use rune_runtime::{
    builtins::Context,
    core::{extract_data_sources, extract_schemas, strict_steps::StrictSteps, AppState},
    rune_ast::Value,
    rune_parser::parse_rune,
    service_supervisor::{FailurePolicy, Supervisor, TaskOutcome},
};
use serde_json::json;
use std::{path::PathBuf, sync::Arc};

fn state(source: &str) -> AppState {
    let doc = parse_rune(source).unwrap();
    AppState {
        schemas: Arc::new(extract_schemas(&doc)),
        data_sources: Arc::new(extract_data_sources(&doc)),
        doc: Arc::new(doc),
        path: PathBuf::new(),
    }
}

fn sequence(source: &str) -> Vec<Value> {
    let doc = parse_rune(&format!("@Logic/test\nrun:\n{source}\n")).unwrap();
    doc.sections[0].series["run"].clone()
}

#[test]
fn compiles_complete_sequence_and_executes_with_checked_input() {
    let plan = StrictSteps::compile(&sequence(
        "    payload = parse-json message.body\n    log \"parsed {payload.id}\"",
    ))
    .unwrap();
    let mut ctx = Context::new();
    ctx.insert("message".into(), json!({"body":"{\"id\":42}"}));
    plan.execute(&state("@App\ntype = REST\n"), &mut ctx)
        .unwrap();
    assert_eq!(ctx["payload"], json!({"id": 42}));
}

#[test]
fn verify_checks_schema_and_writes_only_after_success() {
    let app = state("@Schema/Order\nid = number\nitems = [Item]\n@Schema/Item\nname = string\n");
    let plan = StrictSteps::compile(&sequence(
        "    earlier = 1\n    verify body as Order into order\n    later = 2",
    ))
    .unwrap();
    let mut ctx = Context::new();
    ctx.insert("body".into(), json!(r#"{"id":1,"items":[{"name":"x"}]}"#));
    ctx.insert("order".into(), json!("old"));
    ctx.insert("___last_exec_result___".into(), json!("last"));
    plan.execute(&app, &mut ctx).unwrap();
    assert_eq!(ctx["order"], json!({"id":1,"items":[{"name":"x"}]}));
    assert_eq!(ctx["___last_exec_result___"], "last");
    assert_eq!(ctx["later"], 2);

    for raw in ["bad", r#"{"id":1,"items":[{"name":1}]}"#] {
        let mut ctx = Context::new();
        ctx.insert("body".into(), json!(raw));
        ctx.insert("order".into(), json!("old"));
        let error = plan.execute(&app, &mut ctx).unwrap_err();
        assert_eq!(error.step, 2);
        assert!(error.message.starts_with("verify:"));
        assert_eq!(ctx["order"], "old");
        assert_eq!(ctx["earlier"], 1);
        assert!(!ctx.contains_key("later"));
    }

    let mut ctx = Context::new();
    let unknown = state("@Schema/Order\nid = number\nitems = [Missing]\n");
    assert_eq!(plan.execute(&unknown, &mut ctx).unwrap_err().step, 2);
    assert!(
        ctx.is_empty(),
        "invalid schemas must fail before earlier steps"
    );
    let readonly = state("@Values\norder = fixed\n@Schema/Order\nid = number\nitems = [Item]\n@Schema/Item\nname = string\n");
    assert_eq!(plan.execute(&readonly, &mut ctx).unwrap_err().step, 2);
    assert!(ctx.is_empty());
}

#[test]
fn malformed_verify_commands_are_rejected() {
    for statement in [
        "verify body as Order",
        "verify body as Order into target extra",
        "verify null as Order into target",
        "verify body as Order into bad.target",
        "result = verify body as Order into target",
    ] {
        assert!(
            StrictSteps::compile(&sequence(&format!("    {statement}"))).is_err(),
            "{statement}"
        );
    }
    let plan = StrictSteps::compile(&sequence("    verify = 1")).unwrap();
    let mut ctx = Context::new();
    plan.execute(&state("@App\ntype = REST\n"), &mut ctx)
        .unwrap();
    assert_eq!(ctx["verify"], 1);
}

#[test]
fn structured_assignments_share_portable_expression_semantics() {
    let plan = StrictSteps::compile(&sequence(
        "    payload = { name: config.name, values: [1, config.count + 1] }\n    items = [payload.name, payload.values]",
    ))
    .unwrap();
    let mut ctx = Context::new();
    ctx.insert("config".into(), json!({"name":"Ada","count":2}));
    plan.execute(&state("@App\ntype = REST\n"), &mut ctx)
        .unwrap();
    assert_eq!(ctx["payload"], json!({"name":"Ada","values":[1,3]}));
    assert_eq!(ctx["items"], json!(["Ada", [1, 3]]));
}

#[test]
fn structured_assignments_fail_closed_without_overwriting_target() {
    let invalid = StrictSteps::compile(&sequence(
        "    log \"not executed\"\n    result = { value: }",
    ))
    .unwrap_err();
    assert_eq!(invalid.step, 2);

    let plan = StrictSteps::compile(&sequence("    result = { value: missing.name }")).unwrap();
    let mut ctx = Context::new();
    ctx.insert("result".into(), json!("original"));
    let err = plan
        .execute(&state("@App\ntype = REST\n"), &mut ctx)
        .unwrap_err();
    assert_eq!(err.step, 1);
    assert!(err.message.contains("Unknown variable"));
    assert_eq!(ctx["result"], json!("original"));
}

#[test]
fn structured_readonly_targets_fail_preflight() {
    let plan =
        StrictSteps::compile(&sequence("    result = [1]\n    protected = { value: 2 }")).unwrap();
    let mut ctx = Context::new();
    let err = plan
        .execute(&state("@Values\nprotected = fixed\n"), &mut ctx)
        .unwrap_err();
    assert_eq!(err.step, 2);
    assert!(!ctx.contains_key("result"));
}

#[tokio::test]
async fn simple_assignments_match_rune_execution() {
    let steps = sequence(
        "    name = data.name\n    count = 42\n    enabled = true\n    empty = null\n    message = \"hello world\"\n    escaped = \"a\\nb\"",
    );
    let plan = StrictSteps::compile(&steps).unwrap();
    let mut ctx = Context::new();
    ctx.insert("data".into(), json!({"name": "Ada"}));
    let mut rune_ctx = ctx.clone();
    let app = state("@App\ntype = REST\n");
    plan.execute(&app, &mut ctx).unwrap();
    assert_eq!(
        rune_runtime::core::execute_steps_outcome(app, &steps, &mut rune_ctx).await,
        rune_runtime::core::StepOutcome::Completed
    );
    for name in ["name", "count", "enabled", "empty", "message", "escaped"] {
        assert_eq!(ctx.get(name), rune_ctx.get(name), "{name}");
    }
}

#[test]
fn simple_assignments_fail_closed_and_preserve_existing_value() {
    for source in ["missing", "item.absent"] {
        let plan = StrictSteps::compile(&sequence(&format!("    result = {source}"))).unwrap();
        let mut ctx = Context::new();
        ctx.insert("item".into(), json!({}));
        ctx.insert("result".into(), json!("before"));
        let err = plan
            .execute(&state("@App\ntype = REST\n"), &mut ctx)
            .unwrap_err();
        assert!(err.message.contains("value not found"));
        assert_eq!(ctx["result"], json!("before"));
    }
    for source in ["NaN", "inf", "1e999", "\"unterminated", "fetch"] {
        assert!(
            StrictSteps::compile(&sequence(&format!("    result = {source}"))).is_err(),
            "{source}"
        );
    }
    let plan = StrictSteps::compile(&sequence("    result = 1\n    protected = result")).unwrap();
    let mut ctx = Context::new();
    assert_eq!(
        plan.execute(&state("@Values\nprotected = fixed\n"), &mut ctx)
            .unwrap_err()
            .step,
        2
    );
    assert!(!ctx.contains_key("result"));
}

#[tokio::test]
async fn to_string_matches_rune_for_existing_values() {
    let plan = StrictSteps::compile(&sequence("    text = to-string input.value")).unwrap();
    let app = state("@App\ntype = REST\n");
    for value in [
        json!("text"),
        json!({"id": 42, "ok": true}),
        json!([1, 2]),
        json!(false),
        json!(null),
        json!(23),
    ] {
        let mut strict = Context::new();
        strict.insert("input".into(), json!({"value": value}));
        strict.insert("___last_exec_result___".into(), json!("preserved"));
        let mut regular = strict.clone();
        plan.execute(&app, &mut strict).unwrap();
        assert_eq!(
            rune_runtime::core::execute_steps_outcome(
                app.clone(),
                &sequence("    text = to-string input.value"),
                &mut regular,
            )
            .await,
            rune_runtime::core::StepOutcome::Completed
        );
        assert_eq!(strict, regular);
    }
}

#[test]
fn to_string_rejects_bad_arguments_and_missing_sources() {
    for statement in [
        "result = to-string",
        "result = to-string missing extra",
        "result = to-string \"literal\"",
        "result = to-string true",
        "result = to-string null",
        "result = to-string input[0]",
        "to-string input",
    ] {
        assert!(
            StrictSteps::compile(&sequence(&format!("    {statement}"))).is_err(),
            "{statement}"
        );
    }
    let plan = StrictSteps::compile(&sequence("    result = to-string input.value")).unwrap();
    let mut ctx = Context::new();
    ctx.insert("input".into(), json!({}));
    ctx.insert("result".into(), json!("preserved"));
    let before = ctx.clone();
    assert!(plan
        .execute(&state("@App\ntype = REST\n"), &mut ctx)
        .is_err());
    assert_eq!(ctx, before);
    let plan = StrictSteps::compile(&sequence(
        "    earlier = 1\n    protected = to-string input.value",
    ))
    .unwrap();
    let mut ctx = Context::new();
    let error = plan
        .execute(&state("@Values\nprotected = fixed\n"), &mut ctx)
        .unwrap_err();
    assert_eq!(error.step, 2);
    assert!(ctx.is_empty());
}

#[test]
fn invalid_or_unsupported_sequences_fail_before_execution() {
    for (input, step) in [
        ("    log \"would run\"\n    unknown-command", 2),
        (
            "    log \"would run\"\n    if 1 == 1:\n        log \"nested\"",
            2,
        ),
        ("    payload = parse-json missing extra", 1),
        ("    payload = parse-json message.body[0]", 1),
        ("    payload.child = parse-json message", 1),
        ("    payload += parse-json message", 1),
        ("    payload = fetch message", 1),
        ("    log unquoted", 1),
        ("    respond 200 \"ok\"", 1),
    ] {
        let err = StrictSteps::compile(&sequence(input)).unwrap_err();
        assert_eq!(err.step, step, "{input}");
    }
    assert_eq!(StrictSteps::compile(&[]).unwrap_err().step, 0);
    assert_eq!(
        StrictSteps::compile(&[Value::Number(1.0)])
            .unwrap_err()
            .step,
        1
    );
}

#[test]
fn parsing_missing_wrong_type_or_invalid_json_is_an_error() {
    let plan = StrictSteps::compile(&sequence("    payload = parse-json message.body")).unwrap();
    let state = state("@App\ntype = REST\n");
    for value in [json!({}), json!({"body": 1}), json!({"body": "{bad"})] {
        let mut ctx = Context::new();
        ctx.insert("message".into(), value);
        let err = plan.execute(&state, &mut ctx).unwrap_err();
        assert_eq!(err.step, 1);
        assert!(!ctx.contains_key("payload"));
    }
}

#[tokio::test]
async fn parse_json_forms_match_rune_for_success_and_preserve_context_on_failure() {
    for (body, initial) in [
        ("    value = parse-json", json!({"body":"{\"id\":1}"})),
        ("    parse-json", json!({"body":"[1,2]"})),
        (
            "    parse-json input.raw",
            json!({"input":{"raw":"{\"id\":3}"}}),
        ),
        (
            "    value = parse-json input.raw",
            json!({"input":{"raw":"null"}}),
        ),
    ] {
        let steps = sequence(body);
        let plan = StrictSteps::compile(&steps).unwrap();
        let mut strict: Context = serde_json::from_value(initial).unwrap();
        let mut regular = strict.clone();
        let app = state("@App\ntype = REST\n");
        plan.execute(&app, &mut strict).unwrap();
        assert_eq!(
            rune_runtime::core::execute_steps_outcome(app, &steps, &mut regular).await,
            rune_runtime::core::StepOutcome::Completed
        );
        assert_eq!(strict, regular, "{body}");
    }

    for source in [None, Some(json!(7)), Some(json!("{bad"))] {
        let plan = StrictSteps::compile(&sequence("    parse-json input")).unwrap();
        let mut ctx = Context::new();
        ctx.insert("body".into(), json!("preserve body"));
        ctx.insert("___last_exec_result___".into(), json!("preserve result"));
        if let Some(value) = source {
            ctx.insert("input".into(), value);
        }
        let before = ctx.clone();
        assert!(plan
            .execute(&state("@App\ntype = REST\n"), &mut ctx)
            .is_err());
        assert_eq!(ctx, before);
    }
}

#[test]
fn unassigned_parse_json_validates_body_target_before_any_step() {
    for statement in ["parse-json raw", "parse-json", "value = parse-json"] {
        let target = if statement.starts_with("value") {
            "value"
        } else {
            "body"
        };
        let plan =
            StrictSteps::compile(&sequence(&format!("    later = 1\n    {statement}"))).unwrap();
        let mut ctx = Context::new();
        let err = plan
            .execute(
                &state(&format!("@Values\n{target} = protected\n")),
                &mut ctx,
            )
            .unwrap_err();
        assert_eq!(err.step, 2);
        assert!(!ctx.contains_key("later"));
    }
    for statement in [
        "parse-json a b",
        "parse-json invalid[0]",
        "value = parse-json a b",
    ] {
        assert!(StrictSteps::compile(&sequence(&format!("    {statement}"))).is_err());
    }
}

#[test]
fn parse_json_rejects_readonly_implicit_last_result_before_execution() {
    for statement in ["parse-json raw", "value = parse-json raw"] {
        let plan =
            StrictSteps::compile(&sequence(&format!("    later = 1\n    {statement}"))).unwrap();
        let mut ctx = Context::new();
        let err = plan
            .execute(
                &state("@Values\n___last_exec_result___ = protected\n"),
                &mut ctx,
            )
            .unwrap_err();
        assert_eq!(err.step, 2);
        assert!(err.message.contains("___last_exec_result___"));
        assert!(ctx.is_empty());
    }
}

#[test]
fn log_rejects_readonly_implicit_last_result_before_execution() {
    let plan = StrictSteps::compile(&sequence("    earlier = 1\n    log \"message\"")).unwrap();
    let mut ctx = Context::new();
    let err = plan
        .execute(
            &state("@Values\n___last_exec_result___ = protected\n"),
            &mut ctx,
        )
        .unwrap_err();
    assert_eq!(err.step, 2);
    assert!(err.message.contains("log writes read-only"));
    assert!(ctx.is_empty());
}

#[tokio::test]
async fn legacy_parse_json_retains_noop_on_missing_and_nonstring_source() {
    for source in [None, Some(json!(42))] {
        let mut ctx = Context::new();
        ctx.insert("body".into(), json!("unchanged"));
        if let Some(value) = source {
            ctx.insert("input".into(), value);
        }
        let before = ctx.clone();
        assert_eq!(
            rune_runtime::core::execute_steps_outcome(
                state("@App\ntype = REST\n"),
                &sequence("    parse-json input"),
                &mut ctx,
            )
            .await,
            rune_runtime::core::StepOutcome::Completed
        );
        assert_eq!(ctx, before);
    }
}

#[test]
fn readonly_targets_are_rejected_before_any_context_changes() {
    let plan = StrictSteps::compile(&sequence(
        "    payload = parse-json message\n    protected = parse-json message",
    ))
    .unwrap();
    let state = state("@Values\nprotected = fixed\n");
    let mut ctx = Context::new();
    ctx.insert("message".into(), json!("{\"ok\":true}"));
    let err = plan.execute(&state, &mut ctx).unwrap_err();
    assert_eq!(err.step, 2);
    assert!(err.message.contains("read-only"));
    assert!(!ctx.contains_key("payload"));
    assert!(!ctx.contains_key("protected"));
}

#[tokio::test]
async fn supervisor_receives_strict_execution_failures() {
    let plan = StrictSteps::compile(&sequence("    payload = parse-json message")).unwrap();
    let mut supervisor = Supervisor::new();
    supervisor
        .spawn("parse", FailurePolicy::default(), |_| async move {
            let mut ctx = Context::new();
            ctx.insert("message".into(), json!("{bad"));
            plan.execute(&state("@App\ntype = REST\n"), &mut ctx)?;
            Ok(())
        })
        .unwrap();
    let event = supervisor.next_event().await;
    assert_eq!(event.policy, FailurePolicy::StopService);
    assert!(
        matches!(event.outcome, TaskOutcome::Failed(ref e) if e.to_string().contains("parse-json error"))
    );
}
