//! Past 12 containers the root is grouped: the packages by top folder (`apps/`, `packages/`),
//! then the outside systems into one box, then the smallest into `other`. A grouped container
//! becomes a component of its group; its own components are not shown. A group of more than 12
//! is split again into clusters of the packages that use each other most.

use super::{BoxKind, FactBox, Level, MAX_COMPONENTS, cap, guess, slug};
use ig_core::model::Graph;
use std::collections::{BTreeMap, HashMap, HashSet};

/// A box at the root: one container, or a group of them (id base, title, kind).
struct Unit {
    group: Option<(String, String, BoxKind)>,
    members: Vec<FactBox>,
}

pub(super) fn group_containers(out: &mut Vec<FactBox>, g: &Graph) {
    let is_top = |b: &FactBox| b.level == Level::Container;
    if out.iter().filter(|b| is_top(b)).count() <= MAX_COMPONENTS {
        return;
    }
    let (tops, mut rest): (Vec<FactBox>, Vec<FactBox>) = out.drain(..).partition(is_top);
    let mut units: Vec<Unit> = vec![];
    let mut outside = vec![];
    let mut by_top: BTreeMap<String, Vec<FactBox>> = BTreeMap::new();
    for c in tops {
        let top = c
            .made_of
            .first()
            .and_then(|g| g.split_once('/'))
            .map(|t| t.0);
        match (&c.package, top) {
            (Some(_), Some(t)) => by_top.entry(t.to_string()).or_default().push(c),
            (Some(_), None) => units.push(plain(c)),
            (None, _) => outside.push(c),
        }
    }
    for (top, members) in by_top {
        units.push(if members.len() == 1 {
            plain(members.into_iter().next().unwrap())
        } else {
            let title = format!("{top} ({} packages)", members.len());
            Unit {
                group: Some((slug(&top, "group"), title, BoxKind::Group)),
                members,
            }
        });
    }
    if units.len() + outside.len() > MAX_COMPONENTS && outside.len() > 1 {
        let title = format!("Outside ({} systems)", outside.len());
        units.push(Unit {
            group: Some(("outside".into(), title, BoxKind::External)),
            members: outside,
        });
    } else {
        units.extend(outside.into_iter().map(plain));
    }
    if units.len() > MAX_COMPONENTS {
        units.sort_by_key(|u| std::cmp::Reverse(files_of(&u.members)));
        let merged: Vec<FactBox> = units
            .split_off(MAX_COMPONENTS - 1)
            .into_iter()
            .flat_map(|u| u.members)
            .collect();
        let title = format!("Other ({} containers)", merged.len());
        units.push(Unit {
            group: Some(("other".into(), title, BoxKind::Group)),
            members: merged,
        });
    }
    let mut taken: HashSet<String> = units
        .iter()
        .filter(|u| u.group.is_none())
        .map(|u| u.members[0].id.clone())
        .chain(["system".to_string()])
        .collect();
    for u in units {
        let Some((base, title, kind)) = u.group else {
            out.extend(u.members);
            continue;
        };
        let mut id = base.clone();
        for n in 2.. {
            if taken.insert(id.clone()) {
                break;
            }
            id = format!("{base}-{n}");
        }
        let mut nodes: Vec<String> = u.members.iter().flat_map(|m| m.nodes.clone()).collect();
        nodes.sort();
        out.push(FactBox {
            id: id.clone(),
            parent: Some("system".into()),
            level: Level::Container,
            made_of: u.members.iter().flat_map(|m| m.made_of.clone()).collect(),
            package: None,
            files: files_of(&u.members),
            nodes,
            guess: guess(kind, title, None, None),
        });
        let gone: HashSet<&str> = u.members.iter().map(|m| m.id.as_str()).collect();
        rest.retain(|b| !b.parent.as_deref().is_some_and(|p| gone.contains(p)));
        if kind != BoxKind::Group || u.members.len() <= MAX_COMPONENTS {
            let mut kids: Vec<FactBox> = u.members.iter().map(|m| kid(&id, m)).collect();
            cap(&mut kids, &id, None, None, "containers");
            out.extend(kids);
            continue;
        }
        let (linked, other) = clusters(&u.members, g);
        let other = (!other.is_empty()).then_some((other, true));
        for (c, is_other) in linked.into_iter().map(|c| (c, false)).chain(other) {
            if let [one] = c.as_slice() {
                out.push(kid(&id, one));
                continue;
            }
            let hub = c[0];
            // a group of the outer level: its id is a slug of its own, unique in the map
            let base = if is_other {
                format!("{id}-other")
            } else {
                format!("{}-group", hub.id)
            };
            let mut cid = base.clone();
            for n in 2.. {
                if taken.insert(cid.clone()) {
                    break;
                }
                cid = format!("{base}-{n}");
            }
            let mut nodes: Vec<String> = c.iter().flat_map(|m| m.nodes.clone()).collect();
            nodes.sort();
            let title = if is_other {
                format!("Other ({} containers)", c.len())
            } else {
                format!("{} & {} more", hub.guess.title, c.len() - 1)
            };
            out.push(FactBox {
                id: cid.clone(),
                parent: Some(id.clone()),
                level: Level::Container,
                made_of: c.iter().flat_map(|m| m.made_of.clone()).collect(),
                package: None,
                files: c.iter().map(|m| m.files).sum(),
                nodes,
                guess: guess(BoxKind::Group, title, None, None),
            });
            let mut kids: Vec<FactBox> = c.iter().map(|m| kid(&cid, m)).collect();
            cap(&mut kids, &cid, None, None, "containers");
            out.extend(kids);
        }
    }
    out.extend(rest);
}

/// Container `m` as a component of group `parent`.
fn kid(parent: &str, m: &FactBox) -> FactBox {
    FactBox {
        id: format!("{parent}/{}", m.id),
        parent: Some(parent.to_string()),
        level: Level::Component,
        guess: super::Guess {
            pattern: None,
            slot: None,
            ..m.guess.clone()
        },
        ..m.clone()
    }
}

/// `ms` in at most 12 boxes: clusters of the members linked to others, merged pair by pair (the
/// pair with the most edges per pair of members first) until they leave a slot for the members
/// linked to none; those fill the slots left, biggest first, and the rest go to an `other` list
/// (the last box). Each cluster lists its most used member (edges into it) first.
fn clusters<'m>(ms: &'m [FactBox], g: &Graph) -> (Vec<Vec<&'m FactBox>>, Vec<&'m FactBox>) {
    let n = ms.len();
    let of: HashMap<&str, usize> = (ms.iter().enumerate())
        .flat_map(|(i, m)| m.nodes.iter().map(move |x| (x.as_str(), i)))
        .collect();
    let module = |id: &str| id.split('#').next().unwrap_or(id).to_string();
    let mut w = vec![vec![0u32; n]; n];
    let mut used = vec![0u32; n];
    for e in &g.edges {
        if let (Some(&a), Some(&b)) = (
            of.get(module(&e.from).as_str()),
            of.get(module(&e.to).as_str()),
        ) && a != b
        {
            w[a][b] += 1;
            w[b][a] += 1;
            used[b] += 1;
        }
    }
    // a member linked to none of the others joins no cluster: it goes to `other`
    let (mut cs, alone): (Vec<Vec<usize>>, Vec<Vec<usize>>) = (0..n)
        .map(|i| vec![i])
        .partition(|c| w[c[0]].iter().any(|&x| x > 0));
    let slots = MAX_COMPONENTS - usize::from(!alone.is_empty());
    // greedy modularity (Clauset-Newman-Moore): a link to a member everyone uses counts less;
    // a cluster stays within 12 members while another merge is possible
    let deg: Vec<f64> = w.iter().map(|r| r.iter().sum::<u32>() as f64).collect();
    let total: f64 = deg.iter().sum::<f64>().max(1.0);
    while cs.len() > slots {
        let mut best: Option<(usize, usize, bool, f64)> = None;
        for i in 0..cs.len() {
            for j in i + 1..cs.len() {
                let links: u32 = cs[i]
                    .iter()
                    .flat_map(|&a| cs[j].iter().map(move |&b| (a, b)))
                    .map(|(a, b)| w[a][b])
                    .sum();
                if links == 0 {
                    continue;
                }
                let d = |c: &[usize]| c.iter().map(|&k| deg[k]).sum::<f64>();
                let gain = links as f64 / total - d(&cs[i]) * d(&cs[j]) / (total * total);
                let fits = cs[i].len() + cs[j].len() <= MAX_COMPONENTS;
                if best.is_none_or(|(_, _, f, s)| (fits, gain) > (f, s)) {
                    best = Some((i, j, fits, gain));
                }
            }
        }
        let Some(best) = best else {
            break;
        };
        let b = cs.remove(best.1);
        cs[best.0].extend(b);
    }
    // the members linked to none fill the slots left, biggest first; the rest go to `other`
    let files = |c: &[usize]| c.iter().map(|&i| ms[i].files).sum::<u32>();
    cs.sort_by_key(|c| std::cmp::Reverse(files(c)));
    let mut alone = alone;
    alone.sort_by_key(|c| std::cmp::Reverse(files(c)));
    cs.extend(alone);
    let mut rest = vec![];
    if cs.len() > MAX_COMPONENTS {
        rest = cs.split_off(MAX_COMPONENTS - 1).concat();
    }
    let order = |mut c: Vec<usize>| -> Vec<&'m FactBox> {
        c.sort_by(|&a, &b| {
            (used[b], ms[b].files, &ms[a].id).cmp(&(used[a], ms[a].files, &ms[b].id))
        });
        c.into_iter().map(|i| &ms[i]).collect()
    };
    (cs.into_iter().map(order).collect(), order(rest))
}

fn files_of(ms: &[FactBox]) -> u32 {
    ms.iter().map(|m| m.files).sum()
}

fn plain(c: FactBox) -> Unit {
    Unit {
        group: None,
        members: vec![c],
    }
}
