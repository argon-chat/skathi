//! `parcel_selectors::Element` over an abstract DOM view (`MatchDom`), so the matcher can walk the
//! retained tree without sk-css depending on sk-tree. `ExtractImpl` recovers lightningcss's private
//! `Selectors` impl type through the public `Selector` alias.

use lightningcss::selector::{PseudoClass, Selector as LcssSelector};
use parcel_selectors::attr::{AttrSelectorOperation, CaseSensitivity, NamespaceConstraint};
use parcel_selectors::context::MatchingContext;
use parcel_selectors::matching::ElementSelectorFlags;
use parcel_selectors::parser::SelectorImpl;
use parcel_selectors::OpaqueElement;

pub(crate) trait ExtractImpl {
    type I;
}
impl<'i, I: SelectorImpl<'i>> ExtractImpl for parcel_selectors::parser::Selector<'i, I> {
    type I = I;
}
pub(crate) type Impl = <LcssSelector<'static> as ExtractImpl>::I;

pub trait MatchDom: Copy {
    fn disabled_declarations(&self) -> &[(u32, usize)] {
        &[]
    }
    fn key(&self) -> u64;
    fn parent(&self) -> Option<Self>;
    fn prev_sibling(&self) -> Option<Self>;
    fn next_sibling(&self) -> Option<Self>;
    fn has_tag(&self, name: &str) -> bool;
    fn tag_eq(&self, other: &Self) -> bool;
    fn has_class(&self, name: &str) -> bool;
    fn tag_name(&self) -> &str;
    fn each_class(&self, f: &mut dyn FnMut(&str));
    fn has_scope(&self, name: &str) -> bool;
    fn attr(&self, name: &str) -> Option<&str>;
    fn disabled(&self, _watched: bool) -> bool {
        boolean_attr(self, "disabled")
    }
    fn note_peer(&self, _state: Interaction) {}
    fn watched_attr(&self, name: &str) -> Option<&str> {
        self.attr(name)
    }
    fn is_empty(&self) -> bool;
    fn is_root(&self) -> bool;
    fn each_child(&self, _f: &mut dyn FnMut(Self)) {}
    fn sibling_values(&self) -> (u32, u32) {
        let mut index = 1;
        let mut previous = self.prev_sibling();
        while let Some(node) = previous {
            index += 1;
            previous = node.prev_sibling();
        }
        let mut count = index;
        let mut following = self.next_sibling();
        while let Some(node) = following {
            count += 1;
            following = node.next_sibling();
        }
        (index, count)
    }

    /// The answer moves when a following sibling changes, though the asker is neither its ancestor
    /// nor after it; a dependency-driven restyle must hear of that here.
    fn note_following_sibling_anchor(&self) {}
    const LIVE_STATE: bool = false;
    /// The host can re-cascade state-dependent values when an interaction changes.
    const CASCADE_STATE: bool = Self::LIVE_STATE;
    fn interaction(&self, _state: Interaction) -> Option<bool> {
        None
    }
    /// Live state for rules that must run during the cascade.
    fn generated_interaction(&self, state: Interaction) -> bool {
        self.interaction(state).unwrap_or(false)
    }
    /// A view transition pseudo-element's stand-in ([`crate::VIEW_TRANSITION_TAGS`]): only rules
    /// written for those match it, and it matches no other rule.
    fn is_view_transition_pseudo(&self) -> bool {
        false
    }
}

fn active_view_transition<D: MatchDom>(node: &D) -> Option<&str> {
    if node.is_root() {
        node.attr(crate::view_transition::ACTIVE_ATTR)
    } else {
        None
    }
}

fn lang<D: MatchDom>(node: D, ranges: &[impl AsRef<str>]) -> bool {
    // Read through MatchDom so the cascade observes even a missing lang on an ancestor.
    for element in std::iter::successors(Some(node), |n| n.parent()).take(4096) {
        if let Some(tag) = element.attr("lang") {
            return ranges
                .iter()
                .any(|range| language_matches(tag, range.as_ref()));
        }
    }
    ranges.iter().any(|range| range.as_ref().is_empty())
}

fn language_matches(tag: &str, range: &str) -> bool {
    if tag.is_empty() || range.is_empty() {
        return tag == range;
    }
    let mut subtags = tag.split('-');
    let mut parts = range.split('-');
    let language = subtags.next().unwrap();
    let first = parts.next().unwrap();
    if (first != "*" && !language.eq_ignore_ascii_case(first))
        || !(1..=8).contains(&language.len())
        || !language.bytes().all(|b| b.is_ascii_alphabetic())
        || !subtags
            .clone()
            .all(|s| (1..=8).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric()))
    {
        return false;
    }
    // RFC 4647 extended filtering can skip a script or region, but never a singleton.
    for part in parts.filter(|&s| s != "*") {
        loop {
            let Some(subtag) = subtags.next() else {
                return false;
            };
            if subtag.eq_ignore_ascii_case(part) {
                break;
            }
            if subtag.len() == 1 {
                return false;
            }
        }
    }
    true
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Interaction {
    Hover,
    Active,
    Focus,
    FocusVisible,
    FocusWithin,
    Checked,
    Disabled,
}

/// Present is true whatever the value, except that Vue writes `:disabled="false"` as the string
/// `"false"`, which must not disable.
fn boolean_attr<D: MatchDom>(node: &D, name: &str) -> bool {
    node.attr(name).is_some_and(|v| v != "false")
}

fn is_toggle_input<D: MatchDom>(node: &D) -> bool {
    node.has_tag("input")
        && node.attr("type").is_some_and(|t| {
            let t = t.trim();
            t.eq_ignore_ascii_case("checkbox") || t.eq_ignore_ascii_case("radio")
        })
}

/// A checkbox's, radio's or option's state lives in the host's `:checked` property; any other
/// element keeps matching its `checked` attribute, so a `<button :checked>` switch still styles.
fn checked<D: MatchDom>(node: &D, watched: bool) -> bool {
    let get = |key| {
        if watched {
            node.watched_attr(key)
        } else {
            node.attr(key)
        }
    };
    if is_toggle_input(node) || node.has_tag("option") {
        get(":checked").is_some()
    } else {
        !node.has_tag("input") && get("checked").is_some_and(|v| v != "false")
    }
}

fn indeterminate<D: MatchDom>(node: &D) -> bool {
    is_toggle_input(node)
        && node
            .attr("type")
            .is_some_and(|t| t.trim().eq_ignore_ascii_case("checkbox"))
        && node.attr(":indeterminate").is_some()
}

fn input_is<D: MatchDom>(node: &D, kinds: &[&str]) -> bool {
    let kind = node.attr("type").unwrap_or("text").trim();
    kinds.iter().any(|k| kind.eq_ignore_ascii_case(k))
}

fn supports_required<D: MatchDom>(node: &D) -> bool {
    node.has_tag("textarea")
        || node.has_tag("select")
        || (node.has_tag("input")
            && !input_is(
                node,
                &[
                    "hidden", "range", "color", "button", "submit", "image", "reset",
                ],
            ))
}

fn writable<D: MatchDom>(node: &D) -> bool {
    if node.has_tag("textarea")
        || (node.has_tag("input")
            && supports_required(node)
            && !input_is(node, &["radio", "checkbox", "file"]))
    {
        return !node.disabled(false) && !boolean_attr(node, "readonly");
    }
    if node.has_tag("input") {
        return false;
    }
    for el in std::iter::successors(Some(*node), |n| n.parent()).take(1024) {
        if let Some(value) = el.attr("contenteditable") {
            if value.eq_ignore_ascii_case("false") {
                return false;
            }
            if value.is_empty()
                || value.eq_ignore_ascii_case("true")
                || value.eq_ignore_ascii_case("plaintext-only")
            {
                return true;
            }
        }
    }
    false
}

fn submit<D: MatchDom>(node: &D) -> bool {
    node.has_tag("button") && !input_is(node, &["button", "reset"])
        || node.has_tag("input") && input_is(node, &["submit", "image"])
}

fn default_control<D: MatchDom>(node: &D) -> bool {
    if is_toggle_input(node) {
        return boolean_attr(node, "checked");
    }
    if node.has_tag("option") {
        return boolean_attr(node, "selected");
    }
    if !submit(node) {
        return false;
    }
    let Some(form) = std::iter::successors(node.parent(), |n| n.parent())
        .take(1024)
        .find(|n| n.has_tag("form"))
    else {
        return false;
    };
    fn first_submit<D: MatchDom>(element: D, depth: usize) -> Option<u64> {
        if depth == 0 {
            return None;
        }
        let mut first = None;
        element.each_child(&mut |n| {
            if first.is_none() && !n.has_tag("form") {
                first = if submit(&n) {
                    Some(n.key())
                } else {
                    first_submit(n, depth - 1)
                };
            }
        });
        first
    }
    first_submit(form, 1024) == Some(node.key())
}

pub(crate) trait Observe: Copy {
    fn live(self) -> bool;
    fn watch<D: MatchDom>(self, _node: D, _state: Interaction) -> bool {
        false
    }
}

impl Observe for bool {
    fn live(self) -> bool {
        self
    }
}

/// A failed general sibling selector can start matching at any earlier peer.
pub const PEER_PARENT: u64 = 1 << 63;

#[derive(Default)]
pub(crate) struct Watches {
    direct: Vec<(u64, Interaction)>,
    seen: std::collections::HashSet<(u64, Interaction)>,
    peer: Option<u64>,
    states: [Option<Interaction>; Interaction::Disabled as usize + 1],
    multiple: bool,
}

impl Watches {
    fn add(&mut self, key: u64, state: Interaction) {
        let pair = (key, state);
        if self.direct.len() < 8 {
            if !self.direct.contains(&pair) {
                self.direct.push(pair);
            }
        } else {
            if self.seen.is_empty() {
                self.seen.extend(self.direct.iter().copied());
            }
            if self.seen.insert(pair) {
                self.direct.push(pair);
            }
        }
    }

    pub fn finish<D: MatchDom>(&mut self, node: D, hit: bool) {
        if let Some(key) = self.peer.take() {
            let key = if !hit && self.multiple {
                node.parent().map_or(key, |p| PEER_PARENT | p.key())
            } else {
                key
            };
            for state in std::mem::take(&mut self.states).into_iter().flatten() {
                self.add(key, state);
            }
        }
        self.multiple = false;
    }

    pub fn into_vec(self) -> Vec<(u64, Interaction)> {
        self.direct
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Observer<'a> {
    pub deps: &'a std::cell::RefCell<Watches>,
    pub peer_subject: Option<u64>,
}

impl Observe for Observer<'_> {
    fn live(self) -> bool {
        true
    }
    fn watch<D: MatchDom>(self, node: D, state: Interaction) -> bool {
        let mut deps = self.deps.borrow_mut();
        if self.peer_subject.is_some_and(|id| id != node.key()) {
            node.note_peer(state);
            deps.multiple |= deps.peer.is_some_and(|id| id != node.key());
            deps.peer = Some(node.key());
            deps.states[state as usize] = Some(state);
        } else {
            deps.add(node.key(), state);
        }
        true
    }
}

#[derive(Clone, Copy)]
pub(crate) struct El<D: MatchDom, W: Observe = bool>(pub D, pub W);

impl<D: MatchDom, W: Observe> PartialEq for El<D, W> {
    fn eq(&self, other: &Self) -> bool {
        self.0.tag_eq(&other.0)
    }
}
impl<D: MatchDom, W: Observe> Eq for El<D, W> {}

impl<D: MatchDom, W: Observe> std::fmt::Debug for El<D, W> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "El")
    }
}

impl<'i, D: MatchDom, W: Observe> parcel_selectors::Element<'i> for El<D, W> {
    type Impl = Impl;

    fn opaque(&self) -> OpaqueElement {
        // `El` is a `Copy` wrapper, so `OpaqueElement::new(self)` would hand out the address of a
        // temporary: identity must come from the node key.
        let address = (self.0.key() as usize).wrapping_add(1).max(1);
        // SAFETY: see above — a dangling reference to a ZST at a non-null, trivially-aligned
        // address, immediately turned back into a pointer.
        OpaqueElement::new::<()>(unsafe { &*(address as *const ()) })
    }

    fn parent_element(&self) -> Option<Self> {
        self.0.parent().map(|n| El(n, self.1))
    }
    fn parent_node_is_shadow_root(&self) -> bool {
        false
    }
    fn containing_shadow_host(&self) -> Option<Self> {
        None
    }
    fn is_pseudo_element(&self) -> bool {
        false
    }
    fn prev_sibling_element(&self) -> Option<Self> {
        self.0.prev_sibling().map(|n| El(n, self.1))
    }
    fn next_sibling_element(&self) -> Option<Self> {
        self.0.next_sibling().map(|n| El(n, self.1))
    }
    fn is_html_element_in_html_document(&self) -> bool {
        false
    }

    fn has_local_name(
        &self,
        local_name: &<Self::Impl as SelectorImpl<'i>>::BorrowedLocalName,
    ) -> bool {
        let name = local_name.0.as_ref();
        self.0.has_tag(name) || (self.0.is_root() && matches!(name, "html" | "body"))
    }
    fn has_namespace(&self, _ns: &<Self::Impl as SelectorImpl<'i>>::BorrowedNamespaceUrl) -> bool {
        true
    }
    fn is_same_type(&self, other: &Self) -> bool {
        self.0.tag_eq(&other.0)
    }

    fn attr_matches(
        &self,
        _ns: &NamespaceConstraint<&<Self::Impl as SelectorImpl<'i>>::NamespaceUrl>,
        local_name: &<Self::Impl as SelectorImpl<'i>>::LocalName,
        operation: &AttrSelectorOperation<&<Self::Impl as SelectorImpl<'i>>::AttrValue>,
    ) -> bool {
        // Vue scoped CSS: `[data-v-xxxx]` is a bare-presence test on the hot path of every scoped
        // rule, and scope hashes live in their own list rather than the property map.
        let name: &str = local_name.0.as_ref();
        if name.starts_with("data-v-") {
            return matches!(operation, AttrSelectorOperation::Exists) && self.0.has_scope(name);
        }
        match self.0.attr(name) {
            Some(value) => operation.eval_str(value),
            None => false,
        }
    }

    fn match_non_ts_pseudo_class<F>(
        &self,
        pc: &<Self::Impl as SelectorImpl<'i>>::NonTSPseudoClass,
        _context: &mut MatchingContext<'_, 'i, Self::Impl>,
        _flags_setter: &mut F,
    ) -> bool
    where
        F: FnMut(&Self, ElementSelectorFlags),
    {
        let holds = |state| {
            self.1.watch(self.0, state);
            if self.1.live() {
                self.0.generated_interaction(state)
            } else {
                self.0.interaction(state).unwrap_or(true)
            }
        };
        match pc {
            PseudoClass::Hover => holds(Interaction::Hover),
            PseudoClass::Active => holds(Interaction::Active),
            PseudoClass::Focus => holds(Interaction::Focus),
            PseudoClass::FocusVisible => holds(Interaction::FocusVisible),
            PseudoClass::FocusWithin => holds(Interaction::FocusWithin),
            PseudoClass::Disabled | PseudoClass::Enabled => {
                let watched = self.1.watch(self.0, Interaction::Disabled);
                let disabled = self.0.disabled(watched);
                disabled == matches!(pc, PseudoClass::Disabled)
            }
            PseudoClass::Valid => self.0.attr(":valid").is_some(),
            PseudoClass::Invalid => self.0.attr(":invalid").is_some(),
            PseudoClass::UserValid => self.0.attr(":user-valid").is_some(),
            PseudoClass::UserInvalid => self.0.attr(":user-invalid").is_some(),
            PseudoClass::InRange => self.0.attr(":in-range").is_some(),
            PseudoClass::OutOfRange => self.0.attr(":out-of-range").is_some(),
            PseudoClass::PlaceholderShown(_) => self.0.attr(":placeholder-shown").is_some(),
            PseudoClass::Checked => checked(&self.0, self.1.watch(self.0, Interaction::Checked)),
            PseudoClass::Required | PseudoClass::Optional => {
                supports_required(&self.0)
                    && boolean_attr(&self.0, "required") == matches!(pc, PseudoClass::Required)
            }
            PseudoClass::ReadOnly(_) => !writable(&self.0),
            PseudoClass::ReadWrite(_) => writable(&self.0),
            PseudoClass::Default => default_control(&self.0),
            PseudoClass::Open => self.0.has_tag("details") && self.0.attr("open").is_some(),
            PseudoClass::Lang { languages } => lang(self.0, languages),
            PseudoClass::Dir { direction } => {
                matches!(direction, lightningcss::selector::Direction::Ltr)
            }
            PseudoClass::Indeterminate => indeterminate(&self.0),
            PseudoClass::Fullscreen(_) => self.0.attr(":fullscreen").is_some(),
            PseudoClass::ActiveViewTransition => active_view_transition(&self.0).is_some(),
            PseudoClass::ActiveViewTransitionType { kind } => active_view_transition(&self.0)
                .is_some_and(|types| {
                    kind.iter()
                        .any(|k| types.split(' ').any(|t| t == k.0.as_ref()))
                }),
            PseudoClass::Custom { name } => crate::has::matches(name.as_ref(), &self.0),
            _ => false,
        }
    }

    fn match_pseudo_element(
        &self,
        _pe: &<Self::Impl as SelectorImpl<'i>>::PseudoElement,
        _context: &mut MatchingContext<'_, 'i, Self::Impl>,
    ) -> bool {
        false
    }

    fn is_link(&self) -> bool {
        false
    }
    fn is_html_slot_element(&self) -> bool {
        false
    }
    fn has_id(
        &self,
        id: &<Self::Impl as SelectorImpl<'i>>::Identifier,
        case_sensitivity: CaseSensitivity,
    ) -> bool {
        self.0
            .attr("id")
            .is_some_and(|v| case_sensitivity.eq(v.as_bytes(), id.0.as_ref().as_bytes()))
    }
    fn has_class(
        &self,
        name: &<Self::Impl as SelectorImpl<'i>>::Identifier,
        _case_sensitivity: CaseSensitivity,
    ) -> bool {
        self.0.has_class(name.0.as_ref())
    }
    fn imported_part(
        &self,
        _name: &<Self::Impl as SelectorImpl<'i>>::Identifier,
    ) -> Option<<Self::Impl as SelectorImpl<'i>>::Identifier> {
        None
    }
    fn is_part(&self, _name: &<Self::Impl as SelectorImpl<'i>>::Identifier) -> bool {
        false
    }
    fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    fn is_root(&self) -> bool {
        self.0.is_root()
    }
}
