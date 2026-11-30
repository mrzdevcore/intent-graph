use super::*;
use crate::map::facts::{FactBox, Guess};
use crate::map::file::refresh;
use ig_core::config::Dataflow;
use ig_core::model::{Edge, Metrics, Node, Range, Table};
use ig_core::testing::MemFiles;

const CONFIG: &str = "tables:
  catalog: shop
  orders: ${.catalog}.sales.orders
  daily: ${.catalog}.reports.daily
reports:
  daily:
    inputs:
      orders:
        type: lakesource
        table: ${tables.orders}
      customers:
        type: pgsource
        name: customers
    outputs:
      daily:
        type: lakesink
        table: ${tables.daily}
";

fn node(id: &str, kind: &str) -> Node {
    Node {
        id: id.into(),
        kind: kind.into(),
        name: id.into(),
        file: id.split('#').next().unwrap_or(id).into(),
        range: Range {
            start_line: 1,
            end_line: 1,
        },
        parent: None,
        package: None,
        exported: false,
        hash: String::new(),
        metrics: Metrics {
            loc: 1,
            complexity: 0,
        },
        intents: vec![],
    }
}

fn fact(
    id: &str,
    parent: Option<&str>,
    level: Level,
    kind: BoxKind,
    title: &str,
    nodes: &[&str],
) -> FactBox {
    FactBox {
        id: id.into(),
        parent: parent.map(String::from),
        level,
        made_of: vec![],
        package: None,
        files: 0,
        nodes: nodes.iter().map(|n| n.to_string()).collect(),
        guess: Guess {
            kind,
            title: title.into(),
            pattern: None,
            slot: None,
            logo: None,
        },
    }
}

fn table(name: &str) -> Table {
    Table {
        name: name.into(),
        kind: "table".into(),
        source: "sql".into(),
        file: "migrations/1.sql".into(),
        range: Range {
            start_line: 1,
            end_line: 1,
        },
        columns: vec![],
        reads: vec![],
    }
}

// An entry's section belongs to the module a step runs, of those whose literals hold its keys;
// its reads and writes go to the schema's table, or to the store its type names.
#[test]
fn declared_reads_and_writes_go_from_the_code_and_its_step_to_the_tables() {
    let run = "src/reports/daily/main.py";
    let other = "src/monitor/check.py";
    let files = MemFiles::with(&[
        ("config/flows.yml", CONFIG),
        (run, "KEYS = (\"reports\", \"daily\")\n"),
        (other, "KEYS = ('reports', 'daily')\n"),
        ("src/unrelated.py", "x = \"reports\"\n"),
    ]);
    let step = "bundle.yml#job:report.daily";
    let mut g = Graph::empty();
    for m in [run, other, "src/unrelated.py"] {
        g.nodes.push(node(m, "module"));
    }
    g.nodes.push(node(step, "step"));
    g.edges.push(Edge {
        from: step.into(),
        to: run.into(),
        kind: "calls".into(),
        confidence: "resolved".into(),
        file: "bundle.yml".into(),
        line: 1,
        namespace: false,
        reexport: false,
        in_loop: false,
    });
    let facts = vec![
        fact("shop", None, Level::System, BoxKind::System, "Shop", &[]),
        fact(
            "pkg",
            Some("shop"),
            Level::Container,
            BoxKind::Service,
            "Pkg",
            &[],
        ),
        fact(
            "pkg/reports",
            Some("pkg"),
            Level::Component,
            BoxKind::Module,
            "Reports",
            &[run],
        ),
        fact(
            "pkg/monitor",
            Some("pkg"),
            Level::Component,
            BoxKind::Module,
            "Monitor",
            &[other],
        ),
        fact(
            "report",
            Some("shop"),
            Level::Container,
            BoxKind::Job,
            "Report",
            &[],
        ),
        fact(
            "report/daily",
            Some("report"),
            Level::Component,
            BoxKind::Module,
            "Daily",
            &[step],
        ),
        fact(
            "lake",
            Some("shop"),
            Level::Container,
            BoxKind::Store,
            "Databricks",
            &[],
        ),
        fact(
            "pg",
            Some("shop"),
            Level::Container,
            BoxKind::Store,
            "PostgreSQL",
            &[],
        ),
    ];
    let m = refresh(None, &facts, vec![], &[]).0;
    let db = Schema {
        dialect: Some("databricks".into()),
        tables: vec![table("shop.reports.daily"), table("shop.sales.orders")],
    };
    let config = Config {
        dataflow: Some(Dataflow {
            config: vec!["config/*.yml".into()],
            reads: "inputs".into(),
            writes: "outputs".into(),
            table: vec!["table".into(), "name".into()],
            stores: vec![("pgsource".into(), "postgres".into())],
        }),
        ..Config::default()
    };
    let (arrows, notices) = arrows(&files, &config, &GlobSet::empty(), &g, &m, &db);
    assert!(notices.is_empty(), "{notices:?}");
    let got: BTreeSet<(String, String, ArrowKind, Option<String>)> = (arrows.into_iter())
        .map(|a| (a.from, a.to, a.kind, a.label))
        .collect();
    let want = |f: &str, t: &str, k: ArrowKind, l: Option<&str>| {
        (f.to_string(), t.to_string(), k, l.map(String::from))
    };
    let expected: BTreeSet<_> = [
        want(
            "pkg/reports",
            "lake#shop.sales.orders",
            ArrowKind::Reads,
            None,
        ),
        want(
            "report/daily",
            "lake#shop.sales.orders",
            ArrowKind::Reads,
            None,
        ),
        want(
            "pkg/reports",
            "lake#shop.reports.daily",
            ArrowKind::Writes,
            None,
        ),
        want(
            "report/daily",
            "lake#shop.reports.daily",
            ArrowKind::Writes,
            None,
        ),
        want("pkg/reports", "pg", ArrowKind::Reads, Some("customers")),
        want("report/daily", "pg", ArrowKind::Reads, Some("customers")),
    ]
    .into_iter()
    .collect();
    assert_eq!(got, expected);
}

#[test]
fn only_whole_identifiers_count_as_literals() {
    let q = quoted("a = \"reports\"; b = 'x y'; c = \"\"; d = 'daily_v2'");
    assert_eq!(q.into_iter().collect::<Vec<_>>(), ["daily_v2", "reports"]);
}
