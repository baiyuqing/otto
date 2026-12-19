//! `{{...}}` substitution.
//!
//! A placeholder is a dotted variable name: `workflow.name`,
//! `workflow.parameters.p`, `inputs.parameters.p`, `item`, `item.field`,
//! `tasks.t.outputs.result`, `tasks.t.outputs.parameters.p`,
//! `tasks.t.status`, the same under `steps.`, `node.idempotencyKey`,
//! `node.attempt`, `workflow.uid` and `workflow.status`.
//!
//! Substitution is a single pass: a substituted value is never scanned for
//! placeholders again, so a step result that contains `{{...}}` stays
//! literal text. An unknown variable is an error, never an empty string.

/// The longest rendered text, in bytes. Longer results are an error so a
/// large upstream result cannot silently grow a prompt without bound.
pub const MAX_RENDERED_BYTES: usize = 64 * 1024;

/// The roots a placeholder may start with.
pub const ROOTS: [&str; 6] = ["workflow", "inputs", "item", "tasks", "steps", "node"];

/// The placeholders of `text`, trimmed, in order.
pub fn placeholders(text: &str) -> Result<Vec<&str>, String> {
    let mut names = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find("{{") {
        let after = &rest[start + 2..];
        let end = after
            .find("}}")
            .ok_or_else(|| "unterminated {{ in template text".to_string())?;
        let name = after[..end].trim();
        if name.is_empty() || name.contains("{{") {
            return Err("empty or nested {{ }} placeholder".into());
        }
        names.push(name);
        rest = &after[end + 2..];
    }
    Ok(names)
}

/// Checks that every placeholder of `text` names a known root and is a
/// plain dotted name.
pub fn check(text: &str) -> Result<(), String> {
    for name in placeholders(text)? {
        let root = name.split('.').next().unwrap_or_default();
        if !ROOTS.contains(&root) {
            return Err(format!("unknown variable {{{{{name}}}}}"));
        }
        if !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        {
            return Err(format!("invalid variable {{{{{name}}}}}"));
        }
    }
    Ok(())
}

/// Substitutes every placeholder of `text` with `lookup`. A `None` from
/// `lookup` is an unknown or not yet available variable.
pub fn render(text: &str, lookup: &dyn Fn(&str) -> Option<String>) -> Result<String, String> {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let end = after
            .find("}}")
            .ok_or_else(|| "unterminated {{ in template text".to_string())?;
        let name = after[..end].trim();
        let value = lookup(name).ok_or_else(|| format!("unresolved variable {{{{{name}}}}}"))?;
        out.push_str(&value);
        if out.len() > MAX_RENDERED_BYTES {
            return Err(format!(
                "rendered text is larger than {} KiB",
                MAX_RENDERED_BYTES / 1024
            ));
        }
        rest = &after[end + 2..];
    }
    out.push_str(rest);
    if out.len() > MAX_RENDERED_BYTES {
        return Err(format!(
            "rendered text is larger than {} KiB",
            MAX_RENDERED_BYTES / 1024
        ));
    }
    Ok(out)
}

/// Substitutes inside the string values of a JSON value only, so a
/// substituted value can never change the structure of tool arguments.
/// Object keys are not substituted.
pub fn render_json(
    value: &serde_json::Value,
    lookup: &dyn Fn(&str) -> Option<String>,
) -> Result<serde_json::Value, String> {
    use serde_json::Value;
    Ok(match value {
        Value::String(text) => Value::String(render(text, lookup)?),
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(|item| render_json(item, lookup))
                .collect::<Result<_, _>>()?,
        ),
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(key, item)| Ok((key.clone(), render_json(item, lookup)?)))
                .collect::<Result<_, String>>()?,
        ),
        other => other.clone(),
    })
}

/// Every string inside a JSON value, for checking its placeholders.
pub fn json_strings(value: &serde_json::Value, out: &mut Vec<String>) {
    use serde_json::Value;
    match value {
        Value::String(text) => out.push(text.clone()),
        Value::Array(items) => items.iter().for_each(|item| json_strings(item, out)),
        Value::Object(map) => map.values().for_each(|item| json_strings(item, out)),
        _ => {}
    }
}

/// The text of a JSON value as a parameter: a string as is, anything else
/// as compact JSON.
pub fn value_text(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

/// Resolves `item` and `item.field` against one `withItems` entry.
pub fn item_lookup(item: &serde_json::Value, name: &str) -> Option<String> {
    if name == "item" {
        return Some(value_text(item));
    }
    let path = name.strip_prefix("item.")?;
    json_path(item, path).map(value_text)
}

/// A dotted path into a JSON value: `a.b.0.c`. A leading `$.` or `$` is
/// ignored; a numeric segment indexes an array.
pub fn json_path<'a>(value: &'a serde_json::Value, path: &str) -> Option<&'a serde_json::Value> {
    let path = path.trim();
    let path = path
        .strip_prefix("$.")
        .or_else(|| path.strip_prefix('$'))
        .unwrap_or(path);
    let mut current = value;
    for segment in path.split('.').filter(|s| !s.is_empty()) {
        current = match current {
            serde_json::Value::Object(map) => map.get(segment)?,
            serde_json::Value::Array(items) => items.get(segment.parse::<usize>().ok()?)?,
            _ => return None,
        };
    }
    Some(current)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn lookup(name: &str) -> Option<String> {
        match name {
            "inputs.parameters.who" => Some("{{inputs.parameters.who}} \"quoted\"".into()),
            "item.id" => Some("7".into()),
            _ => None,
        }
    }

    #[test]
    fn renders_once_and_rejects_unknown_variables() {
        assert_eq!(
            render("hi {{ inputs.parameters.who }}!", &lookup).unwrap(),
            "hi {{inputs.parameters.who}} \"quoted\"!"
        );
        assert!(render("{{nope}}", &lookup).is_err());
        assert!(render("{{open", &lookup).is_err());
        assert!(check("{{secret.x}}").is_err());
        assert!(check("{{tasks.a.outputs.result}} {{item}}").is_ok());
    }

    #[test]
    fn json_rendering_keeps_the_structure() {
        let arguments =
            json!({"command": "echo {{inputs.parameters.who}}", "n": 1, "list": ["{{item.id}}"]});
        let rendered = render_json(&arguments, &lookup).unwrap();
        assert_eq!(
            rendered["command"],
            "echo {{inputs.parameters.who}} \"quoted\""
        );
        assert_eq!(rendered["n"], 1);
        assert_eq!(rendered["list"][0], "7");
    }

    #[test]
    fn json_path_reads_objects_and_arrays() {
        let value = json!({"items": [{"id": "a"}, {"id": 2}]});
        assert_eq!(json_path(&value, "$.items.1.id"), Some(&json!(2)));
        assert_eq!(
            item_lookup(&json!({"id": "x"}), "item.id").as_deref(),
            Some("x")
        );
        assert_eq!(
            item_lookup(&json!("plain"), "item").as_deref(),
            Some("plain")
        );
        assert!(json_path(&value, "items.9").is_none());
    }

    #[test]
    fn rendering_is_bounded() {
        let big = "x".repeat(MAX_RENDERED_BYTES);
        let lookup = move |_: &str| Some(big.clone());
        assert!(render("{{item}}{{item}}", &lookup).is_err());
    }

    #[test]
    fn placeholders_lists_names_and_rejects_empty_or_nested() {
        assert_eq!(
            placeholders("{{a}}{{b}} {{ c.d }}").unwrap(),
            ["a", "b", "c.d"]
        );
        assert_eq!(placeholders("no placeholder").unwrap(), Vec::<&str>::new());
        for bad in ["{{ }}", "{{}}", "{{a {{b}}"] {
            assert_eq!(
                placeholders(bad).unwrap_err(),
                "empty or nested {{ }} placeholder",
                "{bad}"
            );
        }
    }

    #[test]
    fn rendered_text_may_be_exactly_64_kib() {
        assert_eq!(MAX_RENDERED_BYTES, 65_536);
        let exact = "x".repeat(MAX_RENDERED_BYTES);
        let value = exact.clone();
        let lookup = move |_: &str| Some(value.clone());
        // The whole limit filled by one substituted value.
        assert_eq!(render("{{item}}", &lookup).unwrap(), exact);
        // The whole limit filled by literal text.
        assert_eq!(render(&exact, &|_: &str| None).unwrap(), exact);
        // Half from literal text, half from a value.
        let half = "y".repeat(MAX_RENDERED_BYTES / 2);
        let value = half.clone();
        let lookup = move |_: &str| Some(value.clone());
        assert_eq!(
            render(&format!("{half}{{{{item}}}}"), &lookup).unwrap(),
            format!("{half}{half}")
        );
    }

    #[test]
    fn rendered_text_over_64_kib_is_an_error() {
        let message = "rendered text is larger than 64 KiB";
        let over = "x".repeat(MAX_RENDERED_BYTES + 1);
        // Literal text alone, with no placeholder.
        assert_eq!(render(&over, &|_: &str| None).unwrap_err(), message);
        // A value over the limit fails at that placeholder, before a later
        // unresolved or unterminated placeholder is reached.
        let value = over.clone();
        let lookup = move |name: &str| (name == "item").then(|| value.clone());
        assert_eq!(render("{{item}}{{missing}}", &lookup).unwrap_err(), message);
        assert_eq!(render("{{item}}{{open", &lookup).unwrap_err(), message);
        // Trailing literal text that crosses the limit.
        let value = "x".repeat(MAX_RENDERED_BYTES);
        let lookup = move |_: &str| Some(value.clone());
        assert_eq!(render("{{item}}!", &lookup).unwrap_err(), message);
    }

    #[test]
    fn json_strings_collects_every_nested_string_value() {
        let value = json!({
            "a": "one",
            "b": ["two", 3, {"c": "four", "d": [true, "five"]}],
            "e": null,
            "f": {"g": "six"}
        });
        let mut out = vec!["kept".to_string()];
        json_strings(&value, &mut out);
        assert_eq!(out, ["kept", "one", "two", "four", "five", "six"]);

        let mut out = Vec::new();
        json_strings(&json!("alone"), &mut out);
        assert_eq!(out, ["alone"]);
        json_strings(&json!(["x", ["y"]]), &mut out);
        assert_eq!(out, ["alone", "x", "y"]);
        json_strings(&json!(42), &mut out);
        assert_eq!(out, ["alone", "x", "y"]);
    }
}
