//! What is drawn. No file access and no Windows calls in here.

pub mod theme;

use gpui::{Context, IntoElement, ParentElement, Render, Styled, Window, div, px};
use gpui_component::{ActiveTheme, TitleBar};

use crate::strings;

/// Everything in the window.
pub struct Shell;

impl Render for Shell {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(TitleBar::new().child(strings::APP_NAME))
            .child(div().p_6().text_size(px(20.)).child(strings::VOLUMES))
    }
}
