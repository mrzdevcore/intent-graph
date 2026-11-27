use super::super::agent;
use super::super::origin::Origin;
use super::*;
use crate::testing::{Fake, env};
use ig_core::testing::MemFiles;

#[test]
fn notices_reach_the_view_and_a_rejected_map_is_kept() {
    let files = MemFiles::with(&[
        ("ig.yaml", "complexityMax: 9\n"),
        ("src/a.ts", "export function f() {}\n"),
        (file::MAP, "{ not json"),
    ]);
    let v = analyse(&env(&files, None, &Fake), None).unwrap();
    assert!(v.notices[0].contains("complexityMax"), "{:?}", v.notices);
    assert!(
        v.notices.iter().any(|n| n.contains("left as is")),
        "{:?}",
        v.notices
    );
    assert_eq!(files.read(file::MAP).as_deref(), Some("{ not json"));
    assert!(
        files.read("ig/system.kdl").is_none(),
        "its reading is not lost"
    );
    assert!(v.broken, "no spec, none written");
}

#[test]
fn analyse_writes_ig_once_and_run_never_writes() {
    let files = MemFiles::with(&[("src/a.ts", "export function f() {}\n")]);
    let v = run(&env(&files, None, &Fake)).unwrap();
    assert!(files.read("ig/system.kdl").is_none());
    assert!(!v.broken);
    assert!(!v.boxes.is_empty(), "the map of the code");
    assert!(
        v.notices.iter().any(|n| n.contains("run `ig analyse`")),
        "{:?}",
        v.notices
    );
    let v = analyse(&env(&files, None, &Fake), None).unwrap();
    assert!(
        v.notices.iter().any(|n| n.starts_with("wrote ig/")),
        "{:?}",
        v.notices
    );
    // a root package is written with its own folders, not `**`
    let pkg = files.read("ig/pkg.kdl").unwrap();
    assert!(pkg.contains("at \"src/**\"\n"), "{pkg}");
    let before = files.read("ig/system.kdl").unwrap();
    files
        .write_atomic("lib/c.ts", b"export const y = 2;\n")
        .unwrap(); // outside every `at`: drift
    let v = analyse(&env(&files, None, &Fake), None).unwrap();
    assert_eq!(files.read("ig/system.kdl").unwrap(), before);
    assert_eq!(files.read("ig/pkg.kdl").unwrap(), pkg);
    assert!(
        v.notices.iter().any(|n| n == agent::NOTHING_TO_PROPOSE),
        "{:?}",
        v.notices
    );
    let v = run(&env(&files, None, &Fake)).unwrap();
    assert_eq!(files.read("ig/system.kdl").unwrap(), before);
    assert!(v.boxes.iter().any(|b| b.origin == Origin::Drift));
    assert!(!v.notices.iter().any(|n| n.starts_with("wrote ig/")));
    assert!(v.boxes.iter().all(|b| !b.needs_reading));
    assert!(
        files.read(file::MAP).is_none(),
        "the map file is never written"
    );
}

#[test]
fn a_map_json_is_migrated_with_its_readings() {
    let files = MemFiles::with(&[("src/a.ts", "export function f() {}\n")]);
    let e = env(&files, None, &Fake);
    let cfg = crate::config::load(&files).unwrap();
    let built = crate::graph(&e, &files, &cfg, None).unwrap();
    let b = super::super::facts(&built.workspace, &built.graph, &cfg);
    let mut m = refresh(None, &b, arrows(&b, &built.graph), &[]).0;
    let sys = (m.boxes.iter_mut())
        .find(|b| b.level == super::super::Level::System)
        .unwrap();
    sys.title = Field::person("Core".into());
    sys.pinned.push("title".into());
    file::save(&files, &m).unwrap();
    let map = files.read(file::MAP).unwrap();
    let v = analyse(&e, None).unwrap();
    assert!(
        files
            .read("ig/system.kdl")
            .unwrap()
            .contains("title=\"Core\"")
    );
    assert!(
        v.notices.iter().any(|n| n.contains("from .ig/map.json")),
        "{:?}",
        v.notices
    );
    assert_eq!(files.read(file::MAP).unwrap(), map, "left where it is");
}

#[test]
fn a_broken_spec_is_reported_and_kept() {
    let files = MemFiles::with(&[
        ("src/a.ts", "export function f() {}\n"),
        ("ig/system.kdl", "system {"),
    ]);
    let v = run(&env(&files, None, &Fake)).unwrap();
    assert!(
        v.notices.iter().any(|n| n.starts_with("ig/system.kdl:")),
        "{:?}",
        v.notices
    );
    assert!(v.notices.iter().any(|n| n == "ig/ left as is; fix it"));
    assert!(!v.boxes.is_empty(), "the code is still drawn");
    assert_eq!(files.read("ig/system.kdl").as_deref(), Some("system {"));
}

#[test]
fn a_function_box_carries_its_code() {
    let (ws, g, cfg) = crate::map::shop::load();
    let b = super::super::facts(&ws, &g, &cfg);
    let m = refresh(None, &b, arrows(&b, &g), &[]).0;
    let f = g.nodes.iter().find(|n| n.kind == "function").unwrap();
    let (a, z) = (f.range.start_line, f.range.end_line);
    let src: String = (1..=z + 2).map(|i| format!("line {i}\n")).collect();
    let v = view(
        &MemFiles::with(&[(f.file.as_str(), src.as_str())]),
        &m,
        &g,
        &[],
        &Default::default(),
        vec![],
    );
    let s = &v.sources[&f.id];
    assert_eq!((s.file.as_str(), s.line), (f.file.as_str(), a));
    let want: Vec<String> = (a..=z).map(|i| format!("line {i}")).collect();
    assert_eq!(s.text, want.join("\n"));
    assert!(
        v.sources.values().all(|s| s.file == f.file),
        "unreadable files have none"
    );
}

#[test]
fn arrows_end_at_the_components_an_agent_drew() {
    let (ws, g, cfg) = crate::map::shop::load();
    let b = super::super::facts(&ws, &g, &cfg);
    let mut old = refresh(None, &b, arrows(&b, &g), &[]).0;
    // an agent renamed every component: same files, its own ids
    for x in old
        .boxes
        .iter_mut()
        .filter(|x| x.level == super::super::Level::Component)
    {
        x.id = format!("{}-read", x.id);
        x.made_of_source = file::Source::Agent;
    }
    let (mut m, _) = refresh(Some(&old), &b, arrows(&b, &g), &[]);
    relift(&mut m, &g, &[]);
    let ids: HashSet<&str> = m.boxes.iter().map(|x| x.id.as_str()).collect();
    assert!(m.arrows.iter().any(|a| a.from.ends_with("-read")));
    assert!(
        (m.arrows.iter()).all(|a| ids.contains(a.from.as_str()) && ids.contains(a.to.as_str())),
        "{:?}",
        m.arrows
    );
}

#[test]
fn an_invalid_map_is_never_written() {
    let files = MemFiles::with(&[]);
    let mut m = MapFile {
        version: 2,
        boxes: vec![],
        arrows: vec![],
        marks: vec![],
    };
    let (n, wrote) = write_spec(&files, &m, "the code").unwrap();
    assert!(n.contains("not written") && n.contains("version 2"), "{n}");
    assert!(!wrote);
    assert!(files.glob(&["ig/*".into()]).unwrap().is_empty());
    let (ws, g, cfg) = crate::map::shop::load();
    let b = super::super::facts(&ws, &g, &cfg);
    m = refresh(None, &b, arrows(&b, &g), &[]).0;
    let (n, wrote) = write_spec(&files, &m, "the code").unwrap();
    assert!(n.starts_with("wrote ig/") && wrote, "{n}");
}

#[test]
fn a_spec_ig_would_reject_is_never_written() {
    let (ws, g, cfg) = crate::map::shop::load();
    let b = super::super::facts(&ws, &g, &cfg);
    let mut m = refresh(None, &b, arrows(&b, &g), &[]).0;
    // an arrow to no box passes the map's checks but not the reader's
    let mut a = m.arrows[0].clone();
    (a.id, a.to) = (format!("{}->nowhere", a.from), "nowhere".into());
    m.arrows.push(a);
    assert!(file::validate(&m).is_ok());
    let files = MemFiles::with(&[]);
    let (n, wrote) = write_spec(&files, &m, "the code").unwrap();
    assert!(n.starts_with("ig/ not written") && !wrote, "{n}");
    assert!(files.glob(&["ig/*".into()]).unwrap().is_empty());
}

#[test]
fn the_view_carries_the_kinds_and_its_own_warnings() {
    let files = MemFiles::with(&[("src/a.ts", "export function f() {}\n")]);
    analyse(&env(&files, None, &Fake), None).unwrap();
    let sys = files.read("ig/system.kdl").unwrap();
    let sys = sys.replacen("{\n", "{\n  usecase \"lonely\" title=\"Lonely\"\n", 1);
    files.write_atomic("ig/system.kdl", sys.as_bytes()).unwrap();
    files
        .write_atomic(
            "ig/kinds/iot-device.kdl",
            b"kind \"iot-device\" is=\"service\" title=\"IoT device\" means=\"A device in the field\" { property \"firmware\" required=#true }\n",
        )
        .unwrap();
    let v = run(&env(&files, None, &Fake)).unwrap();
    let iot = v.kinds.iter().find(|k| k.name == "iot-device").unwrap();
    assert_eq!((iot.base.as_str(), iot.role), ("service", "run"));
    assert!(iot.custom && iot.props.iter().any(|p| p.name == "firmware" && p.required));
    let model = v.kinds.iter().find(|k| k.name == "model").unwrap();
    let hosted = model.props.iter().find(|p| p.name == "hosted").unwrap();
    assert_eq!(hosted.one_of, ["local", "hosted"]);
    assert!(
        v.kinds.iter().all(|k| k.name != "file"),
        "no code-level kinds"
    );
    assert_eq!(
        v.warnings,
        ["`lonely`: a usecase sits inside a running block"]
    );
    assert!(
        v.notices.iter().all(|n| !n.contains("lonely")),
        "{:?}",
        v.notices
    );
    let json = serde_json::to_value(&v).unwrap();
    assert_eq!(json["kinds"][0]["name"], "system");
    assert!(
        json["kinds"]
            .as_array()
            .unwrap()
            .iter()
            .any(|k| k["props"][0]["oneOf"].is_array())
    );
    assert_eq!(json["warnings"][0], v.warnings[0]);
}

#[test]
fn the_spec_at_head_reads_with_its_team_kinds() {
    let files = MemFiles::with(&[]);
    let show = |p: &str, t: &str| (("h".to_string(), p.to_string()), t.to_string());
    let vcs = ig_core::testing::FakeVcs {
        head: Some("h".into()),
        shows: [
            show(
                "ig/system.kdl",
                "system \"shop\" title=\"Shop\" {\n    at \"**\"\n    iot-device \"probe\" title=\"Probe\"\n}\n",
            ),
            show(
                "ig/kinds/iot-device.kdl",
                "kind \"iot-device\" is=\"service\" title=\"IoT device\" means=\"A device\"\n",
            ),
        ]
        .into(),
        ..Default::default()
    };
    let m = prior(&env(&files, Some(&vcs), &Fake)).expect("HEAD's spec reads");
    assert!(m.boxes.iter().any(|b| b.id == "probe"));
}

#[test]
fn every_arrow_between_groups_is_kept_under_the_one_drawn() {
    let spec = r#"system "system" title="Lab" {
    at "**"
    group "host" title="Host" {
        service "traefik" title="Traefik" {
            calls "a"
            calls "b"
            calls "c"
        }
    }
    group "public" title="Public" {
        service "a" title="A"
        service "b" title="B"
    }
    group "other" title="Other" {
        service "c" title="C"
    }
}
"#;
    let layer = r#"{"layer": "state", "marks": [{"target": "traefik->b", "state": "down"}]}"#;
    let files = MemFiles::with(&[("ig/system.kdl", spec), (".ig/layers/state.json", layer)]);
    let v = run(&env(&files, None, &Fake)).unwrap();
    assert!(!v.broken, "{:?}", v.notices);
    let drawn = (v.arrows.iter())
        .find(|a| (a.from.as_str(), a.to.as_str()) == ("host", "public"))
        .unwrap();
    let parts: Vec<(&str, &str)> = (drawn.parts.iter())
        .map(|p| (p.from.as_str(), p.to.as_str()))
        .collect();
    assert_eq!(parts, [("traefik", "a"), ("traefik", "b")]);
    assert_eq!(drawn.label.as_deref(), Some("2 calls"));
    // a layer's word on a route reaches the arrow that stands for it
    let down: Vec<&str> = (v.marks.iter())
        .filter(|k| k.layer == "state")
        .map(|k| k.target.as_str())
        .collect();
    assert_eq!(down, [drawn.id.as_str()], "{:?}", v.notices);
    // the plan says what ig/ says, not the groups the arrows are drawn between
    let plan = super::super::origin::plan_of(&v.boxes, &v.arrows, &[]);
    assert_eq!(
        plan.build,
        [
            "to build: traefik calls a",
            "to build: traefik calls b",
            "to build: traefik calls c",
        ]
    );
}

#[test]
fn architecture_never_writes_and_reports_the_spec() {
    use super::super::diff::SpecSide;
    let files = MemFiles::with(&[("src/a.ts", "export function f() {}\n")]);
    let snapshot = || files.files.lock().unwrap().clone();
    let before = snapshot();
    let s = architecture(&env(&files, None, &Fake), true, None).unwrap();
    assert!(matches!(s.spec, SpecSide::Missing));
    assert!(!s.arch.boxes.is_empty(), "the map of the code");
    assert_eq!(snapshot(), before, "nothing written");

    analyse(&env(&files, None, &Fake), None).unwrap();
    let before = snapshot();
    let e = env(&files, None, &Fake);
    let with = architecture(&e, true, None).unwrap();
    let SpecSide::Read(spec) = &with.spec else {
        panic!("ig/ reads")
    };
    assert_eq!(
        with.arch.boxes.len(),
        spec.boxes.len(),
        "the spec's boxes, no drift"
    );
    let code = architecture(&e, false, None).unwrap();
    assert!(matches!(code.spec, SpecSide::Read(_)), "still reported");
    let ids = |m: &MapFile| m.boxes.iter().map(|b| b.id.clone()).collect::<Vec<_>>();
    assert_eq!(
        ids(&code.arch),
        ids(&architecture(
            &env(
                &MemFiles::with(&[("src/a.ts", "export function f() {}\n")]),
                None,
                &Fake
            ),
            true,
            None
        )
        .unwrap()
        .arch),
        "the code-only map"
    );
    assert_eq!(snapshot(), before, "nothing written");

    let files = MemFiles::with(&[
        ("src/a.ts", "export function f() {}\n"),
        ("ig/system.kdl", "system {"),
    ]);
    let before = files.files.lock().unwrap().clone();
    let s = architecture(&env(&files, None, &Fake), true, None).unwrap();
    let SpecSide::Broken(e) = &s.spec else {
        panic!("broken")
    };
    assert!(e.starts_with("ig/system.kdl:"), "{e}");
    assert!(!s.arch.boxes.is_empty());
    assert_eq!(*files.files.lock().unwrap(), before);
}

#[test]
fn view_sends_arrow_kinds_and_rules() {
    let files = MemFiles::with(&[("src/a.ts", "export function f() {}\n")]);
    analyse(&env(&files, None, &Fake), None).unwrap();
    let v = run(&env(&files, None, &Fake)).unwrap();
    assert_eq!(v.arrow_kinds.len(), 7);
    assert!(v.arrow_kinds.iter().all(|k| k.name != "bundle"));
    let writes = v.arrow_kinds.iter().find(|k| k.name == "writes").unwrap();
    assert_eq!(
        (writes.to.as_slice(), writes.from.is_empty()),
        (&["store".to_string()][..], true)
    );
    let json = serde_json::to_value(&v).unwrap();
    assert_eq!(json["arrowKinds"][3]["name"], "writes");
}

#[test]
fn an_arrows_note_and_context_in_ig_reach_the_view() {
    let spec = r#"system "system" title="Lab" {
    at "**"
    service "api" title="API" {
        at "src/api/**"
        calls "db" label="save" note="retries twice" context="Idempotent writes only."
    }
    store "db" title="DB"
    group "host" title="Host" {
        service "edge" title="Edge" {
            calls "api" note="through the gateway"
        }
    }
}
"#;
    let files = MemFiles::with(&[
        ("ig/system.kdl", spec),
        ("src/api/a.ts", "export function f() {}\n"),
    ]);
    let v = run(&env(&files, None, &Fake)).unwrap();
    assert!(!v.broken, "{:?}", v.notices);
    let json = serde_json::to_value(&v).unwrap();
    let arrow = |from: &str, to: &str| {
        (json["arrows"].as_array().unwrap().iter())
            .find(|a| a["from"] == from && a["to"] == to)
            .cloned()
            .unwrap_or_else(|| panic!("no {from}->{to} in {:#}", json["arrows"]))
    };
    let a = arrow("api", "db");
    assert_eq!(a["note"], "retries twice");
    assert_eq!(a["context"], "Idempotent writes only.");
    assert_eq!(a["label"], "save");
    assert_eq!(a["written"], "ig/system.kdl:5");
    let lifted = arrow("host", "api");
    assert_eq!(lifted["parts"][0]["note"], "through the gateway");
    assert_eq!(lifted["parts"][0]["written"], "ig/system.kdl:10");
}

#[test]
fn a_minified_line_is_cut_in_every_snippet() {
    let long = "x".repeat(100_000);
    let files = MemFiles::with(&[("dist/app.js", &format!("{long}\nshort\n"))]);
    let span = |id: &str| {
        let r = Range {
            start_line: 1,
            end_line: 2,
        };
        (id.to_string(), "dist/app.js".to_string(), r, 1)
    };
    let got = snippets(&files, &[span("a"), span("b")]);
    for s in got.values() {
        let first = s.text.lines().next().unwrap();
        assert!(first.chars().count() <= SNIPPET_LINE + 1, "{}", first.len());
        assert!(first.ends_with('…'));
        assert_eq!(s.text.lines().nth(1), Some("short"));
    }
}
