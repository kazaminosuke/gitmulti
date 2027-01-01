//! Small pieces that every page uses.

use crate::app::App;
use anti_webui::core::prelude::*;
use anti_webui::prelude::modal_with;
use anti_webui_md3e::components::*;
use anti_webui_md3e::icons::{self, Symbol};
use anti_webui_md3e::typography::TextStyle;
use anti_webui_md3e::{ColorScheme, color_scheme, motion};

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
    /// For a picture that stands on a surface.
    fn accent(self, c: &ColorScheme) -> Color {
        match self {
            Self::Good => c.primary,
            Self::Note => c.tertiary,
            Self::Bad => c.error,
            Self::Quiet => c.outline,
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

/// Gives a long word places where it may break, such as an address, a path or a key. The text
/// system breaks only between words, so the word would leave its card otherwise.
fn breakable(s: &str) -> String {
    const LONG: usize = 24;
    let mut out = String::with_capacity(s.len());
    for (i, word) in s.split(' ').enumerate() {
        if i > 0 {
            out.push(' ');
        }
        // Japanese breaks anywhere by itself.
        if !word.is_ascii() || word.len() <= LONG {
            out.push_str(word);
            continue;
        }
        let mut run = 0;
        for c in word.chars() {
            out.push(c);
            run += 1;
            if run >= 12 || run > 3 && "/:._-@=&?,".contains(c) {
                out.push('\u{200b}');
                run = 0;
            }
        }
    }
    out
}

/// A text that can be copied, unless it has invisible characters that a copy would keep.
fn words(s: String, style: TextStyle) -> Text {
    let shown = breakable(&s);
    let same = shown == s;
    let t = style.apply(text(shown)).min_w(0.0);
    if same { t.select_text() } else { t }
}

pub fn title(s: impl Into<String>) -> Text {
    words(s.into(), TextStyle::TITLE_MEDIUM)
}

pub fn body(s: impl Into<String>) -> Text {
    words(s.into(), TextStyle::BODY_MEDIUM)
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
        .rounded(16.0_f32)
        .dyn_style(|s| s.bg(color_scheme().surface_container))
        .flex()
        .flex_col()
        .gap(12.0_f32)
        .p(16.0_f32)
        .min_w(0.0)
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

/// The top of a page: what it is about, the way back, and what can be done here.
#[derive(Default)]
pub struct Head {
    pub title: String,
    pub subtitle: String,
    pub back: Option<Div>,
    pub actions: Vec<Div>,
}

impl Head {
    pub fn new(title: &str) -> Self {
        Self {
            title: title.into(),
            ..Self::default()
        }
    }
    pub fn subtitle(mut self, s: impl Into<String>) -> Self {
        self.subtitle = s.into();
        self
    }
    pub fn back(mut self, b: Option<Div>) -> Self {
        self.back = b;
        self
    }
    pub fn actions(mut self, a: Vec<Div>) -> Self {
        self.actions = a;
        self
    }

    /// `wraps`: in a narrow place the actions go below the title.
    fn view(self, wraps: bool) -> Div {
        let heading = self.title.clone();
        let mut name = col().gap(0.0_f32).flex_1().child(
            div()
                .access(move |a| a.role(Role::Heading).label(heading.clone()))
                .child(words(self.title, TextStyle::TITLE_LARGE)),
        );
        if !self.subtitle.is_empty() {
            name = name.child(muted(self.subtitle));
        }
        let first = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(8.0_f32)
            .flex_grow(1.0_f32)
            .flex_shrink(1.0_f32)
            .flex_basis(260.0_f32)
            .min_w(0.0)
            .children(self.back)
            .child(name);
        let top = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(12.0_f32)
            .min_h(64.0)
            .w(pct(100.0));
        let top = if wraps { top.flex_wrap() } else { top };
        let actions = row().children(self.actions);
        top.child(first).child(if wraps {
            actions
        } else {
            actions.gap(0.0_f32).flex_none()
        })
    }
}

/// The widest that a page with one column gets. Lines that are longer are hard to read.
pub const PAGE: f32 = 1240.0;

/// A page whose contents scroll below its top. It stays in the middle of the place that it has.
pub fn page(head: Head, fixed: Option<Div>, content: impl IntoView) -> Div {
    let centred = |d: Div| {
        div()
            .flex()
            .flex_col()
            .items_center()
            .px(24.0_f32)
            .child(d.w(pct(100.0)).max_w(PAGE))
    };
    div()
        .size_full()
        .flex()
        .flex_col()
        .child(
            centred(head.view(true))
                .flex_none()
                .pt(12.0_f32)
                .pb(if fixed.is_some() { 0.0_f32 } else { 12.0 }),
        )
        .children(fixed.map(|f| centred(f).flex_none().pb(16.0_f32)))
        .child(
            div()
                .flex_1()
                .min_h(0.0)
                .overflow_y_scroll()
                .child(centred(col().gap(16.0_f32).child(content)).pb(32.0_f32)),
        )
}

/// A dialog as wide as its [`Sheet`]. The one of AntiWebUI ends at 560, where a form with many
/// fields becomes a long and narrow strip.
pub fn modal(
    open: impl Fn() -> bool + Clone + 'static,
    dismiss: impl Fn() + 'static,
    content: impl Fn() -> Div + Clone + 'static,
) -> Show {
    modal_with(open, dismiss, move |m| {
        let target = move || if m.open() { 1.0_f32 } else { 0.0 };
        let (fade, grow) = (
            follow(target, motion::fast_effects()),
            follow(target, motion::default_spatial()),
        );
        m.hold_while(move || fade.get() > 0.0);
        let content = content.clone();
        move || {
            let scrim = m.scrim(
                div()
                    .absolute()
                    .inset(0.0)
                    .dyn_style(move |s| s.bg(color_scheme().scrim.with_alpha(0.32 * fade.get().clamp(0.0, 1.0)))),
            );
            let surface = m.surface(
                div()
                    .flex()
                    .flex_col()
                    .min_w(280.0)
                    .max_w(pct(100.0))
                    .max_h(pct(100.0))
                    .rounded(28.0_f32)
                    .dyn_style(move |s| {
                        let c = color_scheme();
                        s.bg(c.surface_container_high)
                            .text_color(c.on_surface)
                            .opacity(fade.get().clamp(0.0, 1.0))
                            .scale(0.9 + 0.1 * grow.get())
                    })
                    .child(content()),
            );
            div().size_full().child(scrim).child(
                div()
                    .absolute()
                    .inset(0.0)
                    .flex()
                    .items_center()
                    .justify_center()
                    .p(MARGIN)
                    .child(surface),
            )
        }
    })
}

/// How much of the window a dialog takes. It follows the window between a least and a greatest
/// width, and never touches the edge.
#[derive(Clone, Copy)]
pub enum Width {
    /// A question, or one answer.
    Small,
    /// Paths, names and long messages.
    Medium,
    /// Many fields or a long list, in as many columns as fit.
    Large,
}

impl Width {
    fn of(self, window: f32) -> f32 {
        let (share, least, most) = match self {
            Self::Small => (0.32, 560.0, 720.0),
            Self::Medium => (0.45, 720.0, 960.0),
            Self::Large => (0.65, 960.0, 1440.0),
        };
        (window * share).clamp(least, most).min(window - 2.0 * MARGIN)
    }
}

/// What stays free around a dialog.
const MARGIN: f32 = 24.0;

/// The inside of a dialog. Its heading and its buttons stay, and what is between them scrolls.
pub struct Sheet {
    app: App,
    width: Width,
    head: Div,
    body: Div,
}

pub fn sheet(app: App, width: Width, heading: &str) -> Sheet {
    Sheet {
        app,
        width,
        head: col()
            .gap(16.0_f32)
            .flex_none()
            .px(24.0_f32)
            .pt(24.0_f32)
            .pb(8.0_f32)
            .child(
                div()
                    .access(|a| a.role(Role::Heading))
                    .child(TextStyle::HEADLINE_SMALL.apply(text(heading.to_owned()))),
            ),
        // The label of a field stands on its upper edge.
        body: col().gap(16.0_f32).px(24.0_f32).py(8.0_f32),
    }
}

impl Sheet {
    /// What does not scroll away.
    pub fn top(mut self, d: impl IntoView) -> Self {
        self.head = self.head.child(d);
        self
    }
    pub fn child(mut self, d: impl IntoView) -> Self {
        self.body = self.body.child(d);
        self
    }
    /// Keeps its height while a list in it changes.
    pub fn tall(mut self) -> Self {
        let app = self.app;
        self.body = self
            .body
            .dyn_style(move |s| s.min_h((app.height.get() * 0.5).clamp(240.0, 720.0)));
        self
    }
    pub fn end(self, buttons: Div) -> Div {
        let Self { app, width, head, body } = self;
        div()
            .flex()
            .flex_col()
            .min_h(0.0)
            .dyn_style(move |s| s.w(width.of(app.width.get())))
            .child(head)
            .child(div().min_h(0.0).overflow_y_scroll().child(body))
            .child(buttons.flex_none().px(24.0_f32).pt(16.0_f32).pb(24.0_f32))
    }
}

/// Things next to each other, as many as fit in the width.
pub fn pairs(all: Vec<impl IntoView>) -> Div {
    div()
        .flex()
        .flex_row()
        .flex_wrap()
        .items_start()
        .gap(16.0_f32)
        .w(pct(100.0))
        .children(all)
}

/// The place of one of them.
pub fn half() -> Div {
    div().flex().flex_col().flex_grow(1.0_f32).flex_basis(380.0).min_w(0.0)
}

/// A list beside a page, or alone in a narrow window.
pub fn pane(head: Head, content: impl IntoView) -> Div {
    div()
        .size_full()
        .flex()
        .flex_col()
        .child(
            div()
                .flex_none()
                .px(24.0_f32)
                .pt(12.0_f32)
                .pb(4.0_f32)
                .child(head.view(false)),
        )
        .child(
            div()
                .flex_1()
                .min_h(0.0)
                .overflow_y_scroll()
                .px(8.0_f32)
                .pb(24.0_f32)
                .child(content),
        )
}

/// Two columns of cards where there is room for them, otherwise one below the other.
pub fn columns(left: Vec<Div>, right: Vec<Div>) -> Div {
    const ROOM: f32 = 900.0;
    let wide = signal(false);
    let side = |cards: Vec<Div>| {
        col()
            .gap(16.0_f32)
            .children(cards)
            .dyn_style(move |s| if wide.get() { s.flex_1() } else { s.w(pct(100.0)) })
    };
    if right.is_empty() || left.is_empty() {
        return col().gap(16.0_f32).children(left).children(right);
    }
    div()
        .flex()
        .gap(16.0_f32)
        .w(pct(100.0))
        .min_w(0.0)
        .on_resized(move |w, _| wide.set_if_changed(w >= ROOM))
        .dyn_style(move |s| {
            if wide.get() {
                s.flex_row().items_start()
            } else {
                s.flex_col()
            }
        })
        .child(side(left))
        .child(side(right))
}

/// One line of the list beside a page.
pub struct Entry {
    pub symbol: &'static Symbol,
    pub name: String,
    pub detail: String,
    /// What a screen reader says.
    pub spoken: String,
    /// Something at the end, usually a picture of the state.
    pub end: Option<Div>,
}

pub fn entry(e: Entry, chosen: impl Fn() -> bool + 'static, open: impl Fn() + 'static) -> Div {
    let mut style = ListItemStyle::new()
        .leading(sized_icon(e.symbol, 24.0))
        .selected_when(chosen);
    if !e.detail.is_empty() {
        style = style.supporting(breakable(&e.detail));
    }
    if let Some(end) = e.end {
        style = style.trailing(end);
    }
    let spoken = e.spoken;
    styled_list_item(breakable(&e.name), style)
        .rounded(16.0_f32)
        .access(move |a| a.role(Role::Button).label(spoken.clone()))
        .on_click(move |_| open())
}

/// The state of an entry as a picture in its colour. The words stand next to it.
pub fn mark(tone: Mood) -> Div {
    div().child(sized_icon(tone.symbol(), 20.0).dyn_style(move |s| s.text_color(tone.accent(&color_scheme()))))
}

/// A heading between entries.
pub fn group(name: &str) -> Div {
    div().px(16.0_f32).pt(12.0_f32).pb(4.0_f32).child(
        TextStyle::LABEL_LARGE
            .apply(text(name.to_owned()))
            .dyn_style(|s| s.text_color(color_scheme().primary)),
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
            div()
                .flex_1()
                .min_w(0.0)
                .py(6.0_f32)
                .child(words(content, TextStyle::BODY_SMALL).font_family("monospace")),
        )
        .child(icon_act(icons::CONTENT_COPY, app.t("コピー", "Copy"), move || {
            set_clipboard(ClipboardKind::Clipboard, copy.clone());
            app.say(app.t("コピーしました", "Copied"));
        }))
}

/// One line with a state, a name and an explanation below it.
pub fn state_line(tone: Mood, name: impl Into<String>, detail: impl Into<String>, fix: Option<String>) -> Div {
    solved_line(tone, name, detail, fix, None)
}

/// The same with a button that solves it.
pub fn solved_line(
    tone: Mood,
    name: impl Into<String>,
    detail: impl Into<String>,
    fix: Option<String>,
    button: Option<Div>,
) -> Div {
    let detail: String = detail.into();
    let mut lines = col()
        .gap(2.0_f32)
        .flex_1()
        .child(words(name.into(), TextStyle::TITLE_SMALL));
    if !detail.is_empty() {
        lines = lines.child(muted(detail));
    }
    if let Some(f) = fix {
        lines = lines.child(body(format!("→ {f}")));
    }
    if let Some(b) = button {
        lines = lines.child(row().pt(6.0_f32).child(b));
    }
    div()
        .flex()
        .flex_row()
        .items_start()
        .gap(12.0_f32)
        .min_w(0.0)
        .child(
            sized_icon(tone.symbol(), 20.0)
                .flex_none()
                .dyn_style(move |s| s.text_color(tone.accent(&color_scheme()))),
        )
        .child(lines)
}

/// `~/` stands for the home directory, as in a shell.
pub fn path_of(typed: &str) -> std::path::PathBuf {
    let typed = typed.trim();
    match (typed.strip_prefix("~/"), std::env::home_dir()) {
        (Some(rest), Some(home)) => home.join(rest),
        _ => typed.into(),
    }
}

/// A few values to choose from, of which one is always on.
pub fn choice<T: Copy + PartialEq + 'static>(
    all: Vec<(T, &'static str)>,
    now: impl Fn() -> T + Copy + 'static,
    set: impl Fn(T) + Copy + 'static,
) -> Div {
    row().children(all.into_iter().map(|(v, label)| {
        filter_chip(
            label,
            Binding::new(
                move || now() == v,
                move |on: bool| {
                    if on {
                        set(v)
                    }
                },
            ),
        )
    }))
}

#[cfg(test)]
mod tests {
    use super::breakable;

    #[test]
    fn only_long_words_may_break() {
        for short in [
            "a short text",
            "alice/demo",
            "日本語の長い文章は、どこでも改行できます。",
        ] {
            assert_eq!(breakable(short), short);
        }
        let key = format!("did:key:{}", "z6Mk".repeat(12));
        let shown = breakable(&key);
        assert!(shown.split('\u{200b}').all(|p| p.len() <= 12), "{shown}");
        assert_eq!(shown.replace('\u{200b}', ""), key);
    }
}
