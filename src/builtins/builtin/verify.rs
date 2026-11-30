use crate::builtins::{BuiltinResult, Context};
use crate::core::{is_value_name, resolve_path, AppState};
use crate::rune_ast::Value;
use serde_json::Value as JsonValue;
use std::collections::{HashMap, HashSet};

const MAX_DEPTH: usize = 64;

fn identifier(text: &str) -> bool {
    let mut chars = text.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn check_schema(
    name: &str,
    schemas: &HashMap<String, crate::rune_ast::Section>,
    visited: &mut HashSet<String>,
    depth: usize,
) -> Result<(), String> {
    if visited.contains(name) {
        return Ok(());
    }
    if depth > MAX_DEPTH {
        return Err("verify: schema nesting exceeds limit".into());
    }
    let schema = schemas
        .get(name)
        .ok_or_else(|| format!("verify: unknown schema `{name}`"))?;
    if !schema.series.is_empty() || !schema.records.is_empty() {
        return Err(format!("verify: unsupported definition in schema `{name}`"));
    }
    visited.insert(name.to_string());
    let mut fields: Vec<_> = schema.kv.iter().collect();
    fields.sort_by_key(|(name, _)| *name);
    for (field, typ) in fields {
        let typ = match typ {
            Value::String(value) => value.trim(),
            _ => return Err(format!("verify: invalid type for field `{field}`")),
        };
        let inner = typ
            .strip_prefix('[')
            .and_then(|value| value.strip_suffix(']'))
            .unwrap_or(typ)
            .trim();
        if matches!(inner, "string" | "number" | "bool") {
            continue;
        }
        if !identifier(inner) {
            return Err(format!("verify: invalid type for field `{field}`"));
        }
        check_schema(inner, schemas, visited, depth + 1)?;
    }
    Ok(())
}

pub(crate) fn validate_schema_definition(
    name: &str,
    schemas: &HashMap<String, crate::rune_ast::Section>,
) -> Result<(), String> {
    check_schema(name, schemas, &mut HashSet::new(), 0)
}

fn validate_value(
    value: &JsonValue,
    name: &str,
    schemas: &HashMap<String, crate::rune_ast::Section>,
    depth: usize,
) -> Result<(), String> {
    if depth > MAX_DEPTH {
        return Err("verify: value nesting exceeds limit".into());
    }
    let object = value
        .as_object()
        .ok_or_else(|| format!("verify: expected an object for schema `{name}`"))?;
    let schema = &schemas[name];
    let mut fields: Vec<_> = schema.kv.iter().collect();
    fields.sort_by_key(|(name, _)| *name);
    for (field, typ) in fields {
        let field_value = object
            .get(field)
            .ok_or_else(|| format!("verify: missing field `{field}`"))?;
        let typ = typ.as_str().expect("schema checked").trim();
        let inner = typ
            .strip_prefix('[')
            .and_then(|value| value.strip_suffix(']'));
        if let Some(inner) = inner {
            let items = field_value
                .as_array()
                .ok_or_else(|| format!("verify: field `{field}` must be an array"))?;
            for item in items {
                validate_type(item, inner.trim(), field, schemas, depth + 1)?;
            }
        } else {
            validate_type(field_value, typ.trim(), field, schemas, depth + 1)?;
        }
    }
    Ok(())
}

fn validate_type(
    value: &JsonValue,
    typ: &str,
    field: &str,
    schemas: &HashMap<String, crate::rune_ast::Section>,
    depth: usize,
) -> Result<(), String> {
    match typ {
        "string" if value.is_string() => Ok(()),
        "number" if value.is_number() => Ok(()),
        "bool" if value.is_boolean() => Ok(()),
        "string" | "number" | "bool" => Err(format!("verify: field `{field}` type mismatch")),
        _ => validate_value(value, typ, schemas, depth),
    }
}

/// Parse a JSON source and validate it without mutating context on failure.
pub fn builtin_verify(args: &[String], ctx: &mut Context, state: &AppState) -> BuiltinResult {
    if args.len() != 5
        || args[1] != "as"
        || args[3] != "into"
        || !args[0].split('.').all(identifier)
        || !identifier(&args[2])
        || !identifier(&args[4])
    {
        return BuiltinResult::Error(
            "verify: expected `verify source as Schema into target`".into(),
        );
    }
    if is_value_name(&state.doc, &args[4]) {
        return BuiltinResult::Error(format!(
            "cannot assign to '{}': names declared in @Values are read-only",
            args[4]
        ));
    }
    if let Err(message) = validate_schema_definition(&args[2], &state.schemas) {
        return BuiltinResult::Error(message);
    }
    let Some(JsonValue::String(raw)) = resolve_path(ctx, &args[0], None) else {
        return BuiltinResult::Error("verify: source must resolve to a JSON string".into());
    };
    let value: JsonValue = match serde_json::from_str(&raw) {
        Ok(value) => value,
        Err(_) => return BuiltinResult::Respond(400, "verify: invalid JSON".into()),
    };
    if let Err(message) = validate_value(&value, &args[2], &state.schemas, 0) {
        return BuiltinResult::Respond(400, message);
    }
    ctx.insert(args[4].clone(), value);
    BuiltinResult::Ok
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::extract_schemas;
    use crate::rune_parser::parse_rune;
    use serde_json::json;

    #[test]
    fn recursive_schemas_obey_value_depth_limit() {
        let doc = parse_rune("@Schema/Node\nchildren = [Node]\n").unwrap();
        let schemas = extract_schemas(&doc);
        check_schema("Node", &schemas, &mut HashSet::new(), 0).unwrap();
        let mut value = json!({"children":[]});
        for _ in 0..MAX_DEPTH {
            value = json!({"children":[value]});
        }
        assert!(validate_value(&value, "Node", &schemas, 0).is_ok());
        value = json!({"children":[value]});
        assert_eq!(
            validate_value(&value, "Node", &schemas, 0).unwrap_err(),
            "verify: value nesting exceeds limit"
        );
    }
}
