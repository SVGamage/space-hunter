//! One Volume after its Scan.

use gpui::prelude::*;
use gpui::{AnyElement, Context, Role, div, px};
use gpui_component::ActiveTheme;
use gpui_component::button::{Button, ButtonVariants};
use space_hunter_core::scan::ScanMethod;
use space_hunter_core::view::format::{count, size};

use super::start::volume_name;
use super::{Shell, heading, text};
use crate::session::VolumeState;
use crate::strings;

impl Shell {
    pub(super) fn volume_page(&self, root: &str, cx: &mut Context<Self>) -> AnyElement {
        let session = self.session.read(cx);
        let elevated = session.elevated();
        let label = session.volume(root).map_or("", |v| &v.label);
        let name = volume_name(root, label);
        let state = session.state(root);
        let looking = session.scan_first() == Some(root);
        let muted = cx.theme().muted_foreground;
        let back = cx.listener(|this, _, _, cx| {
            this.open = None;
            cx.notify();
        });
        let head = div()
            .flex()
            .items_center()
            .gap_3()
            .child(
                Button::new("back")
                    .debug_selector(|| "back".into())
                    .ghost()
                    .label(strings::BACK_TO_VOLUMES)
                    .on_click(back),
            )
            .child(heading(name));
        let mut page = div().flex().flex_col().gap_3().p_6().child(head);
        if let VolumeState::Ready(scanned) = &state {
            let (volume, r) = (&scanned.volume, &scanned.result);
            let tree = &r.tree;
            let facts = [
                (strings::ALLOCATED, size(tree.sizes(tree.root()).allocated)),
                (strings::FILES, count(tree.file_count(tree.root()))),
                (strings::UNACCOUNTED, size(r.unaccounted)),
            ];
            let facts = facts.map(|(what, value)| {
                div()
                    .id(what)
                    .role(Role::Label)
                    .aria_value(format!("{what}: {value}"))
                    .child(div().text_color(muted).child(what))
                    .child(div().text_size(px(18.)).child(value))
            });
            page = page.child(div().flex().gap_8().children(facts));
            if let Some(why) = &r.fallback {
                page = page.child(text("fallback", strings::fell_back(why)));
            } else if r.method == ScanMethod::Walk && volume.is_ntfs() && !elevated {
                page = page.child(self.restart(Some(root), cx));
            }
        }
        if looking {
            // Started with this Volume, which is not listed yet.
            let looking = text("looking", strings::LOOKING_FOR_VOLUMES);
            return page.child(looking).into_any_element();
        }
        if matches!(state, VolumeState::Idle) {
            page = page.child(text("not-scanned", strings::NOT_SCANNED));
        }
        page.child(self.scan_state(root, cx)).into_any_element()
    }
}
