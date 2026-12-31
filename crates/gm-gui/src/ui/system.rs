//! First steps, checks of this computer, and settings.

use super::kit::*;
use crate::app::{App, Form, Place};
use crate::prefs::{Language, Theme};
use anti_webui::core::prelude::*;
use anti_webui_md3e::components::*;
use anti_webui_md3e::icons;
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
        let repo = app.prefs.with(|p| !p.repositories.is_empty());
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
                        "下の一覧からサービスを選びます。",
                        "Choose a service from the list below.",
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
            .map_or_else(|_| id.to_owned(), |p| p.descriptor().name.to_owned()),
        Some(("backup", target)) => format!("{} {target}", app.t("バックアップ先", "Backup")),
        _ => app.step(name),
    }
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
        let lines = |good: bool| {
            col().gap(16.0_f32).children(
                list.iter()
                    .filter(|c| (c.status == "ok") == good)
                    .map(|c| {
                        state_line(
                            tone(c),
                            check_name(app, &c.name),
                            app.core(&c.detail),
                            c.hint.as_deref().map(|h| app.core(h)),
                        )
                    })
                    .collect::<Vec<_>>(),
            )
        };
        let bad = list.iter().filter(|c| c.status != "ok").count();
        let mut all = col().gap(16.0_f32);
        if bad > 0 {
            let count = chip(bad.to_string(), Mood::Note);
            all = all.child(section(
                app.t("確認が必要な項目", "Needs a look"),
                vec![count],
                lines(false),
            ));
        }
        all.child(section(app.t("問題のない項目", "Fine"), vec![], lines(true)))
    });
    screen(
        app.t("診断", "Checks"),
        app.t(
            "このコンピューターと設定の状態",
            "The state of this computer and its settings",
        ),
        actions,
        content,
    )
}

fn options<T: Copy + PartialEq + 'static>(
    all: Vec<(T, &'static str)>,
    now: impl Fn() -> T + Copy + 'static,
    set: impl Fn(T) + Copy + 'static,
) -> Div {
    row().children(all.into_iter().map(|(v, label)| {
        let on = Binding::new(
            move || now() == v,
            move |on: bool| {
                if on {
                    set(v)
                }
            },
        );
        filter_chip(label, on)
    }))
}

pub fn settings(app: App) -> Div {
    let look = section(
        app.t("表示", "Appearance"),
        vec![],
        col()
            .gap(16.0_f32)
            .child(body(app.t("テーマ", "Theme")))
            .child(options(
                vec![
                    (Theme::System, app.t("システムに合わせる", "Like the system")),
                    (Theme::Light, app.t("ライト", "Light")),
                    (Theme::Dark, app.t("ダーク", "Dark")),
                ],
                move || app.prefs.with(|p| p.theme),
                move |t| app.remember(|p| p.theme = t),
            ))
            .child(body(app.t("言語", "Language")))
            .child(options(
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
    screen(
        app.t("設定", "Settings"),
        concat!("GitMulti ", env!("CARGO_PKG_VERSION")),
        vec![],
        col().gap(16.0_f32).child(look).child(safe).child(files),
    )
}
