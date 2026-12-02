use crate::builtins::{BuiltinResult, Context, LAST_EXEC_RESULT};
use crate::core::resolve_path;
use crate::memory::{init_memory_backend, MemoryBackendRef};
use crate::util::{log, LogLevel};
use serde_json::Value;
use std::borrow::Cow;
use tokio::sync::OnceCell;

static MEMORY_BACKEND: OnceCell<MemoryBackendRef> = OnceCell::const_new();
const KEY_FROM_CONTEXT: &str = "--key-from-context";

fn resolve_key<'a>(
    key: &'a str,
    from_context: bool,
    ctx: &Context,
) -> Result<Cow<'a, str>, String> {
    if !from_context {
        return Ok(Cow::Borrowed(key));
    }
    match resolve_path(ctx, key, None) {
        Some(Value::String(value)) if !value.is_empty() => Ok(Cow::Owned(value)),
        _ => Err(format!(
            "Memory key path '{key}' must resolve to a nonempty string"
        )),
    }
}

async fn get_backend() -> &'static MemoryBackendRef {
    MEMORY_BACKEND.get_or_init(|| async {
        init_memory_backend().await
    }).await
}

pub async fn builtin_clear_memory(_args: &[String], _ctx: &mut crate::builtins::Context) -> BuiltinResult {
    let backend = get_backend().await;
    backend.clear().await;
    BuiltinResult::Ok
}

pub async fn builtin_del_memory(_args: &[String], _ctx: &mut crate::builtins::Context) -> BuiltinResult {
    if _args.is_empty() {
        log(LogLevel::Error, "del-memory: missing key argument");
        return BuiltinResult::Error("missing key argument".to_string());
    }
    let backend = get_backend().await;
    backend.delete(&_args[0]).await;
    BuiltinResult::Ok
}

pub async fn builtin_set_memory(args: &[String], ctx: &mut Context) -> BuiltinResult {
    if args.is_empty() {
        log(LogLevel::Error, "set-memory: missing key argument");
        return BuiltinResult::Error("missing key argument".to_string());
    }
    let from_context = args.get(2).is_some_and(|flag| flag == KEY_FROM_CONTEXT);
    let key = match resolve_key(&args[0], from_context, ctx) {
        Ok(key) => key,
        Err(error) => return BuiltinResult::Error(error),
    };
    let value_str = if args.len() >= 2 { &args[1] } else { &args[0] };
    let value = match ctx.get(value_str) {
        Some(v) => v,
        None => &Value::String(value_str.into()),
    };
    let backend = get_backend().await;

    // Get old value for signal
    let old_value = backend.get(&key).await;

    // Set new value
    backend.set(&key, value.clone()).await;

    // NEW: Emit signal to hooks (if hook registry is available in context)
    // Note: Hook registry integration requires passing it through context or app state
    // For now, this is a placeholder that can be extended once HookRegistry
    // is integrated into the request context
    log(
        LogLevel::Debug,
        &format!(
            "set-memory: key='{}' old={:?} new={:?}",
            key,
            old_value.as_ref().map(|v| v.to_string()).unwrap_or_else(|| "null".to_string()),
            value.to_string()
        ),
    );

    ctx.insert(LAST_EXEC_RESULT.to_string(), value.clone());
    BuiltinResult::Ok
}

pub async fn builtin_get_memory(
    args: &[String],
    assign_to: Option<&str>,
    ctx: &mut Context,
) -> BuiltinResult {
    if args.is_empty() {
        log(LogLevel::Error, "get-memory: missing key argument");
        return BuiltinResult::Error("missing key argument".to_string());
    }
    let from_context = args.get(1).is_some_and(|flag| flag == KEY_FROM_CONTEXT);
    let key = match resolve_key(&args[0], from_context, ctx) {
        Ok(key) => key,
        Err(error) => return BuiltinResult::Error(error),
    };
    let backend = get_backend().await;
    match backend.get(&key).await {
        Some(value) => {
            if let Some(var_name) = assign_to {
                ctx.insert(var_name.to_string(), value.clone());
            }
            ctx.insert(LAST_EXEC_RESULT.to_string(), value.clone());
            BuiltinResult::Ok
        }
        None => {
            log(LogLevel::Warn, "get-memory: key not found");
            BuiltinResult::Ok
        }
    }
}

pub async fn set_memory(key: &str, value: Value) {
    let backend = get_backend().await;
    backend.set(key, value).await;
}

pub async fn get_memory_value(key: &str) -> Option<Value> {
    let backend = get_backend().await;
    backend.get(key).await
}
