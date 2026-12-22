use super::*;
use gpui::ElementId;
use std::{cell::RefCell, collections::HashMap, sync::Arc};

/// Positions of the scrollable areas by name, kept while their panel is not on screen.
#[derive(Default)]
pub struct Scrolls(RefCell<HashMap<SharedString, (String, ScrollHandle)>>);

impl Scrolls {
    pub fn get(&self, area: impl Into<SharedString>) -> ScrollHandle {
        self.item(area, "")
    }
    /// The handle of an area that shows one item at a time: another item starts at the top.
    pub fn item(&self, area: impl Into<SharedString>, item: &str) -> ScrollHandle {
        let mut areas = self.0.borrow_mut();
        let slot = areas.entry(area.into()).or_default();
        if slot.0 != item {
            *slot = (item.to_owned(), ScrollHandle::new());
        }
        slot.1.clone()
    }
    pub fn find(&self, area: &str) -> Option<ScrollHandle> {
        self.0.borrow().get(area).map(|slot| slot.1.clone())
    }
    pub fn state(&self) -> Value {
        self.0
            .borrow()
            .iter()
            .map(|(area, (_, handle))| {
                let (at, max) = (handle.offset(), handle.max_offset());
                let row = json!({
                    "x": -f32::from(at.x), "y": -f32::from(at.y), "maxY": f32::from(max.y),
                });
                (area.to_string(), row)
            })
            .collect::<serde_json::Map<_, _>>()
            .into()
    }
}

const AREA: &str = "scroll-area";

/// The scroll area an element is in, read from the ids around it.
pub fn area_of(path: &[ElementId]) -> SharedString {
    path.iter()
        .rev()
        .find_map(|id| match id {
            ElementId::NamedChild(kind, area) if **kind == ElementId::Name(AREA.into()) => {
                Some(area.clone())
            }
            _ => None,
        })
        .unwrap_or_default()
}

fn at_bottom(handle: &ScrollHandle) -> bool {
    handle.offset().y <= px(2.) - handle.max_offset().y
}

pub const LOGS: &str = "logs";

impl Inspector {
    /// A scrollable area that keeps its position under `area` across tabs and panels.
    pub fn scroll(&self, area: impl Into<SharedString>, content: Div) -> Stateful<Div> {
        self.scroll_item(area, "", content)
    }
    pub fn scroll_item(
        &self,
        area: impl Into<SharedString>,
        item: &str,
        content: Div,
    ) -> Stateful<Div> {
        let area = area.into();
        let handle = self.scrolls.item(area.clone(), item);
        let style = ScrollbarStyle::from_text_color(self.theme.muted).thin();
        let texts = self.texts.clone();
        let clicked = area.clone();
        fill()
            .relative()
            .id(ElementId::NamedChild(
                Arc::new(ElementId::Name(AREA.into())),
                area.clone(),
            ))
            .capture_any_mouse_down(move |_, _, _| texts.borrow_mut().click_in(&clicked))
            .child(
                content
                    .id(SharedString::from(format!("{area}/{item}")))
                    .flex_1()
                    .min_h_0()
                    .overflow_scroll()
                    .track_scroll(&handle),
            )
            .child(Scrollbar::new(
                SharedString::from(format!("scroll-{area}")),
                handle,
                style,
            ))
    }
    /// Keeps the console at its end if it is there now, whatever is about to change its height.
    pub fn stick_logs(&self) {
        self.scrolls.get(LOGS);
        self.stick(LOGS)
    }
    pub fn stick(&self, area: &str) {
        if let Some(handle) = self.scrolls.find(area)
            && at_bottom(&handle)
        {
            handle.scroll_to_bottom()
        }
    }
}
