//! The storage that rclone keeps backups on: what there is, what protects it, and what is missing.

use super::kit::*;
use super::repos;
use crate::app::{App, Form, Place};
use crate::desktop;
use anti_webui::core::prelude::*;
use anti_webui_md3e::components::*;
use anti_webui_md3e::icons;
use gm_core::bundle_remote;
use gm_providers::rclone::{self, LoginState, Storage};

/// The five levels of support, with the names that <https://rclone.org/tiers/> gives them.
pub fn tier(app: App, n: u8) -> (String, &'static str, Mood) {
    let (name, about, tone) = match n {
        1 => (
            "Core",
            app.t(
                "rcloneの中核です。すべてのテストに合格し、積極的に保守されています。",
                "Part of the core of rclone: it passes every test and is maintained first.",
            ),
            Mood::Good,
        ),
        2 => (
            "Stable",
            app.t(
                "安定しています。まれな条件で小さな問題が残る場合があります。",
                "Stable. Small problems may be left in rare cases.",
            ),
            Mood::Good,
        ),
        3 => (
            "Supported",
            app.t(
                "利用できますが、制限や既知の問題があります。",
                "It works, with limits or known problems.",
            ),
            Mood::Note,
        ),
        4 => (
            "Experimental",
            app.t(
                "実験的です。唯一のバックアップ先にはしないでください。",
                "Experimental. Do not make it the only backup.",
            ),
            Mood::Note,
        ),
        _ => (
            "Deprecated",
            app.t(
                "保守が終了しています。新しいバックアップ先には使わないでください。",
                "No longer maintained. Do not use it for a new backup.",
            ),
            Mood::Bad,
        ),
    };
    (format!("Tier {n} · {name}"), about, tone)
}

fn worst(s: &Storage) -> Option<Mood> {
    if s.login == LoginState::Missing {
        Some(Mood::Bad)
    } else if s.keys_saved == Some(false) || s.shared_client {
        Some(Mood::Note)
    } else {
        None
    }
}

fn add(app: App, style: ButtonStyle) -> Div {
    act(
        app.t("ストレージを追加", "Add a storage"),
        style.icon(icons::ADD),
        move || app.form.set(Some(Form::AddStorage(None))),
    )
}

pub fn list(app: App) -> Div {
    let lines = dyn_view(move || match app.storage.get() {
        None => col().px(16.0_f32).child(indeterminate_linear_progress().w(pct(100.0))),
        Some(Err(e)) => col().px(16.0_f32).child(state_line(
            Mood::Bad,
            app.error(e.code),
            app.core(&e.message),
            e.hint.as_deref().map(|h| app.core(h)),
        )),
        Some(Ok(all)) if all.is_empty() => empty(
            icons::DATABASE,
            app.t("ストレージはまだありません", "There is no storage yet"),
            app.t(
                "クラウドや外付けディスクをrcloneで追加します。",
                "Add a cloud storage or a disk with rclone.",
            ),
            Some(add(app, ButtonStyle::filled())),
        ),
        Some(Ok(all)) => {
            let mut d = col().gap(2.0_f32);
            for (encrypted, name) in [
                (true, app.t("暗号化リモート", "Encrypted remotes")),
                (false, app.t("通常のリモート", "Plain remotes")),
            ] {
                let part: Vec<_> = all.iter().filter(|s| s.encrypted == encrypted).cloned().collect();
                if !part.is_empty() {
                    d = d.child(group(name)).children(part.into_iter().map(|s| line(app, s)));
                }
            }
            d
        }
    });
    pane(
        Head::new(app.t("ストレージ", "Storage")).actions(vec![
            icon_act(icons::REFRESH, app.t("再確認", "Check again"), move || {
                app.load_storage()
            }),
            icon_act(
                icons::ADD,
                app.t("ストレージを追加", "Add a storage"),
                move || app.form.set(Some(Form::AddStorage(None))),
            ),
        ]),
        lines,
    )
}

fn line(app: App, s: Storage) -> Div {
    let detail = match (&s.on, s.tier) {
        (Some((on, _)), _) => format!("{} {on}", app.t("保存先:", "on")),
        (None, Some(t)) => format!("{} · Tier {t}", s.kind),
        (None, None) => s.kind.clone(),
    };
    let (chosen, open) = (s.name.clone(), s.name.clone());
    entry(
        Entry {
            symbol: if s.encrypted { icons::ENCRYPTED } else { icons::DATABASE },
            detail,
            spoken: format!("{}: {}", app.t("ストレージ", "Storage"), s.name),
            end: worst(&s).map(mark),
            name: s.name,
        },
        move || app.place.with(|p| matches!(p, Place::Remote(n) if *n == chosen)),
        move || app.go(Place::Remote(open.clone())),
    )
}

pub fn nothing(app: App) -> Div {
    let compare = |symbol, name: &str, about: &str, tone| {
        card()
            .child(
                row()
                    .gap(12.0_f32)
                    .child(sized_icon(symbol, 24.0))
                    .child(title(name))
                    .child(chip(
                        match tone {
                            Mood::Good => app.t("非公開リポジトリ向け", "For private repositories"),
                            _ => app.t("中身は読める状態", "Contents can be read"),
                        },
                        tone,
                    )),
            )
            .child(muted(about))
    };
    page(
        Head::new(app.t("ストレージ", "Storage")).subtitle(app.t(
            "rcloneの設定をそのまま利用します",
            "These are the settings of rclone itself",
        )),
        None,
        col()
            .gap(16.0_f32)
            .child(columns(
                vec![compare(
                    icons::DATABASE,
                    app.t("通常のリモート", "Plain remote"),
                    app.t(
                        "Google DriveやS3、外付けディスクなどの保存場所そのものです。保存したファイルは、ストレージの運営者やアカウントを使える人が読めます。",
                        "The place itself, such as Google Drive, S3 or a disk. Whoever runs it or can use the account can read the files.",
                    ),
                    Mood::Note,
                )],
                vec![compare(
                    icons::ENCRYPTED,
                    app.t("暗号化リモート(crypt)", "Encrypted remote (crypt)"),
                    app.t(
                        "通常のリモートの上に重ねて使います。内容とファイル名を、送信前にこのコンピューターで暗号化します。鍵を失うと復元できません。",
                        "It stands on top of a plain remote and encrypts contents and names on this computer before they are sent. Without its keys nothing can be restored.",
                    ),
                    Mood::Good,
                )],
            ))
            .child(row().child(add(app, ButtonStyle::filled()))),
    )
}

pub fn one(app: App, name: String) -> Div {
    let (shown, test, gone) = (name.clone(), name.clone(), name.clone());
    let actions = vec![
        act(
            app.t("接続を確認", "Check now"),
            ButtonStyle::tonal().icon(icons::REFRESH),
            move || {
                let (name, shown) = (test.clone(), test.clone());
                app.run(
                    app.t("ストレージを確認中", "Checking the storage"),
                    move |ctx, _| async move { rclone::check(&ctx, &name).await },
                    move |()| app.say(format!("{shown}: {}", app.t("読み取れます", "can be read"))),
                );
            },
        ),
        icon_act(
            icons::DELETE,
            app.t("設定を削除", "Remove the settings"),
            move || {
                let name = gone.clone();
                app.start(
                    None,
                    crate::backend::Stop::Drop,
                    move |ctx, _| async move { rclone::plan_removal(&ctx, &name).await },
                    move |r| match r {
                        Ok(plan) => app.form.set(Some(Form::RemoveStorage(plan))),
                        Err(e) => app.failed(e),
                    },
                );
            },
        ),
    ];
    let content = dyn_view(move || {
        let Some(Ok(all)) = app.storage.get() else {
            return col().child(indeterminate_linear_progress().w(pct(100.0)));
        };
        let Some(s) = all.iter().find(|s| s.name == shown) else {
            return empty(
                icons::DATABASE,
                app.t(
                    "このストレージの設定はありません",
                    "There are no settings for this storage",
                ),
                "",
                None,
            );
        };
        let above: Vec<&Storage> = all
            .iter()
            .filter(|x| x.on.as_ref().is_some_and(|(on, _)| *on == s.name))
            .collect();
        let mut left = vec![kind(app, s, &above)];
        if s.login != LoginState::NotNeeded {
            left.push(login(app, s));
        }
        if let Some(saved) = s.keys_saved {
            left.push(keys(app, saved));
        }
        let mut right = vec![usage(app, s)];
        if let Some(t) = s.tier {
            let (word, about, tone) = tier(app, t);
            right.push(section(
                app.t("rcloneでの位置づけ", "Support by rclone"),
                vec![chip(word, tone)],
                col().child(muted(about)).child(row().child(link(
                    app,
                    app.t("Tierの説明を開く", "About the tiers"),
                    rclone::TIERS,
                ))),
            ));
        }
        columns(left, right)
    });
    page(Head::new(&name).back(super::back(app)).actions(actions), None, content)
}

/// Opens an official page in the browser.
pub fn link(app: App, label: &str, url: &'static str) -> Div {
    act(label, ButtonStyle::text().icon(icons::OPEN_IN_BROWSER), move || {
        app.start(
            None,
            crate::backend::Stop::Drop,
            move |_, _| desktop::browse(url),
            move |r| {
                if let Err(e) = r {
                    app.failed(e);
                }
            },
        )
    })
}

fn kind(app: App, s: &Storage, above: &[&Storage]) -> Div {
    if let Some((on, path)) = s.on.as_ref().filter(|_| s.encrypted) {
        let below = on.clone();
        return section(
            app.t("種類", "Kind"),
            vec![chip(app.t("暗号化リモート", "Encrypted remote"), Mood::Good)],
            col()
                .child(muted(app.t(
                    "内容とファイル名は、送信前にこのコンピューターで暗号化されます。",
                    "Contents and names are encrypted on this computer before they are sent.",
                )))
                .child(body(format!("{} {on}:{path}", app.t("保存先:", "Files are kept at:"))))
                .child(row().child(act(
                    app.t("保存先のリモートを開く", "Open the remote below"),
                    ButtonStyle::outlined(),
                    move || app.go(Place::Remote(below.clone())),
                ))),
        );
    }
    let mut content = col().child(body(s.kind.clone()));
    if above.is_empty() {
        let name = s.name.clone();
        content = content
            .child(muted(app.t(
                "ストレージの運営者やアカウントを使える人は、保存したファイルを読めます。非公開リポジトリには暗号化リモートを重ねてください。",
                "Whoever runs the storage or can use the account can read the files. Put an encrypted remote on top for private repositories.",
            )))
            .child(row().child(act(
                app.t("暗号化リモートを作成", "Make an encrypted remote"),
                ButtonStyle::filled().icon(icons::ENCRYPTED),
                move || app.form.set(Some(Form::Encrypt(name.clone()))),
            )));
    } else {
        content = content
            .child(muted(app.t(
                "この上に暗号化リモートがあります。バックアップにはそちらを使ってください。",
                "There is an encrypted remote on top of it. Use that one for backups.",
            )))
            .child(row().children(above.iter().map(|x| {
                let name = x.name.clone();
                act(&x.name, ButtonStyle::tonal().icon(icons::ENCRYPTED), move || {
                    app.go(Place::Remote(name.clone()))
                })
            })));
    }
    section(
        app.t("種類", "Kind"),
        vec![chip(app.t("通常のリモート", "Plain remote"), Mood::Quiet)],
        content,
    )
}

fn login(app: App, s: &Storage) -> Div {
    let name = s.name.clone();
    let there = s.login == LoginState::Present;
    let (word, tone) = if there {
        (app.t("ログイン済み", "Logged in"), Mood::Good)
    } else {
        (app.t("ログインが必要", "Login needed"), Mood::Bad)
    };
    let mut content = col().child(muted(app.t(
        "rcloneがブラウザーを開きます。ログイン情報はrcloneの設定に保存され、GitMultiは保持しません。",
        "rclone opens the browser. The login is kept in the settings of rclone, and GitMulti keeps nothing.",
    )));
    if s.shared_client {
        content = content.child(solved_line(
            Mood::Note,
            app.t("共有のクライアントIDを使っています", "It uses the client ID that everybody shares"),
            app.t(
                "rcloneはこのIDの廃止を告知しています。自分のクライアントIDを使い、別の名前でストレージを追加してください。",
                "rclone is retiring this ID. Add the storage again under another name with a client ID of your own.",
            ),
            None,
            Some(link(app, app.t("作成手順を開く", "How to make one"), rclone::DRIVE_GUIDE)),
        ));
    }
    let style = if there {
        ButtonStyle::outlined()
    } else {
        ButtonStyle::filled()
    };
    section(
        app.t("ログイン", "Login"),
        vec![chip(word, tone)],
        content.child(row().child(act(
            app.t("ブラウザーでログイン", "Log in with the browser"),
            style.icon(icons::LOGIN),
            move || app.connect_storage(name.clone()),
        ))),
    )
}

fn keys(app: App, saved: bool) -> Div {
    let (word, tone) = if saved {
        (app.t("控えあり", "Copy exists"), Mood::Good)
    } else {
        (app.t("控えなし", "No copy"), Mood::Bad)
    };
    section(
        app.t("暗号化鍵の控え", "Copy of the keys"),
        vec![chip(word, tone)],
        col()
            .child(muted(app.t(
                "鍵を失うと、誰も復元できません。rcloneの設定全体をパスフレーズで暗号化して書き出し、別の場所に保管してください。",
                "Nobody can restore lost keys. Export the settings of rclone, encrypted with a passphrase, and keep them in another place.",
            )))
            .child(
                row()
                    .child(act(
                        app.t("控えを書き出す", "Export a copy"),
                        if saved { ButtonStyle::outlined() } else { ButtonStyle::filled() }.icon(icons::FILE_UPLOAD),
                        move || app.form.set(Some(Form::ExportIdentity("rclone"))),
                    ))
                    .child(act(
                        app.t("控えから取り込む", "Import a copy"),
                        ButtonStyle::outlined().icon(icons::DOWNLOAD),
                        move || app.form.set(Some(Form::ImportIdentity("rclone"))),
                    )),
            ),
    )
}

fn usage(app: App, s: &Storage) -> Div {
    let repo = repos::current(app).map(|p| repos::name_of(&p));
    let folder = repo.clone().unwrap_or_else(|| "backup".into());
    let address = format!("{}://{}/{folder}", bundle_remote::SCHEME, s.name);
    let mut content = col()
        .child(muted(app.t(
            "バックアップ先のURLとして使います。末尾のフォルダー名は変更できます。",
            "This is the URL of a backup target. The directory at its end may be another one.",
        )))
        .child(copyable(app, address.clone()));
    if let Some(name) = repo {
        content = content.child(row().child(act(
            &format!("{} {name}", app.t("バックアップ先に追加:", "Use it as a backup of")),
            ButtonStyle::tonal().icon(icons::ADD_LINK),
            move || app.form.set(Some(Form::AddTarget(address.clone()))),
        )));
    }
    section(app.t("バックアップでの使い方", "Use for backups"), vec![], content)
}
