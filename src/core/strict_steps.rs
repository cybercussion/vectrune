//! Fail-closed execution subset used by experimental background jobs.

use super::{is_value_name, resolve_path, resolve_simple_assignment, seed_values, AppState};
use crate::{
    builtins::{
        builtin::{
            coercion::builtin_to_string,
            http_fetch::builtin_fetch_like,
            logger::builtin_log,
            parse_json::builtin_parse_json_checked,
            verify::{builtin_verify, validate_schema_definition},
        },
        BuiltinResult, Context, LAST_EXEC_RESULT,
    },
    native::actions::ActionRegistry,
    object_syntax::CompiledExpression,
    rune_ast::Value,
};
use anyhow::Context as _;
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
};

/// Caller-approved action on an explicitly bound instance; not package authorization.
pub struct NativeActionDeclaration {
    pub instance: String,
    pub action: String,
}

#[derive(Debug)]
enum Operation {
    Log(String),
    ParseJson {
        target: String,
        source: String,
    },
    ToString {
        target: String,
        source: String,
    },
    Verify {
        source: String,
        schema: String,
        target: String,
    },
    FetchJson {
        target: String,
        source: String,
        options: Option<String>,
    },
    #[allow(dead_code)]
    NativeAction {
        target: String,
        instance: String,
        action: String,
        source: String,
    },
    Structured {
        target: String,
        expression: CompiledExpression,
    },
    Value {
        target: String,
        source: String,
    },
}

/// A prevalidated sequence. Its operations cannot be constructed externally.
#[derive(Debug)]
pub struct StrictSteps {
    operations: Vec<Operation>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct StrictStepError {
    pub step: usize,
    pub message: String,
}

impl fmt::Display for StrictStepError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "step {}: {}", self.step, self.message)
    }
}

impl std::error::Error for StrictStepError {}

fn error(step: usize, message: impl Into<String>) -> StrictStepError {
    StrictStepError {
        step,
        message: message.into(),
    }
}

fn identifier(text: &str) -> bool {
    let mut chars = text.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn path(text: &str) -> bool {
    !text.is_empty() && text.split('.').all(identifier)
}

fn parse_source(
    parts: &mut std::str::SplitWhitespace<'_>,
    position: usize,
) -> Result<String, StrictStepError> {
    let source = parts.next().unwrap_or("body");
    if !path(source) {
        return Err(error(position, "parse-json requires a dotted source path"));
    }
    if parts.next().is_some() {
        return Err(error(
            position,
            "parse-json accepts at most one source path",
        ));
    }
    Ok(source.into())
}

impl StrictSteps {
    /// Validate every step before any operation runs.
    ///
    /// Validate the supported operations. Other commands and blocks fail closed.
    pub fn compile(steps: &[Value]) -> Result<Self, StrictStepError> {
        Self::compile_with_native_actions(steps, &[])
    }

    /// Compile with an explicit caller-supplied allowlist of action/instance pairs.
    /// This does not load or authorize any extension.
    pub fn compile_with_native_actions(
        steps: &[Value],
        allowed: &[NativeActionDeclaration],
    ) -> Result<Self, StrictStepError> {
        let mut pairs = BTreeSet::new();
        for entry in allowed {
            let Some((namespace, action)) = entry.action.split_once('.') else {
                return Err(error(0, "invalid native action declaration"));
            };
            if !identifier(&entry.instance)
                || !crate::native::actions::component(namespace)
                || !crate::native::actions::component(action)
                || crate::builtins::is_builtin(&entry.action)
                || !pairs.insert((&entry.instance, &entry.action))
            {
                return Err(error(0, "invalid or duplicate native action declaration"));
            }
        }
        let mut operations = Vec::with_capacity(steps.len());
        for (index, step) in steps.iter().enumerate() {
            let position = index + 1;
            let Value::String(step) = step else {
                return Err(error(
                    position,
                    "nested blocks and non-string steps are not supported",
                ));
            };
            let step = step.trim();
            if let Some(message) = step.strip_prefix("log ") {
                let message: String = serde_json::from_str(message.trim())
                    .map_err(|_| error(position, "log requires one JSON-quoted string"))?;
                operations.push(Operation::Log(message));
            } else if step.split_whitespace().next() == Some("verify")
                && super::find_assignment_equals(step).is_none()
            {
                let parts: Vec<_> = step.split_whitespace().collect();
                if parts.len() != 6
                    || parts[2] != "as"
                    || parts[4] != "into"
                    || !path(parts[1])
                    || matches!(parts[1], "true" | "false" | "null")
                    || !identifier(parts[3])
                    || !identifier(parts[5])
                {
                    return Err(error(
                        position,
                        "verify requires `verify source as Schema into target`",
                    ));
                }
                operations.push(Operation::Verify {
                    source: parts[1].into(),
                    schema: parts[3].into(),
                    target: parts[5].into(),
                });
            } else if step
                .strip_prefix("parse-json")
                .is_some_and(|tail| tail.is_empty() || tail.starts_with(char::is_whitespace))
            {
                let mut parts = step.split_whitespace();
                parts.next();
                operations.push(Operation::ParseJson {
                    target: "body".into(),
                    source: parse_source(&mut parts, position)?,
                });
            } else if let Some((target, expression)) = step.split_once('=') {
                let target = target.trim();
                if !identifier(target) {
                    return Err(error(
                        position,
                        "assignment target must be a simple identifier",
                    ));
                }
                let expression = expression.trim();
                if expression.starts_with('{') || expression.starts_with('[') {
                    let expression =
                        CompiledExpression::compile(expression).map_err(|message| {
                            error(position, format!("invalid object expression: {message}"))
                        })?;
                    operations.push(Operation::Structured {
                        target: target.into(),
                        expression,
                    });
                    continue;
                }
                let mut parts = expression.split_whitespace();
                if let Some(action) = parts.next() {
                    if let Some(instance) = parts.next() {
                        if allowed
                            .iter()
                            .any(|entry| entry.action == action && entry.instance == instance)
                        {
                            let source = parts
                                .next()
                                .filter(|s| path(s) && !matches!(*s, "true" | "false" | "null"))
                                .ok_or_else(|| {
                                    error(position, "native action requires a dotted input path")
                                })?;
                            if parts.next().is_some() {
                                return Err(error(position, "unsupported native action arguments"));
                            }
                            operations.push(Operation::NativeAction {
                                target: target.into(),
                                instance: instance.into(),
                                action: action.into(),
                                source: source.into(),
                            });
                            continue;
                        }
                    }
                }
                let mut parts = expression.split_whitespace();
                if parts.next() == Some("parse-json") {
                    operations.push(Operation::ParseJson {
                        target: target.into(),
                        source: parse_source(&mut parts, position)?,
                    });
                    continue;
                }
                let mut parts = expression.split_whitespace();
                if parts.next() == Some("fetch-json") {
                    let source = parts
                        .next()
                        .filter(|s| path(s) && !matches!(*s, "true" | "false" | "null"))
                        .ok_or_else(|| error(position, "fetch-json requires a dotted URL path"))?;
                    let options = match parts.next() {
                        None => None,
                        Some("options") => {
                            let name = parts
                                .next()
                                .filter(|s| path(s) && !matches!(*s, "true" | "false" | "null"))
                                .ok_or_else(|| {
                                    error(position, "fetch-json options requires a dotted path")
                                })?;
                            if parts.next().is_some() {
                                return Err(error(position, "unsupported fetch-json arguments"));
                            }
                            Some(name.into())
                        }
                        _ => return Err(error(position, "unsupported fetch-json arguments")),
                    };
                    operations.push(Operation::FetchJson {
                        target: target.into(),
                        source: source.into(),
                        options,
                    });
                    continue;
                }
                let mut parts = expression.split_whitespace();
                if parts.next() == Some("to-string") {
                    let source = parts
                        .next()
                        .filter(|source| {
                            path(source) && !matches!(*source, "true" | "false" | "null")
                        })
                        .ok_or_else(|| {
                            error(position, "to-string requires one dotted source path")
                        })?;
                    if parts.next().is_some() {
                        return Err(error(position, "to-string requires one dotted source path"));
                    }
                    operations.push(Operation::ToString {
                        target: target.into(),
                        source: source.into(),
                    });
                    continue;
                }
                let quoted = expression.starts_with('"')
                    && serde_json::from_str::<String>(expression).is_ok();
                let parsed_number = expression.parse::<f64>();
                if parsed_number
                    .as_ref()
                    .is_ok_and(|number| !number.is_finite())
                {
                    return Err(error(position, "numeric literal must be finite"));
                }
                let number = parsed_number.is_ok();
                let reference = path(expression) && !crate::builtins::is_builtin(expression);
                if !quoted && !number && !reference {
                    return Err(error(position, "unsupported assignment expression"));
                }
                operations.push(Operation::Value {
                    target: target.into(),
                    source: expression.into(),
                });
            } else {
                return Err(error(position, "unsupported strict step"));
            }
        }
        if operations.is_empty() {
            return Err(error(0, "at least one step is required"));
        }
        Ok(Self { operations })
    }

    /// Validate every explicit and implicit write against read-only values.
    pub fn validate_state(&self, state: &AppState) -> Result<(), StrictStepError> {
        for (index, op) in self.operations.iter().enumerate() {
            if let Operation::Verify { schema, .. } = op {
                validate_schema_definition(schema, &state.schemas)
                    .map_err(|message| error(index + 1, message))?;
            }
            if matches!(
                op,
                Operation::ParseJson { .. } | Operation::Log(_) | Operation::FetchJson { .. }
            ) && is_value_name(&state.doc, LAST_EXEC_RESULT)
            {
                let operation = if matches!(op, Operation::Log(_)) {
                    "log"
                } else if matches!(op, Operation::FetchJson { .. }) {
                    "fetch-json"
                } else {
                    "parse-json"
                };
                return Err(error(
                    index + 1,
                    format!("{operation} writes read-only @Values name {LAST_EXEC_RESULT}"),
                ));
            }
            if let Operation::ParseJson { target, .. }
            | Operation::ToString { target, .. }
            | Operation::Verify { target, .. }
            | Operation::FetchJson { target, .. }
            | Operation::NativeAction { target, .. }
            | Operation::Structured { target, .. }
            | Operation::Value { target, .. } = op
            {
                if is_value_name(&state.doc, target) {
                    return Err(error(index + 1, "assignment target is read-only"));
                }
            }
        }
        Ok(())
    }

    /// Execute against a caller-owned context. Changes before a later failure
    /// are not rolled back; logging and other side effects are not atomic.
    pub fn execute(&self, state: &AppState, ctx: &mut Context) -> Result<(), StrictStepError> {
        self.validate_state(state)?;
        if let Some(index) = self.operations.iter().position(|op| {
            matches!(
                op,
                Operation::FetchJson { .. } | Operation::NativeAction { .. }
            )
        }) {
            return Err(error(
                index + 1,
                "operation requires asynchronous execution",
            ));
        }
        seed_values(&state.doc, ctx);
        for (index, op) in self.operations.iter().enumerate() {
            Self::execute_sync_step(op, index + 1, state, ctx)?;
        }
        Ok(())
    }

    /// Execute supported operations asynchronously, preserving earlier effects on failure.
    pub async fn execute_async(
        &self,
        state: &AppState,
        ctx: &mut Context,
    ) -> Result<(), StrictStepError> {
        if let Some(index) = self
            .operations
            .iter()
            .position(|op| matches!(op, Operation::NativeAction { .. }))
        {
            return Err(error(index + 1, "native action requires explicit bindings"));
        }
        if !self
            .operations
            .iter()
            .any(|op| matches!(op, Operation::FetchJson { .. }))
        {
            return self.execute(state, ctx);
        }
        self.validate_state(state)?;
        seed_values(&state.doc, ctx);
        for (index, op) in self.operations.iter().enumerate() {
            let position = index + 1;
            if let Operation::FetchJson {
                target,
                source,
                options,
            } = op
            {
                let mut args = vec![source.clone()];
                if let Some(options) = options {
                    args.extend(["options".to_owned(), options.clone()]);
                }
                match builtin_fetch_like("fetch-json", &args, ctx, state, Some(target)).await {
                    BuiltinResult::Ok => {}
                    BuiltinResult::Error(message) | BuiltinResult::Respond(_, message) => {
                        return Err(error(position, message));
                    }
                }
            } else {
                Self::execute_sync_step(op, position, state, ctx)?;
            }
        }
        Ok(())
    }

    /// Execute with explicitly supplied, already attached registries.
    /// All action bindings and writable targets are preflighted before any step runs.
    /// Native errors retain their typed source inside the returned `anyhow::Error`.
    #[allow(dead_code)]
    pub async fn execute_with_native_actions(
        &self,
        state: &AppState,
        ctx: &mut Context,
        bindings: &BTreeMap<String, &ActionRegistry>,
    ) -> anyhow::Result<()> {
        self.validate_state(state)?;
        for (index, op) in self.operations.iter().enumerate() {
            if let Operation::NativeAction {
                instance, action, ..
            } = op
            {
                let registry = bindings.get(instance).ok_or_else(|| {
                    error(
                        index + 1,
                        format!("no native action binding for `{instance}`"),
                    )
                })?;
                registry.validate_action(action).with_context(|| {
                    format!("step {}: native action binding unavailable", index + 1)
                })?;
            }
        }
        seed_values(&state.doc, ctx);
        for (index, op) in self.operations.iter().enumerate() {
            let position = index + 1;
            match op {
                Operation::NativeAction {
                    target,
                    instance,
                    action,
                    source,
                } => {
                    let input = resolve_path(ctx, source, None)
                        .ok_or_else(|| error(position, format!("value not found: {source}")))?;
                    let result = bindings[instance]
                        .invoke(action, input)
                        .await
                        .with_context(|| format!("step {position}: native action failed"))?;
                    ctx.insert(target.clone(), result);
                }
                Operation::FetchJson {
                    target,
                    source,
                    options,
                } => {
                    let mut args = vec![source.clone()];
                    if let Some(options) = options {
                        args.extend(["options".to_owned(), options.clone()]);
                    }
                    match builtin_fetch_like("fetch-json", &args, ctx, state, Some(target)).await {
                        BuiltinResult::Ok => {}
                        BuiltinResult::Error(message) | BuiltinResult::Respond(_, message) => {
                            return Err(error(position, message).into());
                        }
                    }
                }
                _ => Self::execute_sync_step(op, position, state, ctx)?,
            }
        }
        Ok(())
    }

    fn execute_sync_step(
        op: &Operation,
        position: usize,
        state: &AppState,
        ctx: &mut Context,
    ) -> Result<(), StrictStepError> {
        let result = match op {
            Operation::Log(message) => builtin_log(std::slice::from_ref(message), ctx),
            Operation::ParseJson { target, source } => {
                builtin_parse_json_checked(std::slice::from_ref(source), ctx, Some(target))
            }
            Operation::ToString { target, source } => {
                if resolve_path(ctx, source, None).is_none() {
                    return Err(error(position, format!("value not found: {source}")));
                }
                builtin_to_string(std::slice::from_ref(source), Some(target), ctx)
            }
            Operation::Verify {
                source,
                schema,
                target,
            } => {
                let args = [
                    source.clone(),
                    "as".into(),
                    schema.clone(),
                    "into".into(),
                    target.clone(),
                ];
                match builtin_verify(&args, ctx, state) {
                    BuiltinResult::Ok => BuiltinResult::Ok,
                    BuiltinResult::Error(message) | BuiltinResult::Respond(_, message) => {
                        return Err(error(position, message));
                    }
                }
            }
            Operation::Structured { target, expression } => {
                let value = expression
                    .evaluate(&|name| resolve_path(ctx, name, None))
                    .map_err(|message| {
                        error(position, format!("invalid object expression: {message}"))
                    })?;
                ctx.insert(target.clone(), value);
                BuiltinResult::Ok
            }
            Operation::Value { target, source } => {
                let value = resolve_simple_assignment(ctx, source)
                    .ok_or_else(|| error(position, format!("value not found: {source}")))?;
                ctx.insert(target.clone(), value);
                BuiltinResult::Ok
            }
            Operation::FetchJson { .. } => {
                return Err(error(
                    position,
                    "fetch-json requires asynchronous execution",
                ))
            }
            Operation::NativeAction { .. } => {
                return Err(error(position, "native action requires explicit bindings"))
            }
        };
        match result {
            BuiltinResult::Ok => {}
            BuiltinResult::Error(message) => return Err(error(position, message)),
            BuiltinResult::Respond(_, _) => {
                return Err(error(position, "unexpected response from strict operation"))
            }
        }
        Ok(())
    }
}
