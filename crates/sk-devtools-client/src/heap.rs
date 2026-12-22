//! Reads JavaScriptCore heap snapshots: what each object retains, what keeps it alive, and what
//! changed between two of them. An isolate that runs untrusted code can write a snapshot, so the
//! numbers in it are checked before they index anything.

use serde::{
    de::{self, DeserializeSeed, IgnoredAny, MapAccess, SeqAccess, Visitor},
    Deserialize, Deserializer,
};
use sk_devtools_proto::heap::{Change, Group, Object, Omitted, Path, Retainers, Step};
use std::{
    collections::HashMap,
    fmt,
    io::{self, Read, Write},
};

/// Bytes of JSON: about ten million objects.
const MAX_BYTES: u64 = 1 << 30;
const MAX_NODES: usize = 30_000_000;
const MAX_EDGES: usize = 150_000_000;
/// Entries and bytes in one list of names.
const MAX_LABELS: usize = 4_000_000;
const MAX_LABEL_BYTES: usize = 256 << 20;
/// Characters kept of a name.
const MAX_LABEL: usize = 256;
/// Steps of a path next to the object and next to the root.
const NEAR: usize = 40;
const FAR: usize = 10;
const NONE: u32 = u32::MAX;
const INTERNAL: u8 = 1;

const EDGE_INTERNAL: u8 = 0;
const EDGE_PROPERTY: u8 = 1;
const EDGE_INDEX: u8 = 2;
const EDGE_VARIABLE: u8 = 3;

/// Packs a snapshot for [`Graph::unpack`]: the detached elements as `(node id, tag)` and the
/// engine's JSON.
pub fn pack(detached: &[(u32, String)], json: &str) -> io::Result<Vec<u8>> {
    let mut gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    serde_json::to_writer(&mut gzip, detached)?;
    gzip.write_all(b"\n")?;
    gzip.write_all(json.as_bytes())?;
    gzip.finish()
}

#[derive(Clone, Copy)]
struct Node {
    id: u32,
    size: u32,
    class: u32,
    flags: u8,
}

/// Lists of `u32`, one per node, in one allocation.
struct Lists {
    start: Vec<u32>,
    items: Vec<u32>,
}
impl Lists {
    /// Puts each `0..n` for which `list` names a list into it, in order.
    fn new(lists: usize, n: usize, list: impl Fn(usize) -> u32) -> Self {
        let mut start = vec![0u32; lists + 1];
        for i in 0..n {
            if let Some(count) = start.get_mut(list(i) as usize + 1) {
                *count += 1
            }
        }
        for i in 0..lists {
            start[i + 1] += start[i]
        }
        let mut next = start.clone();
        let mut items = vec![0u32; start[lists] as usize];
        for i in 0..n {
            let to = list(i) as usize;
            if to < lists {
                items[next[to] as usize] = i as u32;
                next[to] += 1
            }
        }
        Self { start, items }
    }
    fn get(&self, i: u32) -> &[u32] {
        &self.items[self.start[i as usize] as usize..self.start[i as usize + 1] as usize]
    }
}

#[derive(Clone, Copy)]
struct Edge {
    from: u32,
    to: u32,
    data: u32,
    kind: u8,
}

/// Which objects a list is about.
#[derive(Clone, Copy)]
pub enum Filter<'a> {
    Class(&'a str),
    /// The objects of a class that `base` does not have.
    Added(&'a str, &'a Graph),
    Detached(&'a str),
}

/// A snapshot. Nodes are indexes into `nodes`; node 0 is the root.
pub struct Graph {
    nodes: Vec<Node>,
    /// Node indexes by id, when the ids are not in order already.
    by_id: Option<Vec<u32>>,
    classes: Vec<String>,
    names: Vec<String>,
    edges: Vec<Edge>,
    /// Edge indexes by the node they point to.
    into: Lists,
    /// The nodes each one dominates directly.
    dominated: Lists,
    retained: Vec<u64>,
    /// The edge towards the root on each node's cheapest path, and that path's cost.
    up: Vec<u32>,
    cost: Vec<u32>,
    detached: Vec<(u32, String)>,
}

impl Graph {
    pub fn unpack(packed: &[u8]) -> Result<Self, String> {
        let mut text = Vec::new();
        flate2::read::GzDecoder::new(packed)
            .take(MAX_BYTES + 1)
            .read_to_end(&mut text)
            .map_err(|e| format!("The snapshot arrived damaged: {e}."))?;
        if text.len() as u64 > MAX_BYTES {
            return Err(format!(
                "The snapshot is larger than {} MB and cannot be opened.",
                MAX_BYTES >> 20
            ));
        }
        let line = text.iter().position(|&b| b == b'\n').unwrap_or_default();
        let broken = |e: serde_json::Error| format!("The snapshot is damaged: {e}.");
        let detached = labels(|(node, Label(tag)): (u32, Label)| (tag.len(), (node, tag)))
            .deserialize(&mut serde_json::Deserializer::from_slice(&text[..line]))
            .map_err(broken)?;
        let raw: Raw = serde_json::from_slice(&text[line..]).map_err(broken)?;
        drop(text);
        Self::new(raw, detached).map_err(|e| format!("The snapshot is damaged: {e}."))
    }

    fn new(raw: Raw, detached: Vec<(u32, String)>) -> Result<Self, &'static str> {
        let Raw {
            classes,
            edge_types,
            names,
            nodes,
            edges,
        } = raw;
        if nodes.first().is_none_or(|n| n.id != 0) {
            return Err("it has no root");
        }
        if nodes.iter().any(|n| n.class as usize >= classes.len()) {
            return Err("an object has no constructor");
        }
        let by_id = if nodes.is_sorted_by(|a, b| a.id < b.id) {
            None
        } else {
            let mut order: Vec<u32> = (0..nodes.len() as u32).collect();
            order.sort_unstable_by_key(|&i| nodes[i as usize].id);
            if !order.is_sorted_by(|&a, &b| nodes[a as usize].id < nodes[b as usize].id) {
                return Err("two objects have the same number");
            }
            Some(order)
        };
        let mut graph = Self {
            nodes,
            by_id,
            classes,
            names,
            edges: vec![],
            into: Lists::new(0, 0, |_| NONE),
            dominated: Lists::new(0, 0, |_| NONE),
            retained: vec![],
            up: vec![],
            cost: vec![],
            detached,
        };
        let table = graph.table();
        let kinds: Vec<u8> = edge_types
            .iter()
            .map(|t| match t.as_str() {
                "Property" => EDGE_PROPERTY,
                "Index" => EDGE_INDEX,
                "Variable" => EDGE_VARIABLE,
                _ => EDGE_INTERNAL,
            })
            .collect();
        for mut edge in edges {
            let node = |id: u32| match &table {
                Some(table) => table.get(id as usize).copied().filter(|&i| i != NONE),
                None => graph.index(id),
            };
            let (Some(from), Some(to)) = (node(edge.from), node(edge.to)) else {
                return Err("a reference points at no object");
            };
            edge.kind = *kinds
                .get(edge.kind as usize)
                .ok_or("a reference has no type")?;
            if matches!(edge.kind, EDGE_PROPERTY | EDGE_VARIABLE)
                && edge.data as usize >= graph.names.len()
            {
                return Err("a reference has no name");
            }
            (edge.from, edge.to) = (from, to);
            graph.edges.push(edge)
        }
        graph.edges.shrink_to_fit();
        let n = graph.nodes.len();
        let edges = &graph.edges;
        let out = Lists::new(n, edges.len(), |i| edges[i].from);
        graph.into = Lists::new(n, edges.len(), |i| edges[i].to);
        (graph.up, graph.cost) = cheapest(edges, &out, n);
        let dominators = dominators(edges, &out, &graph.into, n);
        let mut retained: Vec<u64> = graph.nodes.iter().map(|n| n.size as u64).collect();
        for &(node, by) in dominators.iter().rev() {
            if by != NONE {
                retained[by as usize] += retained[node as usize]
            }
        }
        graph.retained = retained;
        let mut by = vec![NONE; n];
        for &(node, dominator) in &dominators {
            by[node as usize] = dominator
        }
        graph.dominated = Lists::new(n, n, |i| by[i]);
        Ok(graph)
    }

    /// Node indexes by id, unless the ids are too sparse for one.
    fn table(&self) -> Option<Vec<u32>> {
        let largest = self.nodes.iter().map(|n| n.id).max()? as usize;
        if largest > self.nodes.len().saturating_mul(16).max(1 << 20) {
            return None;
        }
        let mut table = vec![NONE; largest + 1];
        for (i, node) in self.nodes.iter().enumerate() {
            table[node.id as usize] = i as u32
        }
        Some(table)
    }
    fn index(&self, id: u32) -> Option<u32> {
        match &self.by_id {
            None => self
                .nodes
                .binary_search_by_key(&id, |n| n.id)
                .ok()
                .map(|i| i as u32),
            Some(order) => order
                .binary_search_by_key(&id, |&i| self.nodes[i as usize].id)
                .ok()
                .map(|at| order[at]),
        }
    }

    pub fn objects(&self) -> usize {
        self.nodes.len() - 1
    }
    pub fn size(&self) -> u64 {
        self.nodes.iter().map(|n| n.size as u64).sum()
    }
    pub fn detached(&self) -> usize {
        self.detached.len()
    }

    /// Adds up the objects of each group. An object inside another of its group is already part of
    /// what that one retains.
    fn totals(&self, groups: usize, group: impl Fn(u32) -> u32) -> Vec<(u64, u64, u64)> {
        let mut totals = vec![(0u64, 0u64, 0u64); groups];
        for (i, node) in self.nodes.iter().enumerate().skip(1) {
            if let Some(t) = totals.get_mut(group(i as u32) as usize) {
                t.0 += 1;
                t.1 += node.size as u64;
                if self.up[i] == NONE {
                    t.2 += node.size as u64
                }
            }
        }
        let mut open = vec![0u32; groups];
        let mut stack: Vec<(u32, bool)> = vec![(0, true)];
        while let Some((node, enter)) = stack.pop() {
            let at = if node == 0 { NONE } else { group(node) } as usize;
            if !enter {
                open[at] -= 1;
                continue;
            }
            if at < groups {
                if open[at] == 0 {
                    totals[at].2 += self.retained[node as usize]
                }
                open[at] += 1;
                stack.push((node, false))
            }
            stack.extend(self.dominated.get(node).iter().map(|&n| (n, true)))
        }
        totals
    }

    /// The objects by constructor, with what changed since `base`.
    pub fn summary(&self, base: Option<&Graph>) -> Vec<Group> {
        let totals = self.totals(self.classes.len(), |i| self.nodes[i as usize].class);
        let mut internal = vec![true; self.classes.len()];
        for n in &self.nodes {
            internal[n.class as usize] &= n.flags & INTERNAL != 0
        }
        // One name can have several entries, and a class can exist in only one of the snapshots.
        let mut groups: HashMap<&str, Group> = HashMap::new();
        for (i, (count, size, retained)) in totals.into_iter().enumerate() {
            if count > 0 {
                let g = entry(&mut groups, &self.classes[i], base.is_some());
                g.internal = internal[i];
                g.count += count as f64;
                g.size += size as f64;
                g.retained += retained as f64
            }
        }
        if let Some(base) = base {
            for (from, other, added) in [(self, base, true), (base, self, false)] {
                for n in from.missing_in(other) {
                    let node = from.nodes[n as usize];
                    let name = &from.classes[node.class as usize];
                    let change = entry(&mut groups, name, true)
                        .change
                        .get_or_insert_default();
                    let (count, size) = if added {
                        (&mut change.added, &mut change.added_size)
                    } else {
                        (&mut change.removed, &mut change.removed_size)
                    };
                    *count += 1.;
                    *size += node.size as f64
                }
            }
        }
        sorted(groups)
    }

    /// The nodes, without the root, whose id `other` does not have.
    fn missing_in(&self, other: &Graph) -> Vec<u32> {
        let ids = other.table();
        (1..self.nodes.len() as u32)
            .filter(|&i| {
                let id = self.nodes[i as usize].id;
                match &ids {
                    Some(t) => t.get(id as usize).is_none_or(|&i| i == NONE),
                    None => other.index(id).is_none(),
                }
            })
            .collect()
    }

    fn detached_nodes(&self) -> impl Iterator<Item = (u32, &str)> {
        self.detached
            .iter()
            .filter_map(|(id, tag)| Some((self.index(*id)?, tag.as_str())))
    }

    /// The elements that are not in a window, by tag.
    pub fn detached_groups(&self) -> Vec<Group> {
        let mut tags: Vec<&str> = vec![];
        let mut places: HashMap<&str, u32> = HashMap::new();
        let mut of: HashMap<u32, u32> = HashMap::new();
        for (node, tag) in self.detached_nodes() {
            let place = *places.entry(tag).or_insert_with(|| {
                tags.push(tag);
                tags.len() as u32 - 1
            });
            of.insert(node, place);
        }
        let totals = self.totals(tags.len(), |i| of.get(&i).copied().unwrap_or(NONE));
        let mut groups = HashMap::new();
        for (tag, (count, size, retained)) in tags.into_iter().zip(totals) {
            let g = entry(&mut groups, tag, false);
            (g.count, g.size, g.retained) = (count as f64, size as f64, retained as f64)
        }
        sorted(groups)
    }

    /// The matching objects, the ones that retain most first, and how many there are.
    pub fn list(&self, filter: Filter<'_>, limit: usize) -> (Vec<Object>, usize) {
        let class = |i: u32| self.classes[self.nodes[i as usize].class as usize].as_str();
        let mut found: Vec<u32> = match filter {
            Filter::Class(name) => (1..self.nodes.len() as u32)
                .filter(|&i| class(i) == name)
                .collect(),
            Filter::Added(name, base) => {
                let mut added = self.missing_in(base);
                added.retain(|&i| class(i) == name);
                added
            }
            Filter::Detached(tag) => self
                .detached_nodes()
                .filter(|(_, t)| *t == tag)
                .map(|(i, _)| i)
                .collect(),
        };
        let total = found.len();
        found.sort_by_key(|&i| std::cmp::Reverse(self.retained[i as usize]));
        found.truncate(limit);
        (found.into_iter().map(|i| self.object(i)).collect(), total)
    }

    fn object(&self, i: u32) -> Object {
        let node = self.nodes[i as usize];
        Object {
            node: node.id,
            name: self.classes[node.class as usize].clone(),
            size: node.size as f64,
            retained: self.retained[i as usize] as f64,
        }
    }

    /// The ways from the root to an object, the shortest first, each through another of the objects
    /// that refer to it.
    pub fn retainers(&self, id: u32, limit: usize) -> Option<Retainers> {
        let target = self.index(id)?;
        let mut edges: Vec<u32> = self.into.get(target).to_vec();
        edges.sort_by_key(|&e| (self.edges[e as usize].from, self.weight(e)));
        edges.dedup_by_key(|e| self.edges[*e as usize].from);
        edges.retain(|&e| self.edges[e as usize].from != target);
        let retainers = edges.len();
        edges.sort_by_key(|&e| {
            let from = self.edges[e as usize].from as usize;
            self.cost[from].saturating_add(self.weight(e))
        });
        let mut budget = 4_000_000usize;
        let mut paths = vec![];
        for edge in edges {
            if paths.len() >= limit {
                break;
            }
            if let Some(path) = self.path(edge, target, &mut budget) {
                paths.push(path)
            }
        }
        Some(Retainers {
            object: self.object(target),
            retainers: retainers as f64,
            paths,
        })
    }

    /// Up from `edge` to the root. `None` when the way leads through `target` itself.
    fn path(&self, edge: u32, target: u32, budget: &mut usize) -> Option<Path> {
        let mut near = vec![];
        let mut far = std::collections::VecDeque::new();
        let mut total = 0;
        let mut at = edge;
        loop {
            let from = self.edges[at as usize].from;
            if from == target {
                return None;
            }
            *budget = budget.checked_sub(1)?;
            total += 1;
            if near.len() < NEAR {
                near.push(at)
            } else {
                if far.len() == FAR {
                    far.pop_front();
                }
                far.push_back(at)
            }
            if from == 0 {
                break;
            }
            at = self.up[from as usize];
            if at == NONE {
                break;
            }
        }
        let omitted = total - near.len() - far.len();
        Some(Path {
            omitted: (omitted > 0).then_some(Omitted {
                after: near.len() as u32,
                count: omitted as u32,
            }),
            steps: near.into_iter().chain(far).map(|e| self.step(e)).collect(),
        })
    }

    fn weight(&self, edge: u32) -> u32 {
        weight(&self.edges[edge as usize])
    }

    fn step(&self, edge: u32) -> Step {
        let e = &self.edges[edge as usize];
        let from = self.nodes[e.from as usize];
        let name = || self.names[e.data as usize].as_str();
        let class = &self.classes[from.class as usize];
        Step {
            node: from.id,
            name: class.clone(),
            edge: match e.kind {
                EDGE_PROPERTY if class == "Map" => format!(".get({:?})", name()),
                EDGE_INDEX if class == "Map" => format!(".get({})", e.data),
                EDGE_PROPERTY if is_identifier(name()) => format!(".{}", name()),
                EDGE_PROPERTY => format!("[{:?}]", name()),
                EDGE_INDEX => format!("[{}]", e.data),
                EDGE_VARIABLE => name().to_owned(),
                _ => String::new(),
            },
        }
    }
}

fn entry<'a, 'g>(
    groups: &'g mut HashMap<&'a str, Group>,
    name: &'a str,
    compared: bool,
) -> &'g mut Group {
    groups.entry(name).or_insert_with(|| Group {
        name: name.to_owned(),
        count: 0.,
        size: 0.,
        retained: 0.,
        internal: false,
        change: compared.then(Change::default),
    })
}
fn sorted(groups: HashMap<&str, Group>) -> Vec<Group> {
    let mut groups: Vec<_> = groups.into_values().collect();
    groups.sort_by(|a, b| {
        b.retained
            .total_cmp(&a.retained)
            .then_with(|| a.name.cmp(&b.name))
    });
    groups
}
fn is_identifier(s: &str) -> bool {
    !s.starts_with(|c: char| c.is_ascii_digit())
        && s.chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '_' | '$'))
        && !s.is_empty()
}
/// A named reference explains more than one inside the engine, so a path prefers it.
fn weight(edge: &Edge) -> u32 {
    if edge.kind == EDGE_INTERNAL && edge.from != 0 {
        3
    } else {
        1
    }
}

/// The edge towards the root on every node's cheapest path, and its cost.
fn cheapest(edges: &[Edge], out: &Lists, n: usize) -> (Vec<u32>, Vec<u32>) {
    let mut up = vec![NONE; n];
    let mut cost = vec![NONE; n];
    cost[0] = 0;
    // No edge costs more than 3, so four lists hold every node whose cost is still open.
    let mut open: [Vec<u32>; 4] = Default::default();
    open[0].push(0);
    let mut at = 0u32;
    while open.iter().any(|list| !list.is_empty()) {
        for node in std::mem::take(&mut open[at as usize % 4]) {
            if cost[node as usize] != at {
                continue;
            }
            for &e in out.get(node) {
                let edge = &edges[e as usize];
                let through = at + weight(edge);
                if through < cost[edge.to as usize] {
                    cost[edge.to as usize] = through;
                    up[edge.to as usize] = e;
                    open[through as usize % 4].push(edge.to)
                }
            }
        }
        at += 1
    }
    (up, cost)
}

/// `(node, dominator)` for every node the root reaches, a dominator before what it dominates.
/// Semi-NCA: semidominators as in Lengauer and Tarjan, then the nearest common ancestor.
fn dominators(edges: &[Edge], out: &Lists, into: &Lists, n: usize) -> Vec<(u32, u32)> {
    // Below, nodes are numbers in depth-first order; `order` maps them back.
    let mut number = vec![NONE; n];
    let mut order: Vec<u32> = Vec::with_capacity(n);
    let mut parent: Vec<u32> = Vec::with_capacity(n);
    let mut stack = vec![(0u32, 0u32)];
    number[0] = 0;
    order.push(0);
    parent.push(0);
    while let Some((node, next)) = stack.last_mut() {
        let Some(&e) = out.get(*node).get(*next as usize) else {
            stack.pop();
            continue;
        };
        *next += 1;
        let (from, to) = (*node, edges[e as usize].to);
        if number[to as usize] == NONE {
            number[to as usize] = order.len() as u32;
            order.push(to);
            parent.push(number[from as usize]);
            stack.push((to, 0))
        }
    }
    let count = order.len();
    let mut semi: Vec<u32> = (0..count as u32).collect();
    let mut label = semi.clone();
    let mut ancestor = parent.clone();
    let mut chain = vec![];
    for w in (1..count as u32).rev() {
        let mut best = w;
        for &e in into.get(order[w as usize]) {
            let v = number[edges[e as usize].from as usize];
            if v == NONE {
                continue;
            }
            let u = if v <= w {
                v
            } else {
                // Nodes after `w` are linked: compress the way from `v` up to the first unlinked one.
                let mut at = v;
                while ancestor[at as usize] > w {
                    chain.push(at);
                    at = ancestor[at as usize]
                }
                let mut above = at;
                while let Some(node) = chain.pop() {
                    if semi[label[above as usize] as usize] < semi[label[node as usize] as usize] {
                        label[node as usize] = label[above as usize]
                    }
                    ancestor[node as usize] = ancestor[above as usize];
                    above = node
                }
                semi[label[v as usize] as usize]
            };
            best = best.min(u)
        }
        semi[w as usize] = best
    }
    let mut dominator = parent;
    let mut result = Vec::with_capacity(count);
    result.push((0, NONE));
    for w in 1..count {
        while dominator[w] > semi[w] {
            dominator[w] = dominator[dominator[w] as usize]
        }
        result.push((order[w], order[dominator[w] as usize]))
    }
    result
}

/// The engine's JSON, with node and edge fields grouped but not yet checked against each other.
#[derive(Default)]
struct Raw {
    classes: Vec<String>,
    edge_types: Vec<String>,
    names: Vec<String>,
    nodes: Vec<Node>,
    edges: Vec<Edge>,
}

impl<'de> Deserialize<'de> for Raw {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Fields;
        impl<'de> Visitor<'de> for Fields {
            type Value = Raw;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a heap snapshot")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Raw, A::Error> {
                let mut raw = Raw::default();
                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "version" if map.next_value::<u32>()? != 3 => {
                            return Err(de::Error::custom("its format is not supported"))
                        }
                        "version" => {}
                        "nodeClassNames" => raw.classes = map.next_value_seed(names())?,
                        "edgeTypes" => raw.edge_types = map.next_value_seed(names())?,
                        "edgeNames" => raw.names = map.next_value_seed(names())?,
                        "nodes" => {
                            raw.nodes = map.next_value_seed(Records {
                                max: MAX_NODES,
                                make: |[id, size, class, flags]: [u32; 4]| Node {
                                    id,
                                    size,
                                    class,
                                    flags: flags as u8,
                                },
                            })?
                        }
                        "edges" => {
                            raw.edges = map.next_value_seed(Records {
                                max: MAX_EDGES,
                                make: |[from, to, kind, data]: [u32; 4]| Edge {
                                    from,
                                    to,
                                    data,
                                    kind: kind.min(255) as u8,
                                },
                            })?
                        }
                        _ => {
                            map.next_value::<IgnoredAny>()?;
                        }
                    }
                }
                Ok(raw)
            }
        }
        d.deserialize_map(Fields)
    }
}

/// A string cut to [`MAX_LABEL`] before it is copied.
struct Label(String);
impl<'de> Deserialize<'de> for Label {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Text;
        impl Visitor<'_> for Text {
            type Value = Label;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a name")
            }
            fn visit_str<E>(self, s: &str) -> Result<Label, E> {
                let end = s.char_indices().nth(MAX_LABEL).map_or(s.len(), |c| c.0);
                Ok(Label(s[..end].to_owned()))
            }
        }
        d.deserialize_str(Text)
    }
}

/// A list of at most [`MAX_LABELS`] entries. `make` turns what was read into its text's length and
/// the entry.
struct Labels<T, U>(fn(T) -> (usize, U));
fn labels<T, U>(make: fn(T) -> (usize, U)) -> Labels<T, U> {
    Labels(make)
}
fn names() -> Labels<Label, String> {
    labels(|Label(name)| (name.len(), name))
}
impl<'de, T: Deserialize<'de>, U> DeserializeSeed<'de> for Labels<T, U> {
    type Value = Vec<U>;
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<Vec<U>, D::Error> {
        d.deserialize_seq(self)
    }
}
impl<'de, T: Deserialize<'de>, U> Visitor<'de> for Labels<T, U> {
    type Value = Vec<U>;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a list of names")
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Vec<U>, A::Error> {
        let mut all = vec![];
        let mut bytes = 0;
        while let Some(entry) = seq.next_element()? {
            let (len, entry) = self.0(entry);
            bytes += len;
            if all.len() == MAX_LABELS || bytes > MAX_LABEL_BYTES {
                return Err(de::Error::custom("it has too many names"));
            }
            all.push(entry)
        }
        Ok(all)
    }
}

/// A flat list of numbers, four to a record. A number too large for 32 bits becomes the largest.
struct Records<F> {
    max: usize,
    make: F,
}
impl<'de, T, F: Fn([u32; 4]) -> T> DeserializeSeed<'de> for Records<F> {
    type Value = Vec<T>;
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<Vec<T>, D::Error> {
        d.deserialize_seq(self)
    }
}
impl<'de, T, F: Fn([u32; 4]) -> T> Visitor<'de> for Records<F> {
    type Value = Vec<T>;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a list of numbers")
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Vec<T>, A::Error> {
        let mut all = vec![];
        while let Some(first) = seq.next_element::<u64>()? {
            if all.len() == self.max {
                return Err(de::Error::custom("it has too many entries"));
            }
            let mut record = [first.min(u32::MAX as u64) as u32, 0, 0, 0];
            for field in &mut record[1..] {
                let n = seq.next_element::<u64>()?;
                let n = n.ok_or_else(|| de::Error::custom("an entry is incomplete"))?;
                *field = n.min(u32::MAX as u64) as u32
            }
            all.push((self.make)(record))
        }
        Ok(all)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    struct Build {
        nodes: Vec<[u32; 4]>,
        edges: Vec<[u32; 4]>,
        classes: Vec<&'static str>,
        names: Vec<&'static str>,
    }
    impl Build {
        fn new() -> Self {
            Self {
                nodes: vec![[0, 0, 0, 0]],
                edges: vec![],
                classes: vec!["<root>"],
                names: vec![],
            }
        }
        fn node(&mut self, id: u32, size: u32, class: &'static str) -> &mut Self {
            let at = self.classes.iter().position(|c| *c == class);
            let at = at.unwrap_or_else(|| {
                self.classes.push(class);
                self.classes.len() - 1
            });
            self.nodes.push([id, size, at as u32, 0]);
            self
        }
        fn edge(&mut self, from: u32, to: u32, name: &'static str) -> &mut Self {
            let (kind, data) = if name.is_empty() {
                (0, 0)
            } else {
                self.names.push(name);
                (1, self.names.len() as u32 - 1)
            };
            self.edges.push([from, to, kind, data]);
            self
        }
        fn json(&self) -> String {
            json!({
                "version": 3, "type": "Inspector",
                "nodes": self.nodes.concat(), "nodeClassNames": self.classes,
                "edges": self.edges.concat(), "edgeNames": self.names,
                "edgeTypes": ["Internal", "Property", "Index", "Variable"],
            })
            .to_string()
        }
        fn graph(&self, detached: &[(u32, &str)]) -> Result<Graph, String> {
            let detached: Vec<_> = detached.iter().map(|(i, t)| (*i, t.to_string())).collect();
            Graph::unpack(&pack(&detached, &self.json()).unwrap())
        }
    }
    fn group<'a>(groups: &'a [Group], name: &str) -> &'a Group {
        groups.iter().find(|g| g.name == name).unwrap()
    }

    #[test]
    fn retained_sizes_follow_dominators_and_count_nested_objects_once() {
        // root -> 1 -> {2, 3} -> 4 -> 5(List) -> 6(List); 3 -> 7 and root -> 7.
        let mut b = Build::new();
        b.node(1, 10, "Window").node(2, 20, "A").node(3, 30, "B");
        b.node(4, 40, "Shared")
            .node(6, 60, "List")
            .node(5, 50, "List")
            .node(7, 70, "Both")
            .node(8, 80, "Loose");
        b.edge(0, 1, "").edge(1, 2, "a").edge(1, 3, "b");
        b.edge(2, 4, "x").edge(3, 4, "x").edge(4, 5, "head");
        b.edge(5, 6, "next").edge(6, 5, "back");
        b.edge(3, 7, "y").edge(0, 7, "");
        let g = b.graph(&[]).unwrap();
        let s = g.summary(None);
        let retained = |name| group(&s, name).retained;
        assert_eq!(retained("Window"), 10. + 20. + 30. + 40. + 110.);
        assert_eq!(retained("A"), 20.);
        assert_eq!(retained("B"), 30.);
        assert_eq!(retained("Shared"), 150.);
        assert_eq!(group(&s, "List").count, 2.);
        assert_eq!(retained("List"), 110.);
        assert_eq!(retained("Both"), 70.);
        assert_eq!(retained("Loose"), 80.);
        let (list, total) = g.list(Filter::Class("List"), 1);
        assert_eq!((list[0].node, list[0].retained, total), (5, 110., 2));
    }

    #[test]
    fn dominators_match_a_slow_reference() {
        let mut seed = 7u64;
        let mut random = move |n: u32| {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            ((seed >> 33) % n as u64) as u32
        };
        for round in 0..60 {
            let n = 2 + random(24);
            let edges: Vec<Edge> = (0..n + random(2 * n))
                .map(|_| Edge {
                    from: random(n),
                    to: random(n),
                    data: 0,
                    kind: 0,
                })
                .collect();
            let out = Lists::new(n as usize, edges.len(), |i| edges[i].from);
            let into = Lists::new(n as usize, edges.len(), |i| edges[i].to);
            let reach = |without: u32| {
                let mut seen = vec![false; n as usize];
                let mut stack = if without == 0 { vec![] } else { vec![0] };
                while let Some(i) = stack.pop() {
                    if i != without && !std::mem::replace(&mut seen[i as usize], true) {
                        stack.extend(edges.iter().filter(|e| e.from == i).map(|e| e.to))
                    }
                }
                seen
            };
            let all = reach(NONE);
            let found = dominators(&edges, &out, &into, n as usize);
            assert_eq!(found.len(), all.iter().filter(|s| **s).count());
            let of: HashMap<u32, u32> = found.iter().copied().collect();
            for d in 0..n {
                let seen = reach(d);
                for v in (0..n).filter(|&v| v != d && all[v as usize]) {
                    let mut at = of[&v];
                    while at != d && at != NONE {
                        at = of[&at]
                    }
                    assert_eq!(at == d, !seen[v as usize] && all[d as usize], "{round}");
                }
            }
        }
    }

    #[test]
    fn a_comparison_counts_new_and_removed_objects() {
        let mut a = Build::new();
        a.node(1, 10, "Window")
            .node(2, 20, "Item")
            .node(3, 30, "Gone");
        a.edge(0, 1, "").edge(1, 2, "a").edge(1, 3, "b");
        let mut b = Build::new();
        b.node(1, 12, "Window")
            .node(9, 25, "Item")
            .node(2, 20, "Item");
        b.edge(0, 1, "").edge(1, 2, "a").edge(1, 9, "b");
        let (a, b) = (a.graph(&[]).unwrap(), b.graph(&[]).unwrap());
        let s = b.summary(Some(&a));
        let change = |name| group(&s, name).change.unwrap();
        assert_eq!(change("Window"), Change::default());
        assert_eq!((change("Item").added, change("Item").added_size), (1., 25.));
        assert_eq!(
            (change("Gone").removed, change("Gone").removed_size),
            (1., 30.)
        );
        assert_eq!(group(&s, "Gone").count, 0.);
        let (added, total) = b.list(Filter::Added("Item", &a), 10);
        assert_eq!((added[0].node, total), (9, 1));
    }

    #[test]
    fn retainer_paths_lead_to_the_root_and_skip_the_objects_own_cycle() {
        let mut b = Build::new();
        b.node(1, 1, "Window")
            .node(2, 1, "Cache")
            .node(3, 1, "HTMLElement");
        b.node(4, 1, "Child").node(5, 1, "Shape");
        b.edge(0, 1, "").edge(1, 2, "cache").edge(2, 3, "last item");
        b.edge(3, 4, "child").edge(4, 3, "parentNode");
        b.edge(1, 5, "").edge(5, 3, "");
        let g = b.graph(&[(3, "div"), (4, "p"), (77, "gone")]).unwrap();
        let r = g.retainers(3, 10).unwrap();
        assert_eq!(r.retainers, 3.);
        let paths: Vec<String> = r
            .paths
            .iter()
            .map(|p| {
                let steps = p.steps.iter().rev();
                steps.map(|s| format!("{}{}", s.name, s.edge)).collect()
            })
            .collect();
        assert_eq!(
            paths,
            [
                "<root>Window.cacheCache[\"last item\"]",
                "<root>WindowShape"
            ]
        );
        let d = g.detached_groups();
        assert_eq!((d.len(), group(&d, "div").retained), (2, 2.));
        assert_eq!(g.list(Filter::Detached("p"), 10).0[0].node, 4);
        assert!(g.retainers(78, 10).is_none());
    }

    #[test]
    fn a_long_chain_neither_recurses_nor_fills_the_path() {
        let n = 300_000u32;
        let mut b = Build::new();
        b.names.push("next");
        for i in 1..=n {
            b.node(i, 16, "Link");
            b.edges.push([i - 1, i, 1, 0]);
        }
        let g = b.graph(&[]).unwrap();
        assert_eq!(group(&g.summary(None), "Link").retained, 16. * n as f64);
        let path = &g.retainers(n, 5).unwrap().paths[0];
        assert_eq!(path.steps.len(), NEAR + FAR);
        assert_eq!(path.steps.last().unwrap().node, 0);
        let left_out = path.omitted.unwrap();
        assert_eq!(left_out.count as usize + NEAR + FAR, n as usize);
    }

    #[test]
    fn lists_of_names_are_bounded() {
        let long = "é".repeat(5000);
        let json = json!({
            "version": 3, "nodes": [0, 0, 0, 0, 1, 0, 0, 0], "nodeClassNames": [&long],
            "edgeTypes": [], "edgeNames": [], "edges": [],
        });
        let g = Graph::unpack(&pack(&[(1, long)], &json.to_string()).unwrap()).unwrap();
        let clipped = "é".repeat(MAX_LABEL);
        assert_eq!(g.summary(None)[0].name, clipped);
        assert_eq!(g.detached_groups()[0].name, clipped);

        let list = |entry: &str| format!("[{}{entry}]", format!("{entry},").repeat(MAX_LABELS));
        let refused = |text: String| {
            let mut gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
            gzip.write_all(text.as_bytes()).unwrap();
            Graph::unpack(&gzip.finish().unwrap()).is_err_and(|e| e.contains("too many"))
        };
        assert!(refused(format!("{}\n{json}", list("[0,\"\"]"))));
        for key in ["nodeClassNames", "edgeNames"] {
            assert!(refused(format!("[]\n{{\"{key}\":{}}}", list("\"\""))));
        }
    }

    #[test]
    fn damaged_snapshots_are_refused() {
        let good = || {
            let mut b = Build::new();
            b.node(1, 10, "Window").edge(0, 1, "a");
            b
        };
        assert!(good().graph(&[]).is_ok());
        let breaks: [fn(&mut Build); 7] = [
            |b| b.nodes.clear(),
            |b| b.nodes[1][2] = 9,
            |b| b.nodes[1][0] = 0,
            |b| b.edges[0][1] = 5,
            |b| b.edges[0][1] = u32::MAX,
            |b| b.edges[0][2] = 200,
            |b| b.edges[0][3] = 40,
        ];
        for (i, change) in breaks.iter().enumerate() {
            let mut b = good();
            change(&mut b);
            assert!(b.graph(&[]).is_err(), "{i}");
        }
        let packed = pack(&[], &good().json()).unwrap();
        for cut in 0..packed.len() - 8 {
            assert!(Graph::unpack(&packed[..cut]).is_err(), "{cut}");
        }
        for json in [
            "",
            "[]",
            "{\"version\":4}",
            "{\"nodes\":[0,0,0]}",
            "{\"nodes\":[-1,0,0,0]}",
        ] {
            assert!(Graph::unpack(&pack(&[], json).unwrap()).is_err(), "{json}");
        }
    }
}
