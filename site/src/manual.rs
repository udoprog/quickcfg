//! The included manual as a source for sockel's `Manual` component.
//! trug-manual only implements sockel 0.24's trait.

use std::sync::OnceLock;

use sockel::{ManualGroup, ManualItem, ManualPage, ManualRef, ManualSource};
use trug_manual::{Item, Manual};

struct Included(&'static Manual);

impl ManualSource for Included {
    fn href(&self, route: &str) -> String {
        self.0.href(route)
    }

    fn page(&self, route: &str) -> Option<ManualPage<'_>> {
        let page = self.0.page(route)?;
        let view = ManualPage::new(&page.title, &page.html).heading(page.heading);

        Some(match &page.blob {
            Some(blob) => view.blob(blob),
            None => view,
        })
    }

    fn navigation(&self) -> Vec<ManualGroup<'_>> {
        self.0
            .navigation
            .iter()
            .map(|group| ManualGroup::new(&group.title, items(&group.items)))
            .collect()
    }
}

fn items(list: &[Item]) -> Vec<ManualItem<'_>> {
    list.iter()
        .map(|item| ManualItem::new(&item.route, &item.label).children(items(&item.children)))
        .collect()
}

/// The same source on every call, as the component compares manuals by address.
pub fn source() -> ManualRef {
    static SOURCE: OnceLock<Included> = OnceLock::new();
    ManualRef::from(SOURCE.get_or_init(|| Included(trug_manual::include!())))
}
