//! The window: a list of places on the left, the chosen one beside it, and what runs at the
//! bottom.

mod accounts;
mod forms;
mod kit;
mod repos;
mod system;

use crate::app::{App, Place};
use crate::prefs::Prefs;
use anti_webui::core::prelude::*;
use anti_webui_md3e::components::*;
use anti_webui_md3e::typography::TextStyle;
use anti_webui_md3e::{color_scheme, icons};
use kit::*;

const PLACES: [Place; 8] = [
    Place::Accounts,
    Place::Repositories,
    Place::Backups,
    Place::Restore,
    Place::Scan,
    Place::History,
    Place::Doctor,
    Place::Settings,
];

/// Below this width the list of places shows only pictures and short names.
const WIDE: f32 = 1000.0;

/// The whole window.
pub fn root(app: App) -> Div {
    let language = memo(move || app.prefs.with(|p: &Prefs| p.language));
    div()
        .size_full()
        .relative()
        .on_resized(move |w, _| app.width.set_if_changed(w))
        .dyn_style(|s| {
            let c = color_scheme();
            s.bg(c.surface).text_color(c.on_surface)
        })
        .child(for_each(
            move || vec![language.get()],
            |l| *l,
            move |_| shell(app).absolute().inset(0.0),
        ))
}

fn shell(app: App) -> Div {
    let names = vec![
        nav_item(icons::ACCOUNT_CIRCLE, app.t("アカウント", "Accounts")),
        nav_item(icons::FOLDER, app.t("リポジトリ", "Repositories")),
        nav_item(icons::CLOUD_SYNC, app.t("バックアップ", "Backups")),
        nav_item(icons::SETTINGS_BACKUP_RESTORE, app.t("復元", "Restore")),
        nav_item(icons::SHIELD, app.t("機密検査", "Secrets")),
        nav_item(icons::MANAGE_HISTORY, app.t("履歴", "History")),
        nav_item(icons::MONITOR_HEART, app.t("診断", "Checks")),
        nav_item(icons::SETTINGS, app.t("設定", "Settings")),
    ];
    let wide = memo(move || app.width.get() >= WIDE);
    let rail = wide_navigation_rail(
        names,
        move || {
            let now = app.place.get();
            PLACES
                .iter()
                .position(|p| *p == now || matches!((p, &now), (Place::Accounts, Place::Account(_))))
                .unwrap_or(0)
        },
        move |i| app.go(PLACES[i].clone()),
        move || wide.get(),
        None,
    );
    let place = for_each(
        move || vec![app.place.get()],
        |p| p.clone(),
        move |p| {
            div().absolute().inset(0.0).child(match p {
                Place::Accounts => accounts::list(app),
                Place::Account(id) => accounts::one(app, id),
                Place::Repositories => repos::list(app),
                Place::Backups => repos::backups(app),
                Place::Restore => repos::restore(app),
                Place::Scan => repos::scan(app),
                Place::History => repos::history(app),
                Place::Doctor => system::doctor(app),
                Place::Settings => system::settings(app),
            })
        },
    );
    div()
        .flex()
        .flex_row()
        .child(div().flex_none().h(pct(100.0)).overflow_y_scroll().child(rail))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w(0.0)
                .child(div().relative().flex_1().min_h(0.0).overflow_hidden().child(place))
                .child(jobs(app)),
        )
        .child(forms::host(app))
        .child(question(app))
        .child(failure(app))
        .child(app.bars.view())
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
            }))
    })
}

fn question(app: App) -> impl IntoView {
    dialog(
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
            sheet(&q.title)
                .child(muted(app.core(&q.text)))
                .child(buttons.child(yes))
        },
    )
}

/// The inside of a dialog.
fn sheet(heading: &str) -> Div {
    col()
        .gap(16.0_f32)
        .p(24.0_f32)
        .w(480.0)
        .max_w(pct(100.0))
        .child(TextStyle::HEADLINE_SMALL.apply(text(heading.to_owned())))
}

fn failure(app: App) -> impl IntoView {
    dialog(
        move || app.failure.with(Option::is_some),
        move || app.failure.set(None),
        move || {
            let Some(e) = app.failure.get_untracked() else {
                return div();
            };
            let mut d = sheet(app.error(e.code)).child(body(app.core(&e.message)));
            if let Some(t) = &e.target {
                d = d.child(muted(t.clone()));
            }
            if let Some(c) = &e.cause {
                // Some programs print pages. The start says what is wrong.
                let short: String = c.chars().take(1500).collect();
                d = d.child(div().max_h(220.0).overflow_y_scroll().child(muted(short)));
            }
            if let Some(h) = &e.hint {
                d = d.child(body(format!("→ {}", app.core(h))));
            }
            let report = serde_json::to_string_pretty(&e).unwrap_or_default();
            d.child(
                row().justify_between().child(muted(e.code.as_str())).child(
                    row()
                        .child(text_button(app.t("詳細をコピー", "Copy details")).on_click(move |_| {
                            set_clipboard(ClipboardKind::Clipboard, report.clone());
                        }))
                        .child(button(app.t("閉じる", "Close")).on_click(move |_| app.failure.set(None))),
                ),
            )
        },
    )
}
