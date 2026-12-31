//! Small pieces that every page uses.

use crate::app::App;
use anti_webui::core::prelude::*;
use anti_webui_md3e::components::*;
use anti_webui_md3e::icons::{self, Symbol};
use anti_webui_md3e::typography::TextStyle;
use anti_webui_md3e::{ColorScheme, color_scheme};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mood {
    Good,
    Note,
    Bad,
    Quiet,
}

impl Mood {
    fn colors(self, c: &ColorScheme) -> (Color, Color) {
        match self {
            Self::Good => (c.primary_container, c.on_primary_container),
            Self::Note => (c.tertiary_container, c.on_tertiary_container),
            Self::Bad => (c.error_container, c.on_error_container),
            Self::Quiet => (c.surface_container_highest, c.on_surface_variant),
        }
    }
    /// The meaning must not depend on the colour alone.
    pub fn symbol(self) -> &'static Symbol {
        match self {
            Self::Good => icons::CHECK_CIRCLE,
            Self::Note => icons::INFO,
            Self::Bad => icons::ERROR,
            Self::Quiet => icons::HELP,
        }
    }
}

pub fn col() -> Div {
    div().flex().flex_col().gap(12.0_f32).min_w(0.0)
}

pub fn row() -> Div {
    div()
        .flex()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(8.0_f32)
        .min_w(0.0)
}

pub fn title(s: impl Into<String>) -> Text {
    TextStyle::TITLE_MEDIUM.apply(text(s.into())).select_text()
}

pub fn body(s: impl Into<String>) -> Text {
    TextStyle::BODY_MEDIUM.apply(text(s.into())).select_text()
}

pub fn muted(s: impl Into<String>) -> Text {
    body(s).dyn_style(|s| s.text_color(color_scheme().on_surface_variant))
}

pub fn chip(label: impl Into<String>, tone: Mood) -> Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .flex_none()
        .gap(4.0_f32)
        .px(8.0_f32)
        .h(26.0)
        .rounded(8.0_f32)
        .dyn_style(move |s| {
            let (back, front) = tone.colors(&color_scheme());
            s.bg(back).text_color(front)
        })
        .child(sized_icon(tone.symbol(), 16.0))
        .child(TextStyle::LABEL_MEDIUM.apply(text(label.into())).whitespace_nowrap())
}

pub fn card() -> Div {
    filled_card()
        .w(pct(100.0))
        .dyn_style(|s| s.bg(color_scheme().surface_container))
        .child_box()
}

/// Cards have no padding of their own.
trait ChildBox {
    fn child_box(self) -> Div;
}
impl ChildBox for Div {
    fn child_box(self) -> Div {
        self.flex().flex_col().gap(12.0_f32).p(16.0_f32).min_w(0.0)
    }
}

/// A part of a page with a heading and buttons next to it.
pub fn section(heading: &str, actions: Vec<Div>, content: impl IntoView) -> Div {
    card()
        .child(
            row()
                .justify_between()
                .child(div().access(|a| a.role(Role::Heading)).child(title(heading)))
                .child(row().children(actions)),
        )
        .child(content)
}

/// Everything below the title scrolls.
pub fn screen(heading: &str, subtitle: &str, actions: Vec<Div>, content: impl IntoView) -> Div {
    let mut head = col().gap(2.0_f32).child(
        div()
            .access(|a| a.role(Role::Heading))
            .child(TextStyle::HEADLINE_SMALL.apply(text(heading.to_owned()))),
    );
    if !subtitle.is_empty() {
        head = head.child(muted(subtitle));
    }
    div()
        .size_full()
        .flex()
        .flex_col()
        .child(
            row()
                .justify_between()
                .flex_none()
                .px(24.0_f32)
                .pt(20.0_f32)
                .pb(12.0_f32)
                .child(head)
                .child(row().children(actions)),
        )
        .child(
            div().flex_1().min_h(0.0).overflow_y_scroll().child(
                col()
                    .gap(16.0_f32)
                    .px(24.0_f32)
                    .pb(32.0_f32)
                    .max_w(1080.0)
                    .w(pct(100.0))
                    .child(content),
            ),
        )
}

pub fn empty(symbol: &'static Symbol, heading: &str, explanation: &str, action: Option<Div>) -> Div {
    let mut d = col()
        .items_center()
        .py(48.0_f32)
        .px(24.0_f32)
        .child(sized_icon(symbol, 48.0).dyn_style(|s| s.text_color(color_scheme().primary)))
        .child(title(heading))
        .child(muted(explanation).text_align(TextAlign::Center).max_w(520.0));
    if let Some(a) = action {
        d = d.child(a);
    }
    d
}

/// The name is given, because the character of an icon would be read aloud otherwise.
pub fn labelled(label: &str, style: ButtonStyle) -> Div {
    let name = label.to_owned();
    styled_button(label.to_owned(), style).access(move |a| a.role(Role::Button).label(name.clone()))
}

pub fn act(label: &str, style: ButtonStyle, f: impl Fn() + 'static) -> Div {
    labelled(label, style).on_click(move |_| f())
}

/// A button that is only a picture, with its name for the pointer and for screen readers.
pub fn icon_act(symbol: &'static Symbol, name: &str, f: impl Fn() + 'static) -> Div {
    let label = name.to_owned();
    tooltip(
        icon_button(symbol)
            .on_click(move |_| f())
            .access(move |a| a.role(Role::Button).label(label.clone())),
        name,
    )
}

/// A command or an address that somebody will want to use elsewhere. Never a secret.
pub fn copyable(app: App, content: impl Into<String>) -> Div {
    let content: String = content.into();
    let copy = content.clone();
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(4.0_f32)
        .pl(12.0_f32)
        .min_w(0.0)
        .rounded(8.0_f32)
        .dyn_style(|s| s.bg(color_scheme().surface_container_highest))
        .child(
            div().flex_1().min_w(0.0).py(6.0_f32).child(
                TextStyle::BODY_SMALL
                    .apply(text(content))
                    .font_family("monospace")
                    .select_text(),
            ),
        )
        .child(icon_act(icons::CONTENT_COPY, app.t("コピー", "Copy"), move || {
            set_clipboard(ClipboardKind::Clipboard, copy.clone());
            app.say(app.t("コピーしました", "Copied"));
        }))
}

/// One line with a state, a name and an explanation below it.
pub fn state_line(tone: Mood, name: impl Into<String>, detail: impl Into<String>, fix: Option<String>) -> Div {
    let detail: String = detail.into();
    let mut words = col()
        .gap(2.0_f32)
        .flex_1()
        .child(TextStyle::LABEL_LARGE.apply(text(name.into())).select_text());
    if !detail.is_empty() {
        words = words.child(muted(detail));
    }
    if let Some(f) = fix {
        words = words.child(body(format!("→ {}", f)));
    }
    div()
        .flex()
        .flex_row()
        .items_start()
        .gap(12.0_f32)
        .min_w(0.0)
        .child(sized_icon(tone.symbol(), 20.0).flex_none().dyn_style(move |s| {
            let c = color_scheme();
            s.text_color(match tone {
                Mood::Good => c.primary,
                Mood::Note => c.tertiary,
                Mood::Bad => c.error,
                Mood::Quiet => c.outline,
            })
        }))
        .child(words)
}

/// `~/` stands for the home directory, as in a shell.
pub fn path_of(typed: &str) -> std::path::PathBuf {
    let typed = typed.trim();
    match (typed.strip_prefix("~/"), std::env::home_dir()) {
        (Some(rest), Some(home)) => home.join(rest),
        _ => typed.into(),
    }
}
