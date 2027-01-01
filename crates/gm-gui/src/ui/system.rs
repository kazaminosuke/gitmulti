//! First steps, checks of this computer, and settings.

use super::kit::*;
use crate::app::{App, Form, Place};
use crate::desktop;
use crate::prefs::{Accent, Language, Theme, parse_colour};
use crate::theme;
use anti_webui::core::prelude::*;
use anti_webui_md3e::components::*;
use anti_webui_md3e::dynamic::Hct;
use anti_webui_md3e::typography::TextStyle;
use anti_webui_md3e::{color_scheme, icons};
use gm_core::backup;
use gm_core::doctor::Check;

/// What a new user has to do. It disappears when everything is done or closed.
pub fn first_steps(app: App) -> impl IntoView {
    dyn_view(move || {
        if app.prefs.with(|p| p.started) {
            return div().hidden();
        }
        let safe = app.safe.get();
        let store = safe.as_ref().map(|s| s.store.is_ok());
        let key = safe.as_ref().map(|s| s.key.is_some());
        let login = app.rows.with(|r| {
            r.values()
                .filter_map(|r| r.account.as_ref())
                .any(|a| a.setup.enabled && a.setup.authenticated == Some(true))
        });
        let repo = app.known.with(|k| !k.is_empty());
        let line = |ok: Option<bool>, name: &str, detail: &str, button: Option<Div>| {
            let tone = match ok {
                Some(true) => Mood::Good,
                Some(false) => Mood::Note,
                None => Mood::Quiet,
            };
            let mut d = row()
                .justify_between()
                .child(state_line(tone, name, detail, None).flex_1().min_w(240.0));
            if let Some(b) = button.filter(|_| ok == Some(false)) {
                d = d.child(b);
            }
            d
        };
        let go = |label: &str, place: Place| Some(act(label, ButtonStyle::tonal(), move || app.go(place.clone())));
        section(
            app.t("はじめに", "First steps"),
            vec![act(app.t("閉じる", "Close"), ButtonStyle::outlined(), move || {
                app.remember(|p| p.started = true)
            })],
            col()
                .gap(16.0_f32)
                .child(line(
                    store,
                    app.t("OSの資格情報ストア", "Credential store of the system"),
                    app.t(
                        "トークンの保存に使います。GNOME KeyringやKWalletなどが必要です。",
                        "Tokens are kept there. It needs GNOME Keyring, KWallet or something like them.",
                    ),
                    go(app.t("診断", "Checks"), Place::Doctor),
                ))
                .child(line(
                    Some(login),
                    app.t("サービスへのログイン", "Login to a service"),
                    app.t(
                        "アカウント画面の一覧からサービスを選びます。",
                        "Choose a service from the list of accounts.",
                    ),
                    None,
                ))
                .child(line(
                    key,
                    app.t("暗号化バックアップ用の鍵", "Key for encrypted backups"),
                    app.t(
                        "履歴を書き換える前の自動バックアップに使います。",
                        "It protects the backups that are made before history is replaced.",
                    ),
                    go(app.t("設定", "Settings"), Place::Settings),
                ))
                .child(line(
                    Some(repo),
                    app.t("管理するリポジトリ", "A repository to manage"),
                    "",
                    go(app.t("追加", "Add"), Place::Repositories),
                )),
        )
    })
}

fn tone(c: &Check) -> Mood {
    match c.status {
        "ok" => Mood::Good,
        "warning" => Mood::Note,
        _ => Mood::Bad,
    }
}

/// `provider iris` and `backup far` keep their own part.
fn check_name(app: App, name: &str) -> String {
    match name.split_once(' ') {
        Some(("provider", id)) => app
            .backend
            .registry
            .get(id)
            .map_or_else(|_| id.to_owned(), |p| app.core(p.descriptor().name)),
        Some(("backup", target)) => format!("{} {target}", app.t("バックアップ先", "Backup")),
        _ => app.step(name),
    }
}

/// The page where a check can be solved. What is fine needs none.
fn way(app: App, name: &str) -> Option<Div> {
    let fine = app.checks.with_untracked(|all| {
        let mut all = all.iter().flat_map(|a| a.iter());
        all.any(|c| c.name == name && c.status == "ok")
    });
    if fine {
        return None;
    }
    let (label, place) = match name.split_once(' ') {
        Some(("provider", id)) => {
            let id = app.backend.registry.get(id).ok()?.descriptor().id;
            (app.t("アカウントを開く", "Open the account"), Place::Account(id))
        }
        Some(("backup", _)) => (app.t("バックアップを開く", "Open the backups"), Place::Backups),
        _ if name == "local backup key" => (app.t("設定を開く", "Open the settings"), Place::Settings),
        _ => return None,
    };
    Some(act(label, ButtonStyle::tonal(), move || app.go(place.clone())))
}

pub fn doctor(app: App) -> Div {
    let actions = vec![
        act(
            app.t("サービスにも接続して診断", "Check the services too"),
            ButtonStyle::outlined(),
            move || app.diagnose(true),
        ),
        act(
            app.t("診断を実行", "Run the checks"),
            ButtonStyle::filled().icon(icons::MONITOR_HEART),
            move || app.diagnose(false),
        ),
    ];
    let content = dyn_view(move || {
        let Some(list) = app.checks.get() else {
            return empty(
                icons::MONITOR_HEART,
                app.t("まだ診断していません", "Nothing was checked yet"),
                app.t(
                    "`gmulti doctor` と同じ診断を行います。何も変更しません。",
                    "These are the checks of `gmulti doctor`. They change nothing.",
                ),
                None,
            );
        };
        let part = |good: bool| {
            let some: Vec<_> = list.iter().filter(|c| (c.status == "ok") == good).collect();
            (!some.is_empty()).then(|| {
                let (name, tone) = if good {
                    (app.t("問題のない項目", "Fine"), Mood::Good)
                } else {
                    (app.t("確認が必要な項目", "Needs a look"), Mood::Note)
                };
                let count = chip(some.len().to_string(), tone);
                let lines = some.into_iter().map(|c| {
                    solved_line(
                        self::tone(c),
                        check_name(app, &c.name),
                        app.core(&c.detail),
                        c.hint.as_deref().map(|h| app.core(h)),
                        way(app, &c.name),
                    )
                });
                section(
                    name,
                    vec![count],
                    col().gap(16.0_f32).children(lines.collect::<Vec<_>>()),
                )
            })
        };
        columns(part(false).into_iter().collect(), part(true).into_iter().collect())
    });
    page(
        Head::new(app.t("診断", "Checks"))
            .subtitle(app.t(
                "このコンピューターと設定の状態",
                "The state of this computer and its settings",
            ))
            .actions(actions),
        None,
        content,
    )
}

/// A round button in a colour that can be chosen.
fn swatch(app: App, accent: Accent, seed: u32, name: &'static str) -> Div {
    let on = move || app.prefs.with(|p| p.accent == accent);
    let colour = move || theme::sample(seed, app.is_dark());
    tooltip(
        div()
            .w(44.0)
            .h(44.0)
            .flex()
            .items_center()
            .justify_center()
            .rounded(22.0_f32)
            .cursor(CursorIcon::Pointer)
            .focusable()
            .dyn_style(move |s| {
                let (bg, on_it) = colour();
                let s = s.bg(bg).text_color(on_it);
                if on() {
                    s.border(3.0_f32).border_color(color_scheme().on_surface)
                } else {
                    s.border(1.0_f32).border_color(color_scheme().outline)
                }
            })
            .access(move |a| a.role(Role::ToggleButton).label(name).checked(on()))
            .on_click(move |_| app.remember(|p| p.accent = accent))
            .child(show(on, || sized_icon(icons::CHECK, 24.0))),
        name,
    )
}

/// Where the colours come from. Light and dark are chosen elsewhere.
fn colours(app: App) -> Div {
    let now = move || theme::seed(app.prefs.with(|p| p.accent), app.desktop.get());
    let typed = signal(String::new());
    // The field follows the choice, and the choice follows a complete colour in the field.
    effect(move || {
        let hex = format!("#{:06x}", now());
        untrack(|| {
            if parse_colour(&typed.get()) != parse_colour(&hex) {
                typed.set(hex);
            }
        });
    });
    effect(move || {
        let text = typed.get();
        let complete = text.trim().trim_start_matches('#').len() == 6;
        if let Some(c) = parse_colour(&text).filter(|_| complete) {
            untrack(|| {
                if now() != c {
                    app.preview(Accent::Seed(c));
                }
            });
        }
    });
    let hue = Binding::new(
        move || Hct::from_color(Color::from_rgb(now())).hue() as f32,
        move |h: f32| {
            let c = Hct::new(h.into(), 48.0, 40.0).to_argb() & 0xff_ffff;
            app.preview(Accent::Seed(c));
        },
    );
    let mut all = vec![swatch(
        app,
        Accent::Own,
        theme::OWN,
        app.t("GitMultiの標準色", "The colour of GitMulti"),
    )];
    all.extend(
        theme::PRESETS
            .iter()
            .map(|(c, ja, en)| swatch(app, Accent::Seed(*c), *c, app.t(ja, en))),
    );
    let system = dyn_view(move || match app.desktop.get().accent {
        Some(c) => row()
            .child(swatch(
                app,
                Accent::System,
                c,
                app.t("システムのアクセントカラー", "Accent colour of the system"),
            ))
            .child(body(app.t(
                "システムのアクセントカラーに合わせる",
                "Follow the accent colour of the system",
            ))),
        None => col().child(muted(app.t(
            "このデスクトップはアクセントカラーを提供していません",
            "This desktop does not provide an accent colour",
        ))),
    });
    let names = app.t("色相", "Hue");
    col()
        .gap(16.0_f32)
        .child(label(app.t("テーマカラー", "Colour")))
        .child(row().gap(8.0_f32).children(all))
        .child(system)
        .child(label(app.t("好きな色", "Any colour")))
        .child(
            styled_slider(hue, SliderStyle::new().range(0.0..=360.0).no_stops())
                .w(pct(100.0))
                .access(move |a| a.role(Role::Slider).label(names)),
        )
        .child(
            outlined_text_field(
                typed,
                TextFieldStyle::new()
                    .label(app.t("カラーコード", "Colour code"))
                    .placeholder("#2e6b5e")
                    .error_when(move || typed.with(|t| parse_colour(t).is_none()))
                    .on_submit(move |t| {
                        if let Some(c) = parse_colour(t) {
                            app.preview(Accent::Seed(c));
                        }
                    }),
            )
            .w(220.0),
        )
}

fn label(name: &str) -> Text {
    TextStyle::TITLE_SMALL.apply(text(name.to_owned()))
}

/// Hyprland mixes the wallpaper into every window. That is not a colour of this window, so the
/// window only says so and how to exclude it.
fn transparency(app: App) -> View {
    dyn_view(move || {
        let Some((active, inactive)) = app.opacity.get() else {
            return div().hidden();
        };
        let percent = |v: f32| (v * 100.0).round();
        let detail = if app.japanese() {
            format!(
                "Hyprlandがウィンドウを透過しています(使用中 {}%、非使用中 {}%)。壁紙が混ざるため、ダークテーマも明るく見えます。アプリの配色とは別の設定です。",
                percent(active),
                percent(inactive)
            )
        } else {
            format!(
                "Hyprland makes windows transparent ({}% with the focus, {}% without). The wallpaper shows through and lightens dark colours. This is no setting of GitMulti.",
                percent(active),
                percent(inactive)
            )
        };
        let mut d = col().child(state_line(
            Mood::Note,
            app.t("背景の透過", "Transparency"),
            detail,
            None,
        ));
        let config = app
            .backend
            .paths
            .config
            .parent()
            .map(ToOwned::to_owned)
            .unwrap_or_default();
        if let Some(rule) = desktop::hyprland_rule(&config) {
            d = d
                .child(muted(app.t(
                    "このアプリだけを不透明にするには、Hyprlandの設定に次のルールを追加します。",
                    "To keep only this window opaque, add this rule to the configuration of Hyprland.",
                )))
                .child(copyable(app, rule));
        }
        d
    })
}

pub fn settings(app: App) -> Div {
    let look = section(
        app.t("表示", "Appearance"),
        vec![],
        col()
            .gap(16.0_f32)
            .child(label(app.t("テーマ", "Theme")))
            .child(choice(
                vec![
                    (Theme::System, app.t("システムに合わせる", "Like the system")),
                    (Theme::Light, app.t("ライト", "Light")),
                    (Theme::Dark, app.t("ダーク", "Dark")),
                ],
                move || app.prefs.with(|p| p.theme),
                move |t| app.remember(|p| p.theme = t),
            ))
            .child(transparency(app))
            .child(divider())
            .child(colours(app))
            .child(divider())
            .child(label(app.t("言語", "Language")))
            .child(choice(
                vec![
                    (Language::System, app.t("システムに合わせる", "Like the system")),
                    (Language::Ja, "日本語"),
                    (Language::En, "English"),
                ],
                move || app.prefs.with(|p| p.language),
                move |l| app.remember(|p| p.language = l),
            )),
    );
    let safe = dyn_view(move || {
        let Some(s) = app.safe.get() else {
            return card().child(indeterminate_linear_progress().w(pct(100.0)));
        };
        let store = app.t("OSの資格情報ストア", "Credential store of the system");
        let mut all = col().gap(16.0_f32).child(match &s.store {
            Ok(()) => state_line(Mood::Good, store, app.t("利用できます", "It can be used"), None),
            Err(e) => state_line(
                Mood::Bad,
                store,
                app.core(&e.message),
                e.hint.as_deref().map(|h| app.core(h)),
            ),
        });
        let scanner = app.t("機密検査ツール", "Secret scanner");
        all = all.child(match &s.scanner {
            Ok(name) => state_line(Mood::Good, scanner, name.clone(), None),
            Err(why) => state_line(
                Mood::Note,
                scanner,
                why.clone(),
                Some("https://github.com/gitleaks/gitleaks".into()),
            ),
        });
        let name = app.t("暗号化バックアップ用の鍵", "Key for encrypted backups");
        let ready = s.store.is_ok();
        all = match &s.key {
            None => all
                .child(state_line(
                    Mood::Note,
                    name,
                    app.t("まだありません", "There is none yet"),
                    None,
                ))
                .child(
                    row().child(
                        labelled(
                            app.t("鍵を作成", "Create the key"),
                            ButtonStyle::filled().disabled_when(move || !ready),
                        )
                        .on_click(move |_| {
                            app.run(
                                app.t("鍵を作成中", "Creating the key"),
                                |ctx, _| async move { backup::key_init(&ctx) },
                                move |_| {
                                    app.check_safe();
                                    app.reload();
                                    app.form.set(Some(Form::ExportBackupKey));
                                },
                            );
                        }),
                    ),
                ),
            Some(public) => {
                let tone = if s.notice.is_some() { Mood::Note } else { Mood::Good };
                let word = if s.notice.is_some() {
                    app.t(
                        "控えがまだありません。このコンピューターを失うと、バックアップを復元できません。",
                        "There is no copy of it yet. If this computer is lost, no backup can be read.",
                    )
                } else {
                    app.t("控えを書き出し済みです", "A copy was exported")
                };
                all.child(state_line(tone, name, word, None))
                    .child(muted(app.t("公開鍵(秘密ではありません)", "Public half, no secret")))
                    .child(copyable(
                        app,
                        public.chars().take(72).collect::<String>() + if public.len() > 72 { "…" } else { "" },
                    ))
                    .child(row().child(act(
                        app.t("秘密鍵を書き出す", "Export the private key"),
                        ButtonStyle::outlined().icon(icons::FILE_UPLOAD),
                        move || app.form.set(Some(Form::ExportBackupKey)),
                    )))
            }
        };
        section(app.t("安全な保管", "Safe keeping"), vec![], all)
    });
    let paths = &app.backend.paths;
    let place = |name: &str, p: &std::path::Path| {
        col()
            .gap(4.0_f32)
            .child(body(name))
            .child(copyable(app, p.display().to_string()))
    };
    let files = section(
        app.t("ファイルの場所", "Files"),
        vec![],
        col()
            .gap(16.0_f32)
            .child(muted(app.t(
                "`gmulti` コマンドと同じ設定を使います。",
                "The command `gmulti` uses the same settings.",
            )))
            .child(place(app.t("設定", "Settings"), &paths.global_config()))
            .child(place(app.t("バックアップ", "Backups"), &paths.data)),
    );
    page(
        Head::new(app.t("設定", "Settings")).subtitle(concat!("GitMulti ", env!("CARGO_PKG_VERSION"))),
        None,
        columns(vec![look], vec![div().child(safe), files]),
    )
}
