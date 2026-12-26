//! A program with an element of its own: `<node-graph>`, a graph it paints and moves without the
//! page. apps/node-graph is its app, packages/test/specs/elements.spec.ts drives both.
//!
//! ```text
//! cargo build -p sk-app --example node_graph
//! bun packages/cli/cli/sk.ts dev apps/node-graph --exe target\x86_64-pc-windows-msvc\debug\examples\node_graph.exe
//! ```
//!
//! The wheel and a drag of the background pan, Ctrl+wheel and a pinch zoom, a double click of the
//! background shows the whole graph. A node is selected by a click and dragged with the others that
//! are selected; the arrow keys nudge them, Escape puts a drag back. A double click on a title asks
//! the page for another: it puts an `<input>` on the anchor `--title`. Attributes: `count` makes that
//! many nodes, `locked` keeps them in place, `names` is a JSON object of titles by node.
//!
//! Assistive technology is told of a list of nodes. It can select one and ask for another title.

#[path = "node_graph/pictures.rs"]
mod pictures;

use std::collections::{BTreeMap, BTreeSet};

use sk_app::embed::element::{
    at, rgb, AccessAction, AccessNode, AccessTree, Canvas, Change, Cursor, ElementContext,
    ElementInput, Handled, Image, KeyCode, NativeElement, Point, Pointer, Rect, Role, StyledBox,
    TextZoom, View, Width,
};
use sk_app::embed::Builder;
use skathi_macros::data;

const NODE: (f32, f32) = (200., 116.);
const ROWS: usize = 4;
const STEP: (f32, f32) = (264., 156.);
const EDGE: f32 = 36.;
const HEAD: f32 = 28.;

/// Where a drag left the nodes.
#[data(crate = sk_app::embed)]
#[derive(serde::Serialize)]
struct Moved {
    ids: Vec<u32>,
    dx: f32,
    dy: f32,
    /// The drag was given up, and the nodes went back.
    cancelled: bool,
}

/// The user wants another title for a node. The anchor `--title` is on the one it has.
#[data(crate = sk_app::embed)]
#[derive(serde::Serialize)]
struct Rename {
    id: u32,
    title: String,
}

#[data(crate = sk_app::embed)]
#[derive(serde::Serialize)]
struct Shown {
    scale: f32,
    x: f32,
    y: f32,
}

struct Node {
    /// Where it was made. What is painted stays there and is moved to `at`.
    home: Point<f32>,
    at: Point<f32>,
    title: String,
    /// How often it was renamed.
    renamed: u64,
    rows: [String; ROWS],
    /// Which of the images it shows.
    picture: Option<usize>,
    /// The wires that end in it.
    wires: Vec<usize>,
}

struct Wire {
    from: usize,
    to: usize,
    revision: u64,
}

#[derive(Default)]
struct Graph {
    nodes: Vec<Node>,
    wires: Vec<Wire>,
    size: Point<f32>,
}

/// The same numbers on every run.
struct Random(u64);

impl Random {
    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 40) as f32 / (1u64 << 24) as f32
    }

    fn pick<'a>(&mut self, from: &[&'a str]) -> &'a str {
        from[((self.next() * from.len() as f32) as usize).min(from.len() - 1)]
    }
}

impl Graph {
    fn new(count: usize) -> Self {
        const NAMES: [&str; 8] = [
            "Multiply", "Sample", "Blend", "Noise", "Fresnel", "Remap", "Texture", "Gradient",
        ];
        const PORTS: [&str; 6] = [
            "Strength",
            "UV offset",
            "Roughness",
            "Metallic",
            "Octaves",
            "Threshold",
        ];
        let mut random = Random(0x9e37_79b9_7f4a_7c15);
        let columns = ((count as f32 * 0.8).sqrt().ceil() as usize).max(1);
        let mut nodes: Vec<Node> = (0..count)
            .map(|i| {
                let place = at((i % columns) as f32 * STEP.0, (i / columns) as f32 * STEP.1);
                let name = random.pick(&NAMES);
                Node {
                    home: place,
                    at: place,
                    title: format!("{name} {i}"),
                    picture: pictures::PICTURED.iter().position(|n| *n == name),
                    renamed: 0,
                    rows: std::array::from_fn(|_| {
                        format!("{} {:.2}", random.pick(&PORTS), random.next() * 9.99)
                    }),
                    wires: Vec::new(),
                }
            })
            .collect();
        let near = [1, columns, columns + 1, 2, columns * 2 + 1];
        let wires: Vec<Wire> = (0..count * 8 / 5)
            .map(|k| (k % count, (k % count + near[k % near.len()]) % count))
            .filter(|(from, to)| from != to)
            .map(|(from, to)| Wire {
                from,
                to,
                revision: 0,
            })
            .collect();
        for (at, wire) in wires.iter().enumerate() {
            nodes[wire.from].wires.push(at);
            nodes[wire.to].wires.push(at);
        }
        let rows = count.div_ceil(columns);
        Self {
            size: at(
                (columns - 1) as f32 * STEP.0 + NODE.0,
                rows.saturating_sub(1) as f32 * STEP.1 + NODE.1,
            ),
            nodes,
            wires,
        }
    }

    fn node_at(&self, p: Point<f32>) -> Option<usize> {
        let inside = |n: &Node| Rect::new(n.at.x, n.at.y, NODE.0, NODE.1).contains(p);
        self.nodes.iter().rposition(inside)
    }

    fn curve(&self, wire: &Wire) -> [Point<f32>; 4] {
        let from = self.nodes[wire.from].at + at(NODE.0, 42.);
        let to = self.nodes[wire.to].at + at(0., 62.);
        let bend = ((to.x - from.x).abs() * 0.5).max(40.);
        [from, from + at(bend, 0.), to - at(bend, 0.), to]
    }
}

enum Drag {
    None,
    View {
        from: Point<f32>,
        view: View,
    },
    Nodes {
        /// In the units of the graph.
        from: Point<f32>,
        by: Point<f32>,
    },
}

struct NodeGraph {
    graph: Graph,
    pictures: [Image; 2],
    /// The node the keyboard acts on.
    current: Option<usize>,
    /// Counts the graphs made. A node or a wire of another graph is another picture.
    made: u64,
    view: View,
    hovered: Option<usize>,
    selected: BTreeSet<usize>,
    /// The node with the anchor `--title`.
    titled: Option<usize>,
    drag: Drag,
    locked: bool,
}

impl NodeGraph {
    fn new(cx: &mut ElementContext) -> Self {
        let mut own = Self {
            graph: Graph::default(),
            pictures: pictures::thumbnails(),
            current: None,
            made: 0,
            view: View::new(1., at(24., 24.)),
            hovered: None,
            selected: BTreeSet::new(),
            titled: None,
            drag: Drag::None,
            locked: false,
        };
        own.read_attributes(cx);
        cx.set_text_zoom(TextZoom::SHARP);
        cx.set_view("graph", own.view);
        own
    }

    fn read_attributes(&mut self, cx: &mut ElementContext) {
        let count = cx.attribute("count").and_then(|v| v.parse().ok());
        let count = count.unwrap_or(12usize).clamp(1, 20_000);
        if count != self.graph.nodes.len() {
            for node in 0..self.graph.nodes.len() {
                cx.move_part(("node", node as u64), Point::default());
            }
            self.graph = Graph::new(count);
            self.made += 1;
            self.hovered = None;
            self.selected.clear();
            self.titled = None;
            self.current = None;
            self.drag = Drag::None;
            cx.repaint();
            cx.describe(|tree| {
                tree.clear();
                self.describe(tree);
            });
        }
        self.locked = cx.attribute("locked").is_some_and(|v| v != "false");
        let names = cx.attribute("names").unwrap_or_default();
        let names: BTreeMap<usize, String> = serde_json::from_str(&names).unwrap_or_default();
        for (at, title) in names {
            let Some(node) = self.graph.nodes.get_mut(at).filter(|n| n.title != title) else {
                continue;
            };
            node.title = title;
            node.renamed += 1;
            self.redraw(at, cx);
            self.tell(at, cx);
        }
    }

    /// What a node looks like.
    fn look(&self, node: usize) -> u64 {
        u64::from(self.hovered == Some(node)) | u64::from(self.selected.contains(&node)) << 1
    }

    /// The revision of the part of a node.
    fn node_revision(&self, node: usize) -> u64 {
        let titled = u64::from(self.titled == Some(node));
        let renamed = self.graph.nodes[node].renamed;
        self.made << 32 | renamed << 3 | titled << 2 | self.look(node)
    }

    fn wire_revision(&self, wire: &Wire) -> u64 {
        self.made << 32 | wire.revision
    }

    fn paint_node(&self, index: usize, canvas: &mut Canvas) {
        let (node, look) = (&self.graph.nodes[index], self.look(index));
        let class = match look {
            0 | 1 => "node",
            _ => "node selected",
        };
        let whole = Rect::new(node.home.x, node.home.y, NODE.0, NODE.1);
        canvas.element(StyledBox::new(class).hover(look & 1 != 0), whole, |c| {
            let (x, y) = (whole.x + 1., whole.y + 1.);
            let head = Rect::new(x, y, NODE.0 - 2., HEAD);
            c.element("head", head, |c| c.text(node.title.clone()));
            if self.titled == Some(index) {
                c.anchor("--title", head);
            }
            for (at, row) in node.rows.iter().enumerate() {
                let top = y + 31. + at as f32 * 20.;
                c.element("row", Rect::new(x, top, NODE.0 - 2., 20.), |c| {
                    c.text(row.clone())
                });
            }
            if let Some(picture) = node.picture {
                let place = Rect::new(x + 8., y + 53., 36., 36.);
                c.save();
                c.clip_round_rect(place, 4.);
                c.draw_image(&self.pictures[picture], place);
                c.restore();
            }
            for (port, side) in [(at(0., 42.), NODE.0), (at(0., 62.), 0.)] {
                let accent = c.token("--accent").and_then(|t| t.color());
                c.set_fill(accent.unwrap_or_default());
                c.begin_path();
                c.circle(at(whole.x + side, whole.y + port.y), 4.);
                c.fill();
            }
        });
    }

    fn paint_wire([from, c1, c2, to]: [Point<f32>; 4], canvas: &mut Canvas) {
        let color = canvas.token("--wire").and_then(|t| t.color());
        canvas.set_stroke(color.unwrap_or_default());
        canvas.set_line_width(2.);
        canvas.begin_path();
        canvas.move_to(from);
        canvas.bezier_curve_to(c1, c2, to);
        canvas.stroke();
    }

    fn paint_grid(size: Point<f32>, canvas: &mut Canvas) {
        const GAP: f32 = 120.;
        let color = canvas.token("--grid").and_then(|t| t.color());
        canvas.set_stroke(color.unwrap_or_default());
        canvas.set_line_width(Width::Screen(1.));
        let (right, bottom) = (size.x + GAP * 4., size.y + GAP * 4.);
        let lines = |canvas: &mut Canvas, every: usize| {
            canvas.begin_path();
            let first = -4. * GAP;
            for x in (0..((right - first) / GAP) as usize + 1).step_by(every) {
                let x = first + x as f32 * GAP;
                canvas.move_to(at(x, first));
                canvas.line_to(at(x, bottom));
            }
            for y in (0..((bottom - first) / GAP) as usize + 1).step_by(every) {
                let y = first + y as f32 * GAP;
                canvas.move_to(at(first, y));
                canvas.line_to(at(right, y));
            }
            canvas.stroke();
        };
        canvas.scales(0.4.., |c| lines(c, 1));
        canvas.scales(..0.4, |c| lines(c, 8));
    }

    fn redraw(&self, node: usize, cx: &mut ElementContext) {
        cx.record_part(("node", node as u64), self.node_revision(node), |c| {
            self.paint_node(node, c)
        });
    }

    /// What assistive technology is told about a node.
    fn told(&self, index: usize) -> AccessNode {
        let node = &self.graph.nodes[index];
        let place = Rect::new(node.home.x, node.home.y, NODE.0, NODE.1);
        AccessNode::new(Role::ListItem, node.title.clone())
            .parent("nodes")
            .part(("node", index as u64), place)
            .value(node.rows.join(", "))
            .selected(self.selected.contains(&index))
            .activates()
            .focusable()
    }

    fn tell(&self, node: usize, cx: &mut ElementContext) {
        cx.describe(|tree| tree.set(("node", node as u64), self.told(node)));
    }

    fn hover(&mut self, node: Option<usize>, cx: &mut ElementContext) {
        if self.hovered == node {
            return;
        }
        let old = std::mem::replace(&mut self.hovered, node);
        for changed in old.into_iter().chain(node) {
            self.redraw(changed, cx);
        }
        let grabs = node.is_some() && !self.locked;
        cx.cursor(grabs.then_some(Cursor::PointingHand));
    }

    fn select(&mut self, nodes: BTreeSet<usize>, cx: &mut ElementContext) {
        if self.selected == nodes {
            return;
        }
        let old = std::mem::replace(&mut self.selected, nodes);
        let changed: Vec<usize> = old.symmetric_difference(&self.selected).copied().collect();
        for node in changed {
            self.redraw(node, cx);
            self.tell(node, cx);
        }
        let ids: Vec<u32> = self.selected.iter().map(|n| *n as u32).collect();
        cx.emit("select", &ids);
    }

    fn move_selected(&mut self, by: Point<f32>, cx: &mut ElementContext) {
        let mut wires = BTreeSet::new();
        for &index in &self.selected {
            let node = &mut self.graph.nodes[index];
            node.at = node.at + by;
            cx.move_part(("node", index as u64), node.at - node.home);
            wires.extend(node.wires.iter().copied());
        }
        for index in wires {
            self.graph.wires[index].revision += 1;
            let wire = &self.graph.wires[index];
            let curve = self.graph.curve(wire);
            cx.record_part(("wire", index as u64), self.wire_revision(wire), |c| {
                Self::paint_wire(curve, c)
            });
        }
    }

    fn show(&mut self, view: View, cx: &mut ElementContext) {
        self.view = view;
        cx.set_view("graph", view);
        cx.emit(
            "view",
            &Shown {
                scale: view.scale.x,
                x: view.offset.x,
                y: view.offset.y,
            },
        );
    }

    fn zoom(&mut self, by: f32, around: Point<f32>, cx: &mut ElementContext) {
        let by = by.clamp(0.02 / self.view.scale.x, 8. / self.view.scale.x);
        self.show(self.view.zoomed(by, around), cx);
    }

    /// Puts the keyboard on a node.
    fn focus(&mut self, node: usize, cx: &mut ElementContext) {
        self.current = Some(node);
        cx.describe(|tree| tree.set_focused(Some(("node", node as u64))));
    }

    /// Asks the page for another title.
    fn rename(&mut self, node: usize, cx: &mut ElementContext) {
        for changed in self.titled.replace(node).into_iter().chain([node]) {
            self.redraw(changed, cx);
        }
        let rename = Rename {
            id: node as u32,
            title: self.graph.nodes[node].title.clone(),
        };
        cx.emit("rename", &rename);
    }

    fn fit(&mut self, cx: &mut ElementContext) {
        let (size, graph) = (cx.size(), self.graph.size);
        let scale = ((size.width - 48.) / graph.x).min((size.height - 48.) / graph.y);
        let scale = scale.clamp(0.02, 1.);
        let middle = at(
            (size.width - graph.x * scale) / 2.,
            (size.height - graph.y * scale) / 2.,
        );
        self.show(View::new(scale, middle), cx);
    }

    fn drag_to(&mut self, p: Point<f32>, cx: &mut ElementContext) {
        match &mut self.drag {
            Drag::None => {}
            Drag::View { from, view } => {
                let offset = view.offset + (p - *from);
                let view = View { offset, ..*view };
                self.show(view, cx);
            }
            Drag::Nodes { from, by } => {
                let to = self.view.to_world(p) - *from;
                let step = to - *by;
                *by = to;
                self.move_selected(step, cx);
            }
        }
    }

    fn drop(&mut self, cancelled: bool, cx: &mut ElementContext) {
        if let Drag::Nodes { by, .. } = std::mem::replace(&mut self.drag, Drag::None) {
            if cancelled {
                self.move_selected(at(-by.x, -by.y), cx);
            }
            if by != Point::default() {
                let moved = Moved {
                    ids: self.selected.iter().map(|n| *n as u32).collect(),
                    dx: by.x,
                    dy: by.y,
                    cancelled,
                };
                cx.emit("move", &moved);
            }
        }
        cx.autoscroll(None);
    }

    fn press(&mut self, pointer: &Pointer, cx: &mut ElementContext) {
        let world = self.view.to_world(pointer.position);
        match self.graph.node_at(world) {
            Some(node) => {
                let mut nodes = match pointer.modifiers.shift || self.selected.contains(&node) {
                    true => self.selected.clone(),
                    false => BTreeSet::new(),
                };
                nodes.insert(node);
                self.select(nodes, cx);
                self.focus(node, cx);
                if self.locked {
                    return;
                }
                self.drag = Drag::Nodes {
                    from: world,
                    by: Point::default(),
                };
                cx.autoscroll(Some(EDGE));
            }
            None => {
                self.select(BTreeSet::new(), cx);
                self.drag = Drag::View {
                    from: pointer.position,
                    view: self.view,
                };
            }
        }
        cx.capture_pointer();
    }
}

impl NativeElement for NodeGraph {
    fn paint(&mut self, canvas: &mut Canvas) {
        let size = canvas.size();
        canvas.world("graph", |c| {
            c.part("grid", self.made, |c| Self::paint_grid(self.graph.size, c));
            for (at, wire) in self.graph.wires.iter().enumerate() {
                c.part(("wire", at as u64), self.wire_revision(wire), |c| {
                    Self::paint_wire(self.graph.curve(wire), c)
                });
            }
            for at in 0..self.graph.nodes.len() {
                c.part(("node", at as u64), self.node_revision(at), |c| {
                    self.paint_node(at, c)
                });
            }
        });
        let count = format!("{} nodes", self.graph.nodes.len());
        let badge = Rect::new(size.width - 112., size.height - 36., 100., 24.);
        canvas.element("badge", badge, |c| c.text(count));
    }

    fn update(&mut self, change: Change, cx: &mut ElementContext) {
        if let Change::Attributes(_) = change {
            self.read_attributes(cx);
        }
    }

    fn describe(&mut self, tree: &mut AccessTree) {
        tree.set("nodes", AccessNode::new(Role::ListBox, "Nodes"));
        for node in 0..self.graph.nodes.len() {
            tree.set(("node", node as u64), self.told(node));
        }
        tree.set_focused(self.current.map(|node| ("node", node as u64)));
    }

    fn input(&mut self, event: &ElementInput, cx: &mut ElementContext) -> Handled {
        match event {
            ElementInput::Access { id, action } => {
                let node = id.number().map(|n| n as usize);
                let Some(node) = node.filter(|n| *n < self.graph.nodes.len()) else {
                    return Handled::No;
                };
                match action {
                    AccessAction::Select => {
                        let mut nodes = self.selected.clone();
                        if !nodes.remove(&node) {
                            nodes.insert(node);
                        }
                        self.select(nodes, cx);
                    }
                    AccessAction::Activate => self.rename(node, cx),
                    AccessAction::Focus => self.focus(node, cx),
                    _ => return Handled::No,
                }
            }
            ElementInput::PointerDown {
                button: 0, pointer, ..
            } => {
                self.press(pointer, cx);
                // The press still gives the element the keyboard.
                return Handled::No;
            }
            ElementInput::PointerMove(pointer) => match self.drag {
                Drag::None => {
                    let over = self.graph.node_at(self.view.to_world(pointer.position));
                    self.hover(over, cx);
                }
                _ => self.drag_to(pointer.position, cx),
            },
            ElementInput::Autoscroll {
                speed,
                elapsed,
                pointer,
            } => {
                let by = speed.map(|v| v * elapsed.as_secs_f32());
                let offset = self.view.offset - by;
                self.show(
                    View {
                        offset,
                        ..self.view
                    },
                    cx,
                );
                self.drag_to(pointer.position, cx);
            }
            ElementInput::PointerUp { button: 0, .. } => self.drop(false, cx),
            ElementInput::PointerCancel => self.drop(true, cx),
            ElementInput::PointerLeave => self.hover(None, cx),
            ElementInput::DoubleClick(pointer) => {
                let world = self.view.to_world(pointer.position);
                match self.graph.node_at(world) {
                    Some(node) if world.y < self.graph.nodes[node].at.y + HEAD => {
                        self.rename(node, cx)
                    }
                    Some(_) => {}
                    None => self.fit(cx),
                }
            }
            ElementInput::Wheel { delta, pointer, .. } if pointer.modifiers.control => {
                self.zoom((-delta.y * 0.002).exp(), pointer.position, cx);
            }
            ElementInput::Wheel { delta, .. } => {
                let offset = self.view.offset - *delta;
                self.show(
                    View {
                        offset,
                        ..self.view
                    },
                    cx,
                );
            }
            ElementInput::Pinch { center, scale, .. } => self.zoom(*scale, *center, cx),
            ElementInput::Key {
                down: true, code, ..
            } => {
                let step = match code {
                    KeyCode::ArrowLeft => at(-10., 0.),
                    KeyCode::ArrowRight => at(10., 0.),
                    KeyCode::ArrowUp => at(0., -10.),
                    KeyCode::ArrowDown => at(0., 10.),
                    KeyCode::Escape if matches!(self.drag, Drag::Nodes { .. }) => {
                        self.drop(true, cx);
                        return Handled::Yes;
                    }
                    _ => return Handled::No,
                };
                if self.selected.is_empty() || self.locked {
                    return Handled::No;
                }
                self.move_selected(step, cx);
            }
            _ => return Handled::No,
        }
        Handled::Yes
    }
}

/// `<frame-probe>`, for the specs: animates while it is seen, lets the pointer through at its left
/// edge, writes in the font its `face` names, and panics when pressed.
struct Probe;

impl NativeElement for Probe {
    fn paint(&mut self, canvas: &mut Canvas) {
        let size = canvas.size();
        canvas.set_fill(rgb(0xff3366));
        canvas.fill_rect(Rect::new(0., 0., size.width, size.height));
        if let Some(face) = canvas.attribute("face") {
            canvas.set_font_family(Some(face));
            canvas.set_fill(rgb(0xffffff));
            canvas.fill_text("text", at(20., 20.));
        }
    }

    fn update(&mut self, change: Change, cx: &mut ElementContext) {
        match change {
            Change::Frame(_) => {
                cx.emit("frame", &());
                cx.animate();
            }
            Change::Visible => cx.emit("visible", &cx.visible()),
            _ => {}
        }
    }

    fn input(&mut self, event: &ElementInput, _: &mut ElementContext) -> Handled {
        if let ElementInput::PointerDown { .. } = event {
            panic!("the probe was pressed");
        }
        Handled::No
    }

    fn hit(&self, at: Point<f32>) -> bool {
        at.x >= 20.
    }
}

fn main() {
    let mut builder = Builder::new()
        .activate(false)
        .element("node-graph", |cx| Box::new(NodeGraph::new(cx)))
        .event::<Vec<u32>>("node-graph", "select")
        .event::<Moved>("node-graph", "move")
        .event::<Rename>("node-graph", "rename")
        .event::<Shown>("node-graph", "view");
    if std::env::var_os("NODE_GRAPH_PROBE").is_some() {
        builder = builder
            .element("frame-probe", |cx| {
                cx.animate();
                Box::new(Probe)
            })
            .event::<()>("frame-probe", "frame")
            .event::<bool>("frame-probe", "visible")
            .element("picture-probe", |cx| Box::new(pictures::Probe::new(cx)))
            .event::<pictures::Counted>("picture-probe", "counted");
    }
    #[cfg(target_os = "macos")]
    if let Err(e) = builder.run_on_main_thread(|exit| i32::from(!exit.clean)) {
        eprintln!("{e}");
        std::process::exit(2);
    }
    #[cfg(not(target_os = "macos"))]
    match builder.spawn() {
        Ok(ui) => std::process::exit(i32::from(!ui.wait().clean)),
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(2);
        }
    }
}
