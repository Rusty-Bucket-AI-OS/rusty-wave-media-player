//! Checking a JSON value against the part of JSON Schema our tools use, so a tool's schema is the only place its limits are written.
use serde_json::Value;

fn is_type(v: &Value, t: &str) -> bool {
    match t {
        "object" => v.is_object(),
        "array" => v.is_array(),
        "string" => v.is_string(),
        "boolean" => v.is_boolean(),
        "null" => v.is_null(),
        "number" => v.is_number(),
        // 2.0 is an integer in JSON Schema.
        "integer" => v.as_f64().is_some_and(|f| f.fract() == 0.0),
        _ => false,
    }
}

/// Whether `v` fits `schema`: `type`, `enum`, `minimum`, `maximum`, `minLength`, `maxLength`, `minItems`, `maxItems`, `items`,
/// `properties`, `required`, `minProperties`, `additionalProperties: false` and `anyOf`. The error names the place and the rule.
pub fn check(schema: &Value, v: &Value) -> Result<(), String> {
    check_at(schema, v, "")
}

fn check_at(schema: &Value, v: &Value, at: &str) -> Result<(), String> {
    let name = if at.is_empty() { "the arguments".to_string() } else { format!("`{at}`") };
    if let Some(any) = schema["anyOf"].as_array() {
        return if any.iter().any(|s| check_at(s, v, at).is_ok()) {
            Ok(())
        } else {
            Err(format!("{name} has none of the allowed forms"))
        };
    }
    let types: Vec<&str> = match &schema["type"] {
        Value::String(t) => vec![t],
        Value::Array(a) => a.iter().filter_map(Value::as_str).collect(),
        _ => vec![],
    };
    if !types.is_empty() && !types.iter().any(|t| is_type(v, t)) {
        return Err(format!("{name} must be {}", types.join(" or ")));
    }
    if let Some(all) = schema["enum"].as_array()
        && !all.contains(v)
    {
        let all: Vec<String> = all.iter().map(Value::to_string).collect();
        return Err(format!("{name} must be one of {}", all.join(", ")));
    }
    // A count or a value against a pair of limits.
    let limits = |n: f64, min: &str, max: &str, unit: &str| {
        if schema[min].as_f64().is_some_and(|m| n < m) {
            return Err(format!("{name} must be at least {}{unit}", schema[min]));
        }
        if schema[max].as_f64().is_some_and(|m| n > m) {
            return Err(format!("{name} must be at most {}{unit}", schema[max]));
        }
        Ok(())
    };
    match v {
        Value::Number(n) => limits(n.as_f64().unwrap_or(f64::NAN), "minimum", "maximum", ""),
        Value::String(s) => limits(s.chars().count() as f64, "minLength", "maxLength", " characters long"),
        Value::Array(a) => {
            limits(a.len() as f64, "minItems", "maxItems", " entries long")?;
            a.iter().enumerate().try_for_each(|(i, x)| check_at(&schema["items"], x, &format!("{at}[{i}]")))
        }
        Value::Object(o) => {
            for r in schema["required"].as_array().into_iter().flatten().filter_map(Value::as_str) {
                if !o.contains_key(r) {
                    return Err(format!("`{r}` is missing"));
                }
            }
            limits(o.len() as f64, "minProperties", "maxProperties", " entries long")?;
            for (k, x) in o {
                let inner = if at.is_empty() { k.clone() } else { format!("{at}.{k}") };
                match schema["properties"].get(k) {
                    Some(s) => check_at(s, x, &inner)?,
                    None if schema["additionalProperties"] == false => {
                        return Err(format!("`{inner}` is not known here"));
                    }
                    None => {}
                }
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn values_are_held_to_their_schema() {
        let s = json!({"type": "object", "additionalProperties": false, "required": ["n"], "properties": {
            "n": {"type": "integer", "minimum": 1, "maximum": 3},
            "s": {"type": ["string", "null"], "minLength": 1, "maxLength": 2},
            "a": {"type": "array", "minItems": 1, "items": {"enum": ["x", "y"]}},
            "o": {"anyOf": [{"type": "null"}, {"type": "boolean"}]}
        }});
        for good in [
            json!({"n": 1}),
            json!({"n": 2.0, "s": null}),
            json!({"n": 3, "s": "éé", "a": ["x", "y"], "o": null}),
        ] {
            assert_eq!(check(&s, &good), Ok(()), "{good}");
        }
        for (bad, says) in [
            (json!([]), "the arguments must be object"),
            (json!({}), "`n` is missing"),
            (json!({"n": 1.5}), "`n` must be integer"),
            (json!({"n": 0}), "`n` must be at least 1"),
            (json!({"n": 4}), "`n` must be at most 3"),
            (json!({"n": 1, "s": ""}), "`s` must be at least 1 characters long"),
            (json!({"n": 1, "s": "abc"}), "`s` must be at most 2 characters long"),
            (json!({"n": 1, "a": []}), "`a` must be at least 1 entries long"),
            (json!({"n": 1, "a": ["z"]}), "`a[0]` must be one of \"x\", \"y\""),
            (json!({"n": 1, "o": 1}), "`o` has none of the allowed forms"),
            (json!({"n": 1, "path": "/x"}), "`path` is not known here"),
        ] {
            assert_eq!(check(&s, &bad), Err(says.to_string()), "{bad}");
        }
    }
}
