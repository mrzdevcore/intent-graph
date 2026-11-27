//! What `ig view` draws: the map with its code level, every layer's marks and the notices.

use super::agent::{Ask, Evidence, NOTHING_TO_PROPOSE, consent, offer, refusal};
use super::code::{as_fact, code_boxes};
use super::diff::{Side, SpecSide};
use super::file::{self, Field, MapBox, MapFile, refresh};
use super::kinds::{ArrowKindView, KindView, Kinds};
use super::layers::{Mark, file_layers, risks, rules, sort_marks};
use super::layout::layout_with;
pub use super::layout::{Frame, Placed, Region, RegionKind};
use super::live::{apply, read_all};
use super::origin::{compare, not_read};
use super::tables::{TableGroup, TableView};
use super::warn::warnings;
use super::{FactBox, MapArrow, Pattern, arrows, facts, spec};
use crate::Env;
use globset::GlobSet;
use ig_core::config::Config;
use ig_core::model::{Anatomy, Finding, Graph, Part, Range, Schema};
use ig_core::ports::{Connector, Files, LanguageFrontend};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

mod proposals;
mod propose;
pub use proposals::Proposal;

#[derive(Debug, Clone, Serialize)]
pub struct View {
    pub version: u32,
    pub boxes: Vec<MapBox>,
    pub arrows: Vec<MapArrow>,
    pub marks: Vec<Mark>,
    pub placed: Placed,
    /// The code of each function, class, method or component box, and of a component's
    /// template, by box id.
    pub sources: BTreeMap<String, Snippet>,
    /// The list each part box of a component holds, by box id.
    pub parts: BTreeMap<String, Vec<Part>>,
    /// The table or view each table box draws, by box id.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub tables: BTreeMap<String, TableView>,
    #[serde(rename = "tableGroups", skip_serializing_if = "BTreeMap::is_empty")]
    pub table_groups: BTreeMap<String, TableGroup>,
    pub notices: Vec<String>,
    /// What reads but looks wrong in `ig/` (`warn::warnings`); never a reason to fail.
    pub warnings: Vec<String>,
    /// Every kind a box in `ig/` may be, the team's among them.
    pub kinds: Vec<KindView>,
    #[serde(rename = "arrowKinds")]
    pub arrow_kinds: Vec<ArrowKindView>,
    /// The journal's entries nobody kept yet.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub proposals: Vec<Proposal>,
    /// The files ig read (the graph's modules), for `unread`.
    #[serde(skip)]
    pub read: BTreeSet<String>,
    /// No spec could be read or written: the view is of the code alone.
    #[serde(skip)]
    pub broken: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub landscape: Option<super::landscape::Landscape>,
}

/// A piece of a file: `text` from line `line` on, `cut` lines left out at its end.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snippet {
    pub file: String,
    pub line: u32,
    pub text: String,
    #[serde(skip_serializing_if = "is_zero")]
    pub cut: u32,
    pub complexity: u32,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

/// The most lines a snippet holds.
const SNIPPET: u32 = 400;
// a minified bundle is one line: every function in it would carry the whole file
const SNIPPET_LINE: usize = 500;

fn clip(line: &str) -> std::borrow::Cow<'_, str> {
    match line.char_indices().nth(SNIPPET_LINE) {
        Some((at, _)) => format!("{}…", &line[..at]).into(),
        None => line.into(),
    }
}

/// Each span's lines (box id, file, lines, complexity), read once per file; none for a file
/// that cannot be read.
fn snippets(
    files: &dyn Files,
    spans: &[(String, String, Range, u32)],
) -> BTreeMap<String, Snippet> {
    let mut read: HashMap<&str, Option<Vec<String>>> = HashMap::new();
    let mut out = BTreeMap::new();
    for (id, file, range, complexity) in spans {
        let lines = read.entry(file).or_insert_with(|| {
            files
                .read(file)
                .map(|t| t.lines().map(String::from).collect())
        });
        let Some(lines) = lines else { continue };
        let first = range.start_line.max(1);
        let last = range.end_line.max(first).min(lines.len() as u32);
        if first > last {
            continue;
        }
        let shown = last.min(first + SNIPPET - 1);
        out.insert(
            id.clone(),
            Snippet {
                file: file.clone(),
                line: first,
                text: lines[first as usize - 1..shown as usize]
                    .iter()
                    .map(|l| clip(l))
                    .collect::<Vec<_>>()
                    .join("\n"),
                cut: last - shown,
                complexity: *complexity,
            },
        );
    }
    out
}

/// The UI components of `g`'s files that a frontend reads (`LanguageFrontend::anatomy`).
pub fn components(
    files: &dyn Files,
    g: &Graph,
    frontends: &[&dyn LanguageFrontend],
    config: &Config,
) -> Vec<Anatomy> {
    let mut out = vec![];
    for n in g.nodes.iter().filter(|n| n.is_module()) {
        let Some(f) = frontends.iter().find(|f| f.handles(&n.file, config)) else {
            continue;
        };
        if let Some(src) = files.read(&n.file) {
            out.extend(f.anatomy(&n.file, &src, config));
        }
    }
    out
}

/// `m` with its code level (`ui`: the components of `components`) and its tables (`db`'s, in
/// their store), the marks of `.ig/layers` and where everything is drawn; the notices are those
/// layers', the tables' and the layout's.
pub fn view(
    files: &dyn Files,
    m: &MapFile,
    g: &Graph,
    ui: &[Anatomy],
    db: &Schema,
    flows: Vec<MapArrow>,
) -> View {
    let code = code_boxes(m, g, ui);
    let sources = snippets(files, &code.spans);
    let parts = code.parts.into_iter().collect();
    let tables = super::tables::tables(m, db);
    let mut boxes: Vec<MapBox> = (m.boxes.iter().cloned())
        .chain(code.boxes)
        .chain(tables.boxes)
        .collect();
    let patterns: HashMap<String, Pattern> = code.patterns.into_iter().collect();
    for b in boxes.iter_mut().filter(|b| b.pattern.is_none()) {
        b.pattern = patterns.get(&b.id).cloned().map(Field::ig);
    }
    boxes.sort_by(|a, b| a.id.cmp(&b.id));
    let parents: HashMap<&str, &str> = (boxes.iter())
        .filter_map(|b| Some((b.id.as_str(), b.parent.as_deref()?)))
        .collect();
    let arrows = arrows::lift(
        &parents,
        (m.arrows.iter().cloned())
            .chain(code.arrows)
            .chain(tables.arrows)
            .chain(flows)
            .collect(),
    );
    // an arrow as written → the arrow drawn for it
    let drawn: HashMap<&str, &str> = (arrows.iter())
        .flat_map(|a| a.parts.iter().map(|p| (p.id.as_str(), a.id.as_str())))
        .collect();
    let known: HashSet<&str> = boxes
        .iter()
        .map(|b| b.id.as_str())
        .chain(arrows.iter().map(|a| a.id.as_str()))
        .chain(drawn.keys().copied())
        .collect();
    let (extra, mut notices) = file_layers(files, &known);
    notices.extend(tables.notices);
    let mut marks: Vec<Mark> = m.marks.iter().cloned().chain(extra).collect();
    for k in &mut marks {
        if let Some(id) = drawn.get(k.target.as_str()) {
            k.target = id.to_string();
        }
    }
    sort_marks(&mut marks);
    let rows = (tables.tables.iter())
        .map(|(id, t)| (id.clone(), t.card_rows()))
        .collect();
    let kinds = Kinds::load(files).unwrap_or_else(|_| Kinds::builtin().clone());
    let (laid, wired) = super::tables::unfolded(&tables.folded, &boxes, &arrows);
    let (placed, mut unrouted) = layout_with(&laid, &wired, &rows);
    notices.append(&mut unrouted);
    View {
        version: m.version,
        boxes,
        arrows,
        marks,
        placed,
        sources,
        parts,
        tables: tables.tables,
        table_groups: tables.groups,
        notices,
        warnings: vec![],
        // a team kind file that does not read is reported by the spec's read
        kinds: kinds.views(),
        arrow_kinds: kinds.arrow_views(),
        proposals: vec![],
        read: (g.nodes.iter().filter(|n| n.is_module()))
            .map(|n| n.file.clone())
            .collect(),
        broken: false,
        landscape: None,
    }
}

const NO_SPEC_YET: &str = "no ig/ yet: run `ig analyse`";

pub fn run(env: &Env) -> crate::Result<View> {
    build(env, Mode::Look, &[])
}

pub fn run_live(env: &Env, connectors: &[&dyn Connector]) -> crate::Result<View> {
    build(env, Mode::Look, connectors)
}

pub fn analyse(env: &Env, ask: Option<&mut Ask>) -> crate::Result<View> {
    build(env, Mode::Analyse(ask), &[])
}

enum Mode<'a, 'b> {
    Look,
    Analyse(Option<&'b mut Ask<'a>>),
}

struct Code {
    config: Config,
    built: crate::build::Built,
    infra: Option<super::ansible::Ansible>,
    boxes: Vec<FactBox>,
    findings: Vec<Finding>,
}

impl Code {
    fn read(env: &Env, config: Option<&Config>) -> crate::Result<Code> {
        let config = match config {
            Some(c) => c.clone(),
            None => crate::config::load(env.files)?,
        };
        let built = crate::graph(env, env.files, &config, env.vcs.and_then(|v| v.head()))?;
        let infra = (!built.graph.nodes.iter().any(|n| n.is_module()))
            .then(|| super::ansible::read(env.files))
            .flatten();
        let g = infra.as_ref().map_or(&built.graph, |a| &a.graph);
        let boxes = match &infra {
            Some(a) => a.boxes.clone(),
            None => facts(&built.workspace, g, &config),
        };
        let findings = ig_core::rules::arch(g, &config, &built.workspace.packages);
        Ok(Code {
            config,
            built,
            infra,
            boxes,
            findings,
        })
    }

    fn g(&self) -> &Graph {
        self.infra.as_ref().map_or(&self.built.graph, |a| &a.graph)
    }

    fn today(&self, old: Option<&MapFile>) -> (MapFile, Vec<String>) {
        let g = self.g();
        let (mut m, reset) = refresh(old, &self.boxes, arrows(&self.boxes, g), &self.findings);
        relift(&mut m, g, &self.findings);
        (m, reset)
    }

    fn over(&self, s: &MapFile, prior: Option<&MapFile>) -> MapFile {
        let mut m = compare(s, &self.boxes, self.g(), prior);
        marks(&mut m, &self.findings);
        m
    }
}

pub fn architecture(env: &Env, use_spec: bool, config: Option<&Config>) -> crate::Result<Side> {
    let c = Code::read(env, config)?;
    let spec = match spec::read(env.files) {
        Ok(Some(s)) => SpecSide::Read(s),
        Ok(None) => SpecSide::Missing,
        Err(e) => SpecSide::Broken(e.into_iter().next().unwrap_or_default()),
    };
    let arch = match &spec {
        SpecSide::Read(s) if use_spec => c.over(s, prior(env).as_ref()),
        _ => c.today(None).0,
    };
    Ok(Side {
        arch,
        spec,
        schema: c.built.schema,
    })
}

fn build(env: &Env, mode: Mode, connectors: &[&dyn Connector]) -> crate::Result<View> {
    let code = Code::read(env, None)?;
    let (config, built, boxes, findings) = (&code.config, &code.built, &code.boxes, &code.findings);
    let g = code.g();
    let mut notices: Vec<String> = config
        .notices
        .iter()
        .map(|k| format!("ig.yaml: `{k}` is no longer read; ignored"))
        .collect();
    let today = |old: Option<&MapFile>| code.today(old);
    let mut broken = false;
    let prior = prior(env);
    let read = match spec::read(env.files) {
        Ok(Some(s)) => match mode {
            Mode::Look => Ok(s),
            Mode::Analyse(ask) => {
                let cm = ask.is_some().then(|| compare(&s, boxes, g, prior.as_ref()));
                let nothing = cm.as_ref().is_some_and(|c| propose::to_read(c).is_empty());
                match (
                    ask.filter(|_| !nothing).map(|a| (consent(a, config), a)),
                    cm,
                ) {
                    _ if nothing => {
                        notices.push(propose::NOTHING_TO_READ.into());
                        Ok(s)
                    }
                    (Some((Some(agent), a)), Some(cm)) => {
                        let ev = Evidence::new(boxes, &built.extras.imports, config).for_spec();
                        notices.extend(propose::propose(
                            a,
                            agent,
                            &cm,
                            &ev,
                            env.files,
                            env.progress,
                            env.vcs.is_some_and(|v| v.head().is_some()),
                        ));
                        // the reading's edits are in ig/ now, so it is read again
                        Ok(spec::read(env.files).ok().flatten().unwrap_or(s))
                    }
                    (refused, _) => {
                        if let Some((None, a)) = refused {
                            notices.extend(refusal(a, config, false));
                        }
                        notices.push(NOTHING_TO_PROPOSE.into());
                        Ok(s)
                    }
                }
            }
        },
        Err(e) => {
            broken = true;
            notices.extend(e);
            notices.push(format!("{}/ left as is; fix it", spec::DIR));
            Err(today(None).0)
        }
        Ok(None) => {
            let (old, rejected) = file::load(env.files);
            let (mut m, reset) = today(old.as_ref());
            notices.extend(reset);
            match mode {
                Mode::Look => {
                    notices.extend(rejected);
                    notices.push(NO_SPEC_YET.into());
                    Err(m)
                }
                Mode::Analyse(ask) if rejected.is_empty() => {
                    if let Some(a) = ask {
                        let ev = Evidence::new(boxes, &built.extras.imports, config);
                        notices.extend(offer(a, &mut m, &ev, config, env.progress));
                        relift(&mut m, g, findings);
                    }
                    let from = if old.is_some() { file::MAP } else { "the code" };
                    let (said, wrote) = write_spec(env.files, &m, from)?;
                    notices.push(said);
                    broken |= !wrote;
                    match spec::read(env.files) {
                        Ok(Some(s)) => Ok(s),
                        Ok(None) => {
                            broken = true;
                            Err(m)
                        }
                        Err(e) => {
                            broken = true;
                            notices.extend(e);
                            Err(m)
                        }
                    }
                }
                Mode::Analyse(_) => {
                    broken = true;
                    notices.extend(rejected);
                    notices.push(format!(
                        "{} left as is; fix or delete it to let ig write {}/",
                        file::MAP,
                        spec::DIR
                    ));
                    Err(m)
                }
            }
        }
    };
    let mut m = match read {
        Ok(s) => code.over(&s, prior.as_ref()),
        Err(m) => m,
    };
    // before `apply`: what a connector drew is nothing the person can edit
    let judged = (!broken).then(|| {
        // a team kind file that does not read is already reported by the read
        let kinds = Kinds::load(env.files).unwrap_or_else(|_| Kinds::builtin().clone());
        let mut w = warnings(&m, &kinds);
        if let Ok((_, spec)) = spec::read::texts(env.files) {
            w.extend(spec::read::arrow_warnings(&spec));
        }
        w
    });
    let reads = read_all(config, connectors, env.files, env.progress);
    let live = apply(&mut m, &reads);
    notices.extend(live.notices);
    // what is not read now is read only when ig/ is written: no "ig's guess" banner
    m.boxes.iter_mut().for_each(|b| b.needs_reading = false);
    let ui = components(env.files, g, env.frontends, config);
    let tests =
        ig_core::workspace::globset(&config.tests).unwrap_or_else(|_| globset::GlobSet::empty());
    let (flows, flow_notices) =
        super::dataflow::arrows(env.files, config, &tests, g, &m, &built.schema);
    notices.extend(flow_notices);
    let mut v = view(env.files, &m, g, &ui, &built.schema, flows);
    notices.extend(built.schema_notices.iter().map(|n| format!("schema: {n}")));
    notices.append(&mut v.notices);
    if let Some(w) = judged {
        v.warnings = w;
    }
    v.warnings.extend(live.warnings);
    v.notices = notices;
    v.broken = broken;
    let (entries, notice) = super::edit::journal::entries(env.files);
    v.notices.extend(notice);
    v.proposals = proposals::proposals(&entries, &v.boxes);
    Ok(v)
}

/// The spec at HEAD: the `ig/*.kdl` and `ig/kinds/*.kdl` committed there, read in one batch;
/// None without a commit or when it does not read.
fn prior(env: &Env) -> Option<MapFile> {
    let vcs = env.vcs?;
    let head = vcs.head()?;
    let kinds = vcs.show_dir(&head, &format!("{}/kinds", spec::DIR));
    let texts: Vec<(String, Option<String>)> = (vcs.show_dir(&head, spec::DIR).into_iter())
        .chain(kinds)
        .filter(|(p, _)| p.ends_with(".kdl"))
        .map(|(p, t)| (p, Some(t)))
        .collect();
    if texts.is_empty() {
        return None;
    }
    spec::parse(texts).ok()
}

/// The code ig does not read (`origin::not_read`'s globs): the files git lists (none without
/// git) that a frontend handles and `v` did not read, outside ig.yaml's `ignore`, folders whose
/// name starts with `.` or is in `skip` (build output) and the repo root's own files.
pub fn unread(env: &Env, v: &View, skip: &[&str]) -> crate::Result<Vec<String>> {
    let Some(vcs) = env.vcs else {
        return Ok(vec![]);
    };
    let config = crate::config::load(env.files)?;
    let ignore = ig_core::workspace::globset(&config.ignore).unwrap_or_else(|_| GlobSet::empty());
    // a file, or a folder above it, ignored
    let ignored = |f: &str| {
        std::iter::successors(Some(f), |p| p.rsplit_once('/').map(|(d, _)| d))
            .any(|p| ignore.is_match(p))
    };
    let skipped = |f: &str| {
        let dirs = f.rsplit_once('/').map_or("", |(d, _)| d);
        dirs.is_empty() || (dirs.split('/')).any(|d| d.starts_with('.') || skip.contains(&d))
    };
    let listed = vcs.list_files();
    let left: Vec<&str> = (listed.iter().map(String::as_str))
        .filter(|f| !v.read.contains(*f) && !skipped(f) && !ignored(f))
        .filter(|f| env.frontends.iter().any(|fe| fe.handles(f, &config)))
        .collect();
    let read: BTreeSet<&str> = v.read.iter().map(String::as_str).collect();
    Ok(not_read(&read, &left))
}

/// `m`'s arrows lifted over its own boxes, and the marks that read them: an agent's or a
/// person's components are not ig's facts, so arrows lifted over the facts would end nowhere.
fn relift(m: &mut MapFile, g: &Graph, findings: &[ig_core::model::Finding]) {
    let live: Vec<_> = m.boxes.iter().filter(|b| !b.stale).map(as_fact).collect();
    m.arrows = arrows(&live, g);
    marks(m, findings);
}

/// `m`'s marks: the `rules` (with `findings`) and `risks` layers.
fn marks(m: &mut MapFile, findings: &[ig_core::model::Finding]) {
    m.marks = rules(m, findings);
    m.marks.extend(risks(m));
    sort_marks(&mut m.marks);
}

/// Writes `m` as the spec in `ig/` unless `validate` or the reader would reject it (nothing
/// is then written); the notice, and whether it was written (`from`: where its reading came
/// from).
fn write_spec(files: &dyn Files, m: &MapFile, from: &str) -> crate::Result<(String, bool)> {
    let not = |why: &str, e: Vec<String>| {
        let e = e.join("; ");
        Ok((format!("{}/ not written, {why}: {e}", spec::DIR), false))
    };
    if let Err(e) = file::validate(m) {
        return not("ig's map is not valid", e);
    }
    let mut out: Vec<(String, String)> = spec::write(m).into_iter().collect();
    let texts = out.iter().map(|(p, t)| (p.clone(), Some(t.clone())));
    if let Err(e) = spec::parse(texts.collect()) {
        return not("ig would not read it back", e);
    }
    // system.kdl last: an `ig/` without it is a broken spec, never a partial one read as whole
    out.sort_by_key(|(p, _)| p.ends_with("/system.kdl"));
    for (path, text) in out {
        files.write_atomic(&path, text.as_bytes())?;
    }
    Ok((
        format!(
            "wrote {}/: the intended architecture, from {from}; edit it, commit it",
            spec::DIR
        ),
        true,
    ))
}

#[cfg(test)]
mod tests;
