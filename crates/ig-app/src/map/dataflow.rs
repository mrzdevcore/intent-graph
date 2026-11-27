//! What the code reads and writes, as a repo declares it in config (`dataflow` in `ig.yaml`): an
//! entry under a `reads` or `writes` key names a table. Its section (the keys above that key)
//! belongs to the modules whose string literals hold all its keys; of those, the ones a job's
//! step runs, when there are. Drawn as `reads`/`writes` arrows from the box holding the module,
//! and from the steps running it, to the table, or to its store when the schema has no such table.

#[cfg(test)]
mod tests;

use super::file::{MapBox, MapFile};
use super::{ArrowKind, BoxKind, Level, MapArrow, externals};
use globset::GlobSet;
use ig_core::config::Config;
use ig_core::model::{Graph, Schema};
use ig_core::placeholders;
use ig_core::ports::Files;
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// One table an entry of a section names.
#[derive(Debug, Clone, PartialEq)]
struct Entry {
    section: Vec<String>,
    table: String,
    store: Option<String>,
    writes: bool,
}

/// The arrows of what the code reads and writes, and notices on what found no box to draw in.
pub fn arrows(
    files: &dyn Files,
    config: &Config,
    tests: &GlobSet,
    g: &Graph,
    m: &MapFile,
    db: &Schema,
) -> (Vec<MapArrow>, Vec<String>) {
    let Some(d) = &config.dataflow else {
        return (vec![], vec![]);
    };
    let texts: Vec<(String, String)> = (files.walk(&d.config).unwrap_or_default().into_iter())
        .filter_map(|p| Some((p.clone(), files.read(&p)?)))
        .collect();
    let texts: Vec<(&str, &str)> = texts
        .iter()
        .map(|(p, t)| (p.as_str(), t.as_str()))
        .collect();
    let entries = entries(&placeholders::tree(&texts), d);
    let modules = literals(files, tests, g);
    let run_by = runs(g);
    let mut notices = BTreeSet::new();
    let mut flows: BTreeMap<(String, String, ArrowKind), BTreeSet<String>> = BTreeMap::new();
    let owner = owners(m);
    let default_store = super::tables::store(m, db).map(|b| b.id.clone());
    for e in &entries {
        let all: Vec<&str> = (modules.iter())
            .filter(|(_, lits)| e.section.iter().all(|k| lits.contains(k.as_str())))
            .map(|(id, _)| id.as_str())
            .collect();
        let run: Vec<&str> = all
            .iter()
            .copied()
            .filter(|id| run_by.contains_key(id))
            .collect();
        let picked = if run.is_empty() { all } else { run };
        let store = match &e.store {
            Some(s) => store_box(m, s).map(|b| b.id.clone()),
            None => default_store.clone(),
        };
        let Some(store) = store else {
            notices.insert(format!(
                "dataflow: {} is in no store on the map",
                e.store.as_deref().unwrap_or("the schema")
            ));
            continue;
        };
        let table = (db.tables.iter()).find(|t| t.name.eq_ignore_ascii_case(&e.table));
        let to = match (table, e.store.is_none()) {
            (Some(t), true) => format!("{store}#{}", t.name),
            _ => store,
        };
        let kind = if e.writes {
            ArrowKind::Writes
        } else {
            ArrowKind::Reads
        };
        for module in picked {
            let froms = (owner.get(module).into_iter()).chain(
                run_by
                    .get(module)
                    .into_iter()
                    .flatten()
                    .filter_map(|s| owner.get(s.as_str())),
            );
            for from in froms {
                flows
                    .entry((from.to_string(), to.clone(), kind))
                    .or_default()
                    .insert(e.table.clone());
            }
        }
    }
    let root = (m.boxes.iter())
        .find(|b| b.level == Level::System)
        .map_or("system".to_string(), |b| b.id.clone());
    let out = flows
        .into_iter()
        .map(|((from, to, kind), tables)| MapArrow {
            id: format!("{from}->{to}"),
            parent: root.clone(),
            label: (!to.contains('#') && tables.len() == 1)
                .then(|| tables.iter().next().cloned())
                .flatten(),
            count: tables.len() as u32,
            kinds: vec![kind],
            from,
            to,
            kind,
            ..MapArrow::default()
        })
        .collect();
    (out, notices.into_iter().collect())
}

/// The tables the `reads`/`writes` entries of the resolved config `tree` name.
fn entries(tree: &BTreeMap<Vec<String>, String>, d: &ig_core::config::Dataflow) -> Vec<Entry> {
    let mut by_entry: BTreeMap<&[String], Vec<(&str, &str)>> = BTreeMap::new();
    for (path, value) in tree {
        let Some(i) = path.iter().position(|k| *k == d.reads || *k == d.writes) else {
            continue;
        };
        if i == 0 || path.len() != i + 3 {
            continue;
        }
        by_entry
            .entry(&path[..i + 2])
            .or_default()
            .push((path[i + 2].as_str(), value.as_str()));
    }
    let mut out = vec![];
    for (at, fields) in by_entry {
        let field = |k: &str| fields.iter().find(|f| f.0 == k).map(|f| f.1);
        let Some(table) = d.table.iter().find_map(|k| field(k)) else {
            continue;
        };
        let store = (d.stores.iter())
            .find(|(t, _)| fields.iter().any(|f| f.1 == t))
            .map(|(_, s)| s.clone());
        out.push(Entry {
            section: at[..at.len() - 2].to_vec(),
            table: table.to_string(),
            store,
            writes: at[at.len() - 2] == d.writes,
        });
    }
    out
}

/// Each module outside tests, and the identifier-like string literals it holds.
fn literals(files: &dyn Files, tests: &GlobSet, g: &Graph) -> Vec<(String, BTreeSet<String>)> {
    (g.nodes.iter())
        .filter(|n| n.is_module() && !tests.is_match(&n.file))
        .filter_map(|n| Some((n.id.clone(), quoted(&files.read(&n.file)?))))
        .collect()
}

/// The `"name"` and `'name'` literals of `src` that are one identifier.
fn quoted(src: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut rest = src;
    while let Some(i) = rest.find(['"', '\'']) {
        let q = &rest[i..i + 1];
        let after = &rest[i + 1..];
        let Some(j) = after.find(q) else { break };
        let s = &after[..j];
        if !s.is_empty() && s.chars().all(|c| c.is_alphanumeric() || c == '_') {
            out.insert(s.to_string());
        }
        rest = &after[j + 1..];
    }
    out
}

/// The steps running each module: a `calls` edge from a step node.
fn runs(g: &Graph) -> HashMap<&str, Vec<String>> {
    let steps: BTreeSet<&str> = (g.nodes.iter())
        .filter(|n| n.kind == "step")
        .map(|n| n.id.as_str())
        .collect();
    let mut out: HashMap<&str, Vec<String>> = HashMap::new();
    for e in g
        .edges
        .iter()
        .filter(|e| e.kind == "calls" && steps.contains(e.from.as_str()))
    {
        out.entry(e.to.as_str()).or_default().push(e.from.clone());
    }
    out
}

/// The deepest box holding each node.
fn owners<'m>(m: &'m MapFile) -> HashMap<&'m str, &'m str> {
    let parents: HashMap<&'m str, Option<&'m str>> = (m.boxes.iter())
        .map(|b| (b.id.as_str(), b.parent.as_deref()))
        .collect();
    let depth = |mut id: &'m str| {
        let mut d = 0;
        while let Some(Some(p)) = parents.get(id).filter(|_| d <= parents.len()) {
            d += 1;
            id = p;
        }
        d
    };
    let mut boxes: Vec<&MapBox> = m.boxes.iter().collect();
    boxes.sort_by_key(|b| depth(&b.id));
    let mut out = HashMap::new();
    for b in boxes {
        for n in &b.nodes {
            out.insert(n.as_str(), b.id.as_str());
        }
    }
    out
}

/// The store box `store` names: by id, or a known database's (`postgresql`).
fn store_box<'m>(m: &'m MapFile, store: &str) -> Option<&'m MapBox> {
    let known = externals::by_id(store).or_else(|| externals::by_logo(store));
    (m.boxes.iter())
        .filter(|b| b.kind.value == BoxKind::Store && !b.stale)
        .find(|b| {
            b.id == store
                || known.is_some_and(|k| {
                    b.title.value == k.title
                        || b.logo
                            .as_ref()
                            .is_some_and(|l| Some(l.value.as_str()) == k.logo)
                })
        })
}
