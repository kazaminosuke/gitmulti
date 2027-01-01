//! The window: the areas at the side or, in a narrow window, at the bottom. An area with a list
//! shows it beside the chosen page where there is room, as the list-detail layout of Material Design.

mod accounts;
mod forms;
mod kit;
mod repos;
mod storage;
mod system;

use crate::app::{App, Area, Place};
use crate::prefs::Prefs;
use anti_webui::core::prelude::*;
use anti_webui_md3e::components::*;
use anti_webui_md3e::typography::TextStyle;
use anti_webui_md3e::{color_scheme, icons};
use gm_core::{ErrorCode, GmError};
use kit::*;

const AREAS: [(Area, Place); 5] = [
    (Area::Accounts, Place::Accounts),
    (Area::Repositories, Place::Repositories),
    (Area::Storage, Place::Storage),
    (Area::Doctor, Place::Doctor),
    (Area::Settings, Place::Settings),
];

/// The window size classes of Material Design.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum Size {
    Compact,
    Medium,
    Expanded,
    Large,
    ExtraLarge,
}

impl Size {
    fn of(width: f32) -> Self {
        match width {
            w if w < 600.0 => Self::Compact,
            w if w < 840.0 => Self::Medium,
            w if w < 1200.0 => Self::Expanded,
            w if w < 1600.0 => Self::Large,
            _ => Self::ExtraLarge,
        }
    }
    /// Whether a list and a page fit next to each other.
    fn two_panes(self) -> bool {
        self >= Self::Expanded
    }
}

/// The whole window.
pub fn root(app: App) -> Div {
    let language = memo(move || app.prefs.with(|p: &Prefs| p.language));
    let over = signal(false);
    div()
        .size_full()
        .relative()
        .on_resized(move |w, h| {
            app.width.set_if_changed(w);
            app.height.set_if_changed(h);
        })
        .dyn_style(|s| {
            let c = color_scheme();
            s.bg(c.surface).text_color(c.on_surface)
        })
        // A directory can be dropped anywhere.
        .on_files(move |files, _| {
            app.add_repositories(files.iter().filter_map(|f| f.path()).map(Into::into).collect());
        })
        .on_drag_hover(move |on| over.set(on))
        .child(for_each(
            move || vec![language.get()],
            |l| *l,
            move |_| shell(app).absolute().inset(0.0),
        ))
        .child(show(move || over.get(), move || drop_hint(app)))
}

fn drop_hint(app: App) -> Div {
    div()
        .absolute()
        .inset(0.0)
        .pointer_events_none()
        .p(24.0_f32)
        .dyn_style(|s| s.bg(color_scheme().scrim.with_alpha(0.32)))
        .child(
            col()
                .size_full()
                .items_center()
                .justify_center()
                .rounded(28.0_f32)
                .dyn_style(|s| {
                    let c = color_scheme();
                    s.bg(c.primary_container.with_alpha(0.92))
                        .text_color(c.on_primary_container)
                })
                .child(sized_icon(icons::CREATE_NEW_FOLDER, 48.0))
                .child(TextStyle::TITLE_LARGE.apply(text(
                    app.t("ドロップしてリポジトリを追加", "Drop to add the repository"),
                ))),
        )
}

fn destinations(app: App) -> Vec<NavItem> {
    AREAS
        .iter()
        .map(|(area, _)| match area {
            Area::Accounts => nav_item(icons::ACCOUNT_CIRCLE, app.t("アカウント", "Accounts")),
            Area::Repositories => nav_item(icons::FOLDER, app.t("リポジトリ", "Repositories")),
            Area::Storage => nav_item(icons::DATABASE, app.t("ストレージ", "Storage")),
            Area::Doctor => nav_item(icons::MONITOR_HEART, app.t("診断", "Checks")),
            Area::Settings => nav_item(icons::SETTINGS, app.t("設定", "Settings")),
        })
        .collect()
}

fn shell(app: App) -> Div {
    let size = memo(move || Size::of(app.width.get()));
    let chosen = move || {
        let area = app.place.with(Place::area);
        AREAS.iter().position(|(a, _)| *a == area).unwrap_or(0)
    };
    let go = move |i: usize| app.go(AREAS[i].1.clone());
    let bottom = memo(move || size.get() == Size::Compact);
    let rail = show(
        move || !bottom.get(),
        move || {
            div()
                .flex_none()
                .h(pct(100.0))
                .overflow_y_scroll()
                .child(wide_navigation_rail(
                    destinations(app),
                    chosen,
                    go,
                    move || size.get() >= Size::Large,
                    None,
                ))
        },
    );
    let bar = show(
        move || bottom.get(),
        move || navigation_bar(destinations(app), chosen, go),
    );
    let key = memo(move || (app.place.with(Place::area), size.get().two_panes()));
    let contents = for_each(
        move || vec![key.get()],
        |k| *k,
        move |(area, two)| div().absolute().inset(0.0).child(contents(app, area, two, size)),
    );
    div()
        .flex()
        .flex_row()
        .child(rail)
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w(0.0)
                .child(div().relative().flex_1().min_h(0.0).overflow_hidden().child(contents))
                .child(jobs(app))
                .child(bar),
        )
        .child(forms::host(app))
        .child(question(app))
        .child(failure(app))
        .child(app.bars.view())
}

/// One area. With a list it has two panes, or shows one of them.
fn contents(app: App, area: Area, two: bool, size: Memo<Size>) -> Div {
    let list = match area {
        Area::Accounts => accounts::list,
        Area::Repositories => repos::list,
        Area::Storage => storage::list,
        Area::Doctor => return system::doctor(app),
        Area::Settings => return system::settings(app),
    };
    let here = move || {
        let place = app.place.get();
        // Another repository gets a page of its own, or its buttons would act on the one before.
        let of = (area == Area::Repositories)
            .then(|| app.prefs.with(|p| p.current.clone()))
            .flatten();
        // The page of another area is already on its way.
        if place.area() == area {
            vec![(place, of)]
        } else {
            vec![]
        }
    };
    let detail = move |p: Place| match p {
        Place::Account(id) => accounts::one(app, id),
        Place::Backups | Place::Restore | Place::Scan | Place::History => repos::one(app, p),
        Place::Remote(name) => storage::one(app, name),
        Place::Repositories if app.prefs.with_untracked(|p| p.current.is_some()) => repos::one(app, Place::Backups),
        Place::Repositories => repos::nothing(app),
        Place::Storage => storage::nothing(app),
        _ => accounts::nothing(app),
    };
    if !two {
        return div()
            .size_full()
            .relative()
            .child(for_each(here, Clone::clone, move |(p, _)| {
                div()
                    .absolute()
                    .inset(0.0)
                    .child(if p.list().is_some() { detail(p) } else { list(app) })
            }));
    }
    div()
        .size_full()
        .flex()
        .flex_row()
        .child(
            div()
                .flex_none()
                .h(pct(100.0))
                .dyn_style(move |s| {
                    s.w(match size.get() {
                        Size::ExtraLarge => 412.0,
                        Size::Large => 360.0,
                        _ => 320.0,
                    })
                })
                .child(list(app)),
        )
        .child(
            div()
                .flex_1()
                .min_w(0.0)
                .relative()
                .child(for_each(here, Clone::clone, move |(p, _)| {
                    div().absolute().inset(0.0).child(detail(p))
                })),
        )
}

/// Whether the list stands next to the page now. The pages are made again when that changes.
fn two_panes(app: App) -> bool {
    app.width.with_untracked(|w| Size::of(*w).two_panes())
}

/// The way back to the list, where the list is not next to the page.
fn back(app: App) -> Option<Div> {
    let list = app.place.with_untracked(Place::list)?;
    (!two_panes(app)).then(|| {
        icon_act(
            icons::ARROW_BACK,
            app.t("一覧へ戻る", "Back to the list"),
            move || app.go(list.clone()),
        )
    })
}

/// What runs now. Every line can be stopped.
fn jobs(app: App) -> impl IntoView {
    dyn_view(move || {
        let all = app.jobs.get();
        if all.is_empty() {
            return div().hidden();
        }
        col()
            .flex_none()
            .px(24.0_f32)
            .py(12.0_f32)
            .max_h(260.0)
            .overflow_y_scroll()
            .dyn_style(|s| s.bg(color_scheme().surface_container_high))
            .children(all.into_iter().map(|j| {
                let page = j.page.clone().map(|url| {
                    col()
                        .gap(4.0_f32)
                        .child(muted(app.t(
                            "ブラウザーでログインを完了してください。開かない場合は、このURLを開きます。",
                            "Finish the login in the browser. If it did not open, go to this address.",
                        )))
                        .child(copyable(app, url))
                });
                let phases = j.phases.iter().map(|(t, p)| muted(format!("{t}: {}", app.phase(*p))));
                let id = j.id;
                let label = if j.stopping {
                    app.t("中止しています…", "Stopping…").to_owned()
                } else {
                    j.label.clone()
                };
                let spoken = label.clone();
                col()
                    .gap(6.0_f32)
                    .access(move |a| a.role(Role::Status).label(spoken.clone()))
                    .child(
                        row()
                            .justify_between()
                            .child(TextStyle::LABEL_LARGE.apply(text(label)))
                            .child(
                                labelled(
                                    app.t("中止", "Stop"),
                                    ButtonStyle::outlined()
                                        .icon(icons::CANCEL)
                                        .disabled_when(move || j.stopping),
                                )
                                .on_click(move |_| app.stop(id)),
                            ),
                    )
                    .child(indeterminate_linear_progress().w(pct(100.0)))
                    .child(row().gap(16.0_f32).children(phases))
                    .children(page)
            }))
    })
}

fn question(app: App) -> impl IntoView {
    modal(
        move || app.question.with(Option::is_some),
        move || app.question.set(None),
        move || {
            let Some(q) = app.question.get_untracked() else {
                return div();
            };
            let mut buttons = row().justify_end();
            if !q.notice {
                buttons =
                    buttons.child(text_button(app.t("キャンセル", "Cancel")).on_click(move |_| app.question.set(None)));
            }
            let action = q.action.clone();
            let yes = act(&q.yes, ButtonStyle::filled(), move || {
                app.question.set(None);
                action();
            });
            sheet(app, Width::Small, &q.title)
                .child(muted(app.core(&q.text)))
                .end(buttons.child(yes))
        },
    )
}

/// A button that leads to where the failure can be solved.
fn way_out(app: App, e: &GmError) -> Option<(String, Box<dyn Fn()>)> {
    use ErrorCode as E;
    let target = e.target.as_deref().unwrap_or("");
    let provider = app
        .backend
        .registry
        .0
        .iter()
        .find(|p| p.descriptor().id == target)
        .cloned();
    let to = |label: &str, place: Place| -> Option<(String, Box<dyn Fn()>)> {
        Some((label.into(), Box::new(move || app.go(place.clone()))))
    };
    match e.code {
        E::AuthRequired | E::AuthFailed if provider.as_ref().is_some_and(|p| p.unlocks()) => {
            let id = provider?.descriptor().id;
            Some((
                app.t("鍵のロックを解除", "Unlock the key").into(),
                Box::new(move || app.form.set(Some(crate::app::Form::Unlock(id)))),
            ))
        }
        E::AuthRequired | E::AuthFailed | E::ProviderDisabled | E::DependencyMissing if provider.is_some() => to(
            app.t("アカウントを開く", "Open the account"),
            Place::Account(provider?.descriptor().id),
        ),
        E::SecretsDetected | E::Uninspectable => to(app.t("機密検査を開く", "Open the scan"), Place::Scan),
        E::KeyringUnavailable | E::ScannerMissing | E::InvalidConfig | E::ScanFailed => {
            to(app.t("診断を開く", "Open the checks"), Place::Doctor)
        }
        E::PartialFailure => to(app.t("バックアップを開く", "Open the backups"), Place::Backups),
        _ => None,
    }
}

fn failure(app: App) -> impl IntoView {
    modal(
        move || app.failure.with(Option::is_some),
        move || app.failure.set(None),
        move || {
            let Some(e) = app.failure.get_untracked() else {
                return div();
            };
            // What a program said has long lines.
            let width = if e.cause.is_some() { Width::Medium } else { Width::Small };
            let mut d = sheet(app, width, app.error(e.code)).child(body(app.core(&e.message)));
            let named = |t: &str| e.message.to_lowercase().contains(&t.to_lowercase());
            if let Some(t) = e.target.as_ref().filter(|t| !named(t)) {
                d = d.child(muted(t.clone()));
            }
            let advice = match &e.hint {
                Some(h) => app.core(h),
                None => app.advice(e.code).to_owned(),
            };
            if !advice.is_empty() {
                d = d.child(state_line(Mood::Note, app.t("解決方法", "What to do"), advice, None));
            }
            if let Some(c) = &e.cause {
                // Some programs print pages. The start says what is wrong.
                let short: String = c.chars().take(1500).collect();
                d = d.child(
                    col()
                        .gap(4.0_f32)
                        .child(TextStyle::LABEL_LARGE.apply(text(app.t("プログラムの出力", "What the program said"))))
                        .child(
                            div()
                                .max_h(180.0)
                                .overflow_y_scroll()
                                .rounded(8.0_f32)
                                .p(12.0_f32)
                                .dyn_style(|s| s.bg(color_scheme().surface_container_highest))
                                .child(muted(short)),
                        ),
                );
            }
            let report = serde_json::to_string_pretty(&e).unwrap_or_default();
            let mut buttons = row()
                .justify_end()
                .child(text_button(app.t("詳細をコピー", "Copy details")).on_click(move |_| {
                    set_clipboard(ClipboardKind::Clipboard, report.clone());
                }));
            let close = app.t("閉じる", "Close");
            if let Some((label, go)) = way_out(app, &e) {
                buttons = buttons
                    .child(act(close, ButtonStyle::text(), move || app.failure.set(None)))
                    .child(act(&label, ButtonStyle::filled(), move || {
                        app.failure.set(None);
                        go();
                    }));
            } else {
                buttons = buttons.child(act(close, ButtonStyle::filled(), move || app.failure.set(None)));
            }
            d.end(buttons)
        },
    )
}
