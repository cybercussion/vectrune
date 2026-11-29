use crate::builtins::{BuiltinResult, Context, LAST_EXEC_RESULT};
use crate::util::log;
use crate::util::LogLevel;
use serde_json::Value as JsonValue;

pub fn builtin_parse_json(
    args: &[String],
    ctx: &mut Context,
    assign_to: Option<&str>,
) -> BuiltinResult {
    parse_json(args, ctx, assign_to, false)
}

/// Parse JSON with an explicit failure for missing or non-string sources.
pub fn builtin_parse_json_checked(
    args: &[String],
    ctx: &mut Context,
    assign_to: Option<&str>,
) -> BuiltinResult {
    parse_json(args, ctx, assign_to, true)
}

fn parse_json(
    args: &[String],
    ctx: &mut Context,
    assign_to: Option<&str>,
    require_string: bool,
) -> BuiltinResult {
    let value = if args.is_empty() { "body" } else { &args[0] };

    let target = if let Some(var_name) = assign_to {
        var_name
    } else {
        "body"
    };

    // Resolve dotted paths too, so `parse-json response.body` works.
    match crate::core::resolve_path(ctx, value, None) {
        Some(JsonValue::String(s)) => match serde_json::from_str::<JsonValue>(&s) {
            Ok(v) => {
                ctx.insert(target.into(), v.clone());
                ctx.insert(LAST_EXEC_RESULT.to_string(), v);
            }
            Err(e) => {
                log(LogLevel::Error, &format!("parse-json error: {}", e));
                return BuiltinResult::Error(format!("parse-json error: {}", e));
            }
        },
        _ if require_string => {
            return BuiltinResult::Error("parse-json source must resolve to a string".to_string());
        }
        _ => {}
    }
    BuiltinResult::Ok
}
