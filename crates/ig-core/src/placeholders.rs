//! Template placeholders (`{name}`, `${name}`, Jinja's `{{ name }}`) and their values, read from
//! YAML config files merged in path order, OmegaConf style: `${a.b}` names a key from the root,
//! `${.b}` a sibling. A reference nothing defines stays a placeholder: `${env}` reads `{env}`.

use serde_yaml_ng::Value;
use std::collections::{BTreeMap, HashMap};

/// The length of the placeholder at the start of `s`, and its name.
pub fn at(s: &str) -> Option<(usize, &str)> {
    let (open, close) = if s.starts_with("{{") {
        (2, "}}")
    } else if s.starts_with("${") {
        (2, "}")
    } else if s.starts_with('{') {
        (1, "}")
    } else {
        return None;
    };
    let end = open + s[open..].find(close)?;
    let name = s[open..end].trim();
    let ok =
        !name.is_empty() && (name.chars()).all(|c| c.is_alphanumeric() || c == '_' || c == '.');
    ok.then_some((end + close.len(), name))
}

/// The value of each key of `files` (path, YAML text) by its last name, references resolved; a
/// name two keys share with different values is left out.
pub fn values(files: &[(&str, &str)]) -> HashMap<String, String> {
    let mut out: HashMap<String, Option<String>> = HashMap::new();
    for (path, value) in tree(files) {
        let Some(name) = path.last().cloned() else {
            continue;
        };
        out.entry(name)
            .and_modify(|v| {
                if v.as_ref() != Some(&value) {
                    *v = None;
                }
            })
            .or_insert(Some(value));
    }
    out.into_iter().filter_map(|(k, v)| Some((k, v?))).collect()
}

/// Every scalar key of `files` (path, YAML text) merged in path order, by its key path, its
/// references resolved.
pub fn tree(files: &[(&str, &str)]) -> BTreeMap<Vec<String>, String> {
    let mut files: Vec<&(&str, &str)> = files.iter().collect();
    files.sort_by_key(|f| f.0);
    let mut raw = BTreeMap::new();
    for (_, text) in files {
        if let Ok(v) = serde_yaml_ng::from_str::<Value>(text) {
            flatten(&v, &mut vec![], &mut raw);
        }
    }
    (raw.keys())
        .map(|p| (p.clone(), resolve(&raw, p, 0)))
        .collect()
}

/// `text` with each placeholder `values` names replaced by its value.
pub fn fill(text: &str, values: &HashMap<String, String>) -> String {
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while let Some(off) = text[i..].find(['{', '$']) {
        let start = i + off;
        out.push_str(&text[i..start]);
        match at(&text[start..]) {
            Some((len, name)) if values.contains_key(name) => {
                out.push_str(&values[name]);
                i = start + len;
            }
            _ => {
                out.push_str(&text[start..start + 1]);
                i = start + 1;
            }
        }
    }
    out.push_str(&text[i..]);
    out
}

fn flatten(v: &Value, path: &mut Vec<String>, tree: &mut BTreeMap<Vec<String>, String>) {
    match v {
        Value::Mapping(m) => {
            for (k, v) in m {
                let Some(k) = scalar(k) else { continue };
                path.push(k);
                flatten(v, path, tree);
                path.pop();
            }
        }
        Value::Tagged(t) => flatten(&t.value, path, tree),
        v => {
            if let Some(s) = scalar(v) {
                tree.insert(path.clone(), s);
            }
        }
    }
}

fn scalar(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

/// The value at `path` with its `${…}` references replaced, those nothing defines as `{name}`.
fn resolve(tree: &BTreeMap<Vec<String>, String>, path: &[String], depth: u32) -> String {
    let raw = &tree[path];
    let mut out = String::new();
    let mut rest = raw.as_str();
    while let Some(start) = rest.find("${") {
        out.push_str(&rest[..start]);
        let Some(end) = rest[start..].find('}').map(|e| start + e) else {
            break;
        };
        let reference = &rest[start + 2..end];
        let target: Vec<String> = match reference.strip_prefix('.') {
            Some(sibling) => (path[..path.len() - 1].iter().cloned())
                .chain(sibling.split('.').map(String::from))
                .collect(),
            None => reference.split('.').map(String::from).collect(),
        };
        if depth < 16 && tree.contains_key(&target) {
            out.push_str(&resolve(tree, &target, depth + 1));
        } else {
            let name = reference.trim_start_matches('.');
            let name: String = (name.chars())
                .map(|c| {
                    if c.is_alphanumeric() || c == '.' {
                        c
                    } else {
                        '_'
                    }
                })
                .collect();
            out.push_str(&format!("{{{name}}}"));
        }
        rest = &rest[end + 1..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn references_resolve_across_merged_files() {
        let v = values(&[
            (
                "configs/a.yml",
                "tables:\n  catalog: shop_${region}_${env}\n  sales_schema: sales\n",
            ),
            (
                "configs/b.yml",
                "tables:\n  orders: ${.catalog}.${.sales_schema}.orders\n  x: ${oc.env:HOME}\nother:\n  sales_schema: archive\n",
            ),
        ]);
        assert_eq!(v["catalog"], "shop_{region}_{env}");
        assert_eq!(v["orders"], "shop_{region}_{env}.sales.orders");
        assert_eq!(v["x"], "{oc.env_HOME}");
        assert!(!v.contains_key("sales_schema"), "two values: left open");
        let sql = "ALTER TABLE {orders} ADD c INT; SELECT '${x}' FROM {{ catalog }}.{nope}.t";
        assert_eq!(
            fill(sql, &v),
            "ALTER TABLE shop_{region}_{env}.sales.orders ADD c INT; SELECT '{oc.env_HOME}' FROM shop_{region}_{env}.{nope}.t"
        );
    }
}
