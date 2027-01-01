//! Questions that need typed answers. A secret stays in its field only until the form ends.

use super::kit::*;
use super::repos;
use crate::app::{App, Form};
use crate::backend::Stop;
use crate::desktop;
use crate::ops::{self, Source};
use anti_webui::core::platform::ImePurpose;
use anti_webui::core::prelude::*;
use anti_webui_md3e::components::*;
use anti_webui_md3e::typography::TextStyle;
use anti_webui_md3e::{color_scheme, icons};
use gm_core::accounts;
use gm_core::backup;
use gm_core::config::Visibility;
use gm_core::git::Repo;
use gm_core::provider::{Capability, Descriptor, Implementation, NewIdentity};
use gm_core::scan;
use gm_core::secretstore::Secret;
use gm_core::targets::NewTarget;
use gm_providers::rclone;
use std::path::PathBuf;

pub fn host(app: App) -> impl IntoView {
    // One form can lead to the next. The last one stays while the dialog fades out.
    let shown = signal(None::<Form>);
    effect(move || {
        if let Some(f) = app.form.get() {
            untrack(|| shown.set(Some(f)));
        }
    });
    modal(
        move || app.form.with(Option::is_some),
        move || app.form.set(None),
        move || {
            let d = || div().flex().flex_col().min_h(0.0);
            d().child(dyn_view(move || match shown.get() {
                None => d(),
                Some(f) => form(app, f),
            }))
        },
    )
}

fn form(app: App, f: Form) -> Div {
    match f {
        Form::Token(id) => login(app, id),
        Form::Unlock(id) => unlock(app, id),
        Form::NewIdentity(id) => new_identity(app, id),
        Form::ImportIdentity(id) => import_identity(app, id),
        Form::ExportIdentity(id) => export_identity(app, id),
        Form::ExportBackupKey => export_backup_key(app),
        Form::NewRepository(id) => new_repository(app, id),
        Form::StartNode(id) => start_node(app, id),
        Form::AddRepository => add_repository(app),
        Form::AddTarget(url) => add_target(app, url),
        Form::AddStorage(None) => choose_kind(app),
        Form::AddStorage(Some(kind)) => add_storage(app, &kind),
        Form::Answer => answer(app),
        Form::Encrypt(on) => encrypt(app, on),
        Form::RemoveStorage(plan) => remove_storage(app, plan),
        Form::Allow(print) => allow(app, print),
        Form::RestoreBranch(s) => restore_branch(app, s),
        Form::RestoreAll(s) => restore_all(app, s),
    }
}

fn descriptor(app: App, id: &str) -> &'static Descriptor {
    app.backend.registry.get(id).expect("a known provider").descriptor()
}

type Value = Signal<String>;

fn field(value: Value, label: &str) -> Div {
    outlined_text_field(value, TextFieldStyle::new().label(label)).w(pct(100.0))
}

/// The field of AntiWebUI for passwords puts what was typed into the tree for screen readers. This
/// one says only that something is there.
fn secret(value: Value, label: impl Into<String>) -> Div {
    let label: String = label.into();
    let spoken = label.clone();
    let focused = signal(false);
    let input = TextStyle::BODY_LARGE
        .apply(text_input())
        .purpose(ImePurpose::Password)
        .value(value)
        .access(move |a| {
            a.label(spoken.clone())
                .value_text(value.with(|v| if v.is_empty() { "" } else { "•••" }))
        })
        .on_focus_change(move |on| focused.set(on))
        .w(pct(100.0))
        .bg(Color::TRANSPARENT)
        .dyn_style(|s| {
            let c = color_scheme();
            s.text_color(c.on_surface).caret_color(c.primary)
        });
    // As the label of an outlined field of AntiWebUI stands once something is in it.
    let name = TextStyle::BODY_SMALL
        .apply(div().absolute().top(-8.0).left(12.0).px(4.0_f32).child(text(label)))
        .dyn_style(move |s| {
            let c = color_scheme();
            s.bg(c.surface_container_high)
                .text_color(if focused.get() { c.primary } else { c.on_surface_variant })
        });
    div()
        .relative()
        .flex()
        .flex_col()
        .justify_center()
        .h(56.0)
        .w(pct(100.0))
        .px(16.0_f32)
        .rounded(4.0_f32)
        .child(input)
        .child(name)
        .dyn_style(move |s| {
            let c = color_scheme();
            let (width, color) = if focused.get() {
                (2.0_f32, c.primary)
            } else {
                (1.0, c.outline)
            };
            s.border(width).border_color(color)
        })
}

/// Takes a secret out of its field.
fn take(value: Value) -> Option<Secret> {
    let text = value.get_untracked();
    value.set(String::new());
    (!text.trim().is_empty()).then(|| Secret::new(text))
}

fn given(value: Value) -> Option<String> {
    Some(value.get_untracked().trim().to_owned()).filter(|t| !t.is_empty())
}

fn filled(value: Value) -> bool {
    value.with(|v| !v.trim().is_empty())
}

/// The buttons at the end. The form closes first, and a failure is shown on its own.
fn done(app: App, yes: &str, ready: impl Fn() -> bool + 'static, f: impl Fn() + 'static) -> Div {
    row()
        .justify_end()
        .child(text_button(app.t("キャンセル", "Cancel")).on_click(move |_| app.form.set(None)))
        .child(
            labelled(yes, ButtonStyle::filled().disabled_when(move || !ready())).on_click(move |_| {
                f();
                app.form.set(None);
            }),
        )
}

/// Asks the desktop for a file or a directory.
pub fn chooser(app: App, directory: bool, then: impl Fn(PathBuf) + Clone + 'static) -> Div {
    act(
        app.t("参照…", "Browse…"),
        ButtonStyle::outlined().icon(icons::FOLDER_OPEN),
        move || {
            let title = app.t("選択", "Choose");
            let then = then.clone();
            app.start(
                None,
                Stop::Drop,
                move |_, _| async move { desktop::choose(title, directory) },
                move |r| match r {
                    Ok(Some(p)) => then(p),
                    Ok(None) => {}
                    Err(e) => app.failed(e),
                },
            );
        },
    )
}

/// A path that does not exist yet, below a directory that the user can choose.
fn new_path(app: App, value: Value, label: &str) -> Div {
    let pick = chooser(app, true, move |dir| {
        if value.is_alive() {
            let old = path_of(&value.get_untracked());
            let name = old.file_name().map(ToOwned::to_owned).unwrap_or_default();
            value.set(dir.join(name).display().to_string());
        }
    });
    col().child(field(value, label)).child(row().child(pick))
}

fn login(app: App, id: &'static str) -> Div {
    let d = descriptor(app, id);
    let (account, token) = (signal(String::new()), signal(String::new()));
    let mut f = sheet(
        app,
        Width::Medium,
        &format!("{} — {}", app.core(d.name), app.t("ログイン", "Login")),
    );
    f = f.child(
        outlined_text_field(
            account,
            TextFieldStyle::new()
                .label(app.t("アカウント名", "Account name"))
                .supporting(move || {
                    app.t("サービスが求める場合のみ入力します", "Only if the service asks for it")
                        .into()
                }),
        )
        .w(pct(100.0)),
    );
    let with_token = d.token.is_some();
    if let Some(t) = d.token {
        f = f
            .child(muted(app.core(t.help)))
            .child(secret(token, app.t("アクセストークン", "Access token")))
            .child(muted(app.t(
                "トークンはOSの資格情報ストアにだけ保存します。",
                "The token is kept only in the credential store of the system.",
            )));
    } else {
        f = f.child(muted(app.t(
            "公式クライアントをターミナルで開きます。資格情報は公式クライアントが管理し、GitMultiは保存しません。",
            "This opens the official program in a terminal. It keeps the credential, and GitMulti stores nothing.",
        )));
    }
    f.end(done(
        app,
        app.t("ログイン", "Log in"),
        move || !with_token || filled(token),
        move || {
            let (account, token) = (given(account), take(token));
            app.run(
                app.t("ログイン中", "Logging in"),
                move |ctx, reg| async move { ops::login(&ctx, reg, id, account, token).await },
                move |who| signed_in(app, d, who),
            );
        },
    ))
}

fn signed_in(app: App, d: &'static Descriptor, who: Option<String>) {
    let mut news = who
        .map(|who| format!("{}: {who}", app.core(d.name)))
        .unwrap_or_default();
    // A login does not allow anything to be sent.
    if !app.is_enabled(d.id) {
        let still_off = app.t(
            "このプロバイダーは無効のままです。利用するには有効にしてください。",
            "This provider is still switched off. Switch it on to use it.",
        );
        news = format!("{news}\n{still_off}").trim().to_owned();
    }
    if !news.is_empty() {
        app.say(news);
    }
    app.check(d.id, true);
}

/// A box to tick with its words, which is never a secret or a confirmation of one.
fn tick(value: Signal<bool>, label: &'static str) -> Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(8.0_f32)
        .child(
            checkbox(value)
                .flex_none()
                .access(move |a| a.role(Role::Checkbox).label(label).checked(value.get())),
        )
        .child(div().flex_1().min_w(0.0).child(body(label)))
}

fn unlock(app: App, id: &'static str) -> Div {
    let p = app.backend.registry.get(id).expect("a known provider");
    let d = p.descriptor();
    let phrase = signal(String::new());
    let stopped = p.has_node() && app.nodes.with_untracked(|n| n.get(id).is_none_or(|n| !n.running));
    let node = signal(stopped);
    let mut f = sheet(app, Width::Small, app.t("鍵のロックを解除", "Unlock the key"))
        .child(muted(app.t(
            "パスフレーズは公式クライアントへ渡すだけで、保存しません。一度解除すると、再起動するまで `gmulti` コマンドとこの画面の両方で使えます。",
            "The passphrase only goes to the official program. The key then stays open for the command `gmulti` and for this window until the computer restarts.",
        )))
        .child(secret(phrase, app.t("パスフレーズ", "Passphrase")));
    if stopped {
        f = f.child(tick(node, app.t("ノードも起動する", "Also start the node")));
    }
    f.end(done(
        app,
        app.t("解除", "Unlock"),
        move || filled(phrase),
        move || {
            let Some(phrase) = take(phrase) else { return };
            let node = node.get_untracked();
            app.run(
                app.t("鍵のロックを解除中", "Unlocking the key"),
                move |ctx, reg| async move { ops::unlock(&ctx, reg, id, phrase, node).await },
                move |who| signed_in(app, d, who),
            );
        },
    ))
}

fn start_node(app: App, id: &'static str) -> Div {
    let phrase = signal(String::new());
    let needed = app
        .nodes
        .with_untracked(|n| n.get(id).is_none_or(|n| n.needs_passphrase));
    let mut f = sheet(app, Width::Small, app.t("ノードを起動", "Start the node")).child(muted(app.t(
        "ノードは他のコンピューターと変更を交換します。停止するまで動き続けます。",
        "The node exchanges changes with other computers. It runs until you stop it.",
    )));
    if needed {
        f = f
            .child(secret(phrase, app.t("鍵のパスフレーズ", "Passphrase of the key")))
            .child(muted(app.t(
                "ノードの起動には毎回必要です。公式クライアントへ渡すだけで、保存しません。",
                "Every start needs it. It only goes to the official program and is not kept.",
            )));
    }
    f.end(done(
        app,
        app.t("起動する", "Start"),
        move || !needed || filled(phrase),
        move || app.start_node(id, take(phrase)),
    ))
}

fn add_repository(app: App) -> Div {
    let typed = signal(String::new());
    let add = move || {
        if let Some(path) = given(typed) {
            app.add_repositories(vec![path_of(&path)]);
        }
    };
    let results = dyn_view(move || {
        let Some(all) = app.found.get() else {
            return col();
        };
        let new: Vec<_> = all.iter().filter(|f| !f.listed).collect();
        if new.is_empty() {
            return col().child(muted(app.t(
                "一覧にないリポジトリは見つかりませんでした",
                "Every repository that was found is on the list already",
            )));
        }
        let more = new.len().saturating_sub(100);
        let lines = new.into_iter().take(100).map(|f| {
            let path = f.path.clone();
            row()
                .justify_between()
                .child(
                    col()
                        .gap(0.0_f32)
                        .flex_1()
                        .child(title(repos::name_of(&f.path)))
                        .child(muted(repos::home_path(&f.path))),
                )
                .child(act(app.t("追加", "Add"), ButtonStyle::tonal(), move || {
                    app.add_repositories(vec![path.clone()])
                }))
        });
        let mut d = col().children(lines);
        if more > 0 {
            d = d.child(muted(format!("+ {more}")));
        }
        d
    });
    sheet(app, Width::Medium, app.t("リポジトリを追加", "Add a repository"))
        .child(
            outlined_text_field(
                typed,
                TextFieldStyle::new()
                    .label(app.t("フォルダーのパス", "Path of the directory"))
                    .placeholder("~/develop/project")
                    .on_submit(move |_| {
                        add();
                        app.form.set(None);
                    }),
            )
            .w(pct(100.0)),
        )
        .child(
            row()
                .child(chooser(app, true, move |p| {
                    app.form.set(None);
                    app.add_repositories(vec![p]);
                }))
                .child(act(
                    app.t("このコンピューターから探す", "Look on this computer"),
                    ButtonStyle::outlined().icon(icons::SEARCH),
                    move || app.search(None),
                )),
        )
        .child(results)
        .end(done(app, app.t("追加", "Add"), move || filled(typed), add))
}

fn new_identity(app: App, id: &'static str) -> Div {
    let d = descriptor(app, id);
    let (name, email, phrase) = (signal(String::new()), signal(String::new()), signal(String::new()));
    let exports = d.feature(Capability::IdentityExport).implementation == Implementation::Implemented;
    sheet(
        app,
        Width::Medium,
        &format!("{} — {}", app.core(d.name), app.t("アカウントを作成", "New account")),
    )
    .child(field(name, app.t("公開される名前", "Public name")))
    .child(field(
        email,
        app.t("メールアドレス(公開・必要な場合)", "Mail address (public, if needed)"),
    ))
    .child(secret(
        phrase,
        app.t("鍵のパスフレーズ(必要な場合)", "Passphrase of the key (if needed)"),
    ))
    .child(muted(app.core(d.feature(Capability::IdentityCreate).note)))
    .end(done(
        app,
        app.t("作成", "Create"),
        || true,
        move || {
            let new = NewIdentity {
                name: given(name).unwrap_or_default(),
                email: given(email),
                passphrase: take(phrase),
            };
            app.run(
                app.t("アカウントを作成中", "Creating the account"),
                move |ctx, reg| async move { ops::create_identity(&ctx, reg, id, new).await },
                move |who| {
                    signed_in(app, d, who);
                    if exports {
                        app.ask(
                            app.t("アカウントの控えを作りますか?", "Save a copy of the account?"),
                            app.t(
                                "秘密鍵を失うと、このアカウントは誰にも復旧できません。",
                                "If the private key is lost, nobody can restore this account.",
                            ),
                            app.t("書き出す", "Export"),
                            move || app.form.set(Some(Form::ExportIdentity(id))),
                        );
                    }
                },
            );
        },
    ))
}

fn import_identity(app: App, id: &'static str) -> Div {
    let d = descriptor(app, id);
    let (file, name, phrase) = (signal(String::new()), signal(String::new()), signal(String::new()));
    sheet(
        app,
        Width::Medium,
        &format!(
            "{} — {}",
            app.core(d.name),
            app.t("アカウントを取り込み", "Import an account")
        ),
    )
    .child(field(file, app.t("書き出したファイル", "Exported file")))
    .child(row().child(chooser(app, false, move |p| {
        if file.is_alive() {
            file.set(p.display().to_string());
        }
    })))
    .child(field(name, app.t("名前(必要な場合)", "Name (if needed)")))
    .child(secret(
        phrase,
        app.t(
            "ファイルのパスフレーズ(必要な場合)",
            "Passphrase of the file (if needed)",
        ),
    ))
    .end(done(
        app,
        app.t("取り込む", "Import"),
        move || filled(file),
        move || {
            let from = path_of(&file.get_untracked());
            let new = NewIdentity {
                name: given(name).unwrap_or_default(),
                email: None,
                passphrase: take(phrase),
            };
            app.run(
                app.t("アカウントを取り込み中", "Importing the account"),
                move |ctx, reg| async move { ops::import_identity(&ctx, reg, id, &from, new).await },
                move |who| {
                    signed_in(app, d, who);
                    if id == "rclone" {
                        app.load_storage();
                    }
                },
            );
        },
    ))
}

/// The explicit yes that an export of a private key needs.
fn understood(app: App, yes: Signal<bool>) -> Div {
    let label = app.t(
        "このファイルを持つ人は誰でも、この秘密鍵を使えることを理解しました",
        "I understand that whoever has this file can use the private key",
    );
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(8.0_f32)
        .child(
            checkbox(yes)
                .flex_none()
                .access(move |a| a.role(Role::Checkbox).label(label).checked(yes.get())),
        )
        .child(div().flex_1().min_w(0.0).child(body(label)))
}

fn export_identity(app: App, id: &'static str) -> Div {
    let d = descriptor(app, id);
    // The settings of rclone are sealed with the passphrase. What others do with one differs.
    let seals = id == "rclone";
    let to = signal(if seals {
        "~/gmulti-rclone-keys.age".to_owned()
    } else {
        format!("~/gmulti-{id}-identity")
    });
    let (phrase, yes) = (signal(String::new()), signal(false));
    let (words, label) = if seals {
        (
            app.t(
                "ストレージの設定と暗号化鍵を1つのファイルに書き出します。パスフレーズで暗号化すると、ファイルだけでは誰も使えません。パスフレーズはファイルとは別に保管してください。",
                "This writes the settings of the storage with the keys to one file. Encrypted with a passphrase, the file alone is of no use to anybody. Keep the passphrase in another place.",
            ),
            app.t("パスフレーズ(10文字以上・推奨)", "Passphrase (10 characters or more, advised)"),
        )
    } else {
        (
            app.t(
                "秘密鍵を読み取れる形でファイルに書き出します。画面には表示しません。書き出し後は、オフラインの媒体など安全な場所へ移してください。",
                "This writes the private key to a file in readable form. It is never shown here. Move the file to a safe place afterwards.",
            ),
            app.t("ファイルのパスフレーズ(必要な場合)", "Passphrase for the file (if needed)"),
        )
    };
    sheet(
        app,
        Width::Medium,
        &format!("{} — {}", app.core(d.name), app.t("控えを書き出し", "Export a copy")),
    )
    .child(muted(words))
    .child(new_path(app, to, app.t("保存先(新しいファイル)", "New file")))
    .child(secret(phrase, label))
    .child(understood(app, yes))
    .end(done(
        app,
        app.t("書き出す", "Export"),
        move || yes.get() && filled(to),
        move || {
            let (to, phrase) = (path_of(&to.get_untracked()), take(phrase));
            app.run(
                    app.t("控えを書き出し中", "Exporting"),
                    move |ctx, reg| async move {
                        accounts::export(&ctx, reg.get(id)?.as_ref(), &to, phrase.as_ref()).await
                    },
                    move |files| {
                        app.say(format!("{} {}", app.t("書き出しました:", "Wrote"), files.join(", ")));
                        if seals {
                            app.load_storage();
                            app.check(id, false);
                        }
                    },
                );
        },
    ))
}

fn export_backup_key(app: App) -> Div {
    let (to, yes) = (signal("~/gmulti-backup-key.txt".to_owned()), signal(false));
    sheet(
        app,
        Width::Medium,
        app.t("バックアップ用の鍵を書き出し", "Export the backup key"),
    )
    .child(muted(app.t(
        "この鍵がないと、暗号化バックアップを復元できません。別の場所に控えを保管してください。",
        "Nobody can read the encrypted backups without this key. Keep a copy in another place.",
    )))
    .child(new_path(app, to, app.t("保存先(新しいファイル)", "New file")))
    .child(understood(app, yes))
    .end(done(
        app,
        app.t("書き出す", "Export"),
        move || yes.get() && filled(to),
        move || {
            let to = path_of(&to.get_untracked());
            let shown = to.display().to_string();
            app.run(
                app.t("鍵を書き出し中", "Exporting the key"),
                move |ctx, _| async move { backup::key_export(&ctx, &to) },
                move |()| {
                    app.say(format!("{} {shown}", app.t("書き出しました:", "Wrote")));
                    app.check_safe();
                },
            );
        },
    ))
}

fn pick<T: Copy + PartialEq + 'static>(value: Signal<T>, all: Vec<(T, &'static str)>) -> Div {
    choice(all, move || value.get(), move |v| value.set(v))
}

fn new_repository(app: App, id: &'static str) -> Div {
    let d = descriptor(app, id);
    let local = repos::current(app);
    let guess = local
        .as_ref()
        .and_then(|p| p.file_name())
        .map(|n| n.to_string_lossy().into_owned());
    let name = signal(guess.unwrap_or_default());
    let visibility = signal(if d.public_only {
        Visibility::Public
    } else {
        Visibility::Private
    });
    let (attach, target) = (signal(false), signal(id.to_owned()));
    let mut f = sheet(
        app,
        Width::Medium,
        &format!("{} — {}", app.core(d.name), app.t("リポジトリを作成", "New repository")),
    )
    .child(field(name, app.t("名前(必要なら 所有者/名前)", "Name, or OWNER/NAME")))
    .child(pick(
        visibility,
        vec![
            (Visibility::Private, app.visibility(Visibility::Private)),
            (Visibility::Public, app.visibility(Visibility::Public)),
        ],
    ))
    .child(show(
        move || visibility.get() == Visibility::Public,
        move || {
            state_line(
                Mood::Note,
                app.t("誰でも読めるようになります", "Everyone can read it"),
                app.t(
                    "一度公開した内容は取り消せない場合があります。",
                    "What was public once may stay public.",
                ),
                None,
            )
        },
    ));
    let feature = d.feature(Capability::RepoCreate);
    if !feature.note.is_empty() {
        f = f.child(muted(app.core(feature.note)));
    }
    if let Some(p) = &local {
        let shown = p.display().to_string();
        f = f
            .child(row().child(filter_chip(
                app.t(
                    "選択中のリポジトリのバックアップ先にする",
                    "Use it as a backup of the chosen repository",
                ),
                attach,
            )))
            .child(muted(shown))
            .child(show(
                move || attach.get(),
                move || field(target, app.t("バックアップ先の名前", "Name of the backup target")),
            ));
    }
    f.end(done(
        app,
        app.t("作成", "Create"),
        move || filled(name),
        move || {
            let (name, visibility) = (given(name).unwrap_or_default(), visibility.get_untracked());
            let to = given(target).unwrap_or_else(|| id.into());
            let local = local.clone().filter(|_| attach.get_untracked()).map(|p| (p, to));
            app.run(
                app.t("リポジトリを作成中", "Creating the repository"),
                move |ctx, reg| async move { ops::create_repository(&ctx, reg, id, name, visibility, local).await },
                move |(info, warnings)| {
                    app.say(format!(
                        "{} {} ({})",
                        app.t("作成しました:", "Created"),
                        info.name,
                        app.visibility(info.visibility)
                    ));
                    app.warn(warnings);
                    app.reload();
                },
            );
        },
    ))
}

fn add_target(app: App, address: String) -> Div {
    // `rclone-bundle://<storage>/<directory>`: the storage is a good name for the target.
    let guess = address.split("://").nth(1).and_then(|r| r.split('/').next());
    let (name, url) = (signal(guess.unwrap_or("").to_owned()), signal(address));
    let visibility = signal(Visibility::Unknown);
    let allow = signal(false);
    sheet(app, Width::Medium, app.t("バックアップ先を追加", "Add a backup target"))
        .child(field(name, app.t("名前(半角英数字)", "Name")))
        .child(field(
            url,
            app.t("既存リポジトリのURL", "URL of an existing repository"),
        ))
        .child(muted(app.t(
            "新しいリポジトリはアカウント画面の各サービスから、クラウドの保存先は「ストレージ」画面から用意できます。",
            "New repositories are created on the page of the service, and cloud storage on the page Storage.",
        )))
        .child(pick(
            visibility,
            vec![
                (Visibility::Unknown, app.t("自動で確認", "Ask the service")),
                (Visibility::Private, app.visibility(Visibility::Private)),
                (Visibility::Public, app.visibility(Visibility::Public)),
            ],
        ))
        .child(row().child(filter_chip(
            app.t(
                "非公開の内容を公開先へ送ることを許可",
                "Allow private contents in a public copy",
            ),
            allow,
        )))
        .end(done(
            app,
            app.t("追加", "Add"),
            move || filled(name) && filled(url),
            move || {
                let new = NewTarget {
                    name: given(name).unwrap_or_default(),
                    url: given(url).unwrap_or_default(),
                    visibility: visibility.get_untracked(),
                    allow_public: allow.get_untracked(),
                    ..Default::default()
                };
                app.on_repo(
                    app.t("バックアップ先を追加中", "Adding the target"),
                    move |ctx, reg, path| async move { ops::add_target(&ctx, reg, &path, new).await },
                    move |warnings| {
                        app.say(app.t(
                            "追加しました。最初の同期を実行してください。",
                            "Added. Synchronise it for the first copy.",
                        ));
                        app.warn(warnings);
                    },
                );
            },
        ))
}

fn allow(app: App, print: String) -> Div {
    let reason = signal(String::new());
    sheet(app, Width::Medium, app.t("誤検出として許可", "Accept as harmless"))
        .child(muted(app.t(
            "本物の資格情報なら許可せず、先に失効させてから履歴から削除してください。許可はこの1か所だけに有効です。",
            "Do not accept a real credential: revoke it, then remove it from the history. This covers only this one place.",
        )))
        .child(field(reason, app.t("機密情報ではない理由", "Why it is no secret")))
        .end(done(app, app.t("許可", "Accept"), move || filled(reason), move || {
            let (print, reason) = (print.clone(), given(reason).unwrap_or_default());
            let gone = print.clone();
            app.on_repo(
                app.t("設定を保存中", "Saving the settings"),
                move |ctx, _, path| async move {
                    let repo = Repo::discover(&ctx, path).await?;
                    scan::allow(&ctx, &repo, &print, &reason, false).await.map(drop)
                },
                move |()| {
                    let old = app.report.get_untracked();
                    if let Some(mut r) = old.map(|r| (*r).clone()) {
                        r.findings.retain(|f| f.fingerprint != gone);
                        r.uninspectable.retain(|f| f.fingerprint != gone);
                        app.report.set(Some(r.into()));
                    }
                },
            );
        }))
}

fn restore_branch(app: App, source: Source) -> Div {
    let branch = signal(String::new());
    sheet(app, Width::Small, app.t("新しいブランチに復元", "Restore as a branch"))
        .child(muted(app.t(
            "現在のブランチは変更しません。空欄なら名前を自動で決めます。",
            "Your branches do not change. Without a name, one is chosen.",
        )))
        .child(field(branch, app.t("ブランチ名", "Name of the branch")))
        .end(done(
            app,
            app.t("復元", "Restore"),
            || true,
            move || {
                let (source, branch) = (source.clone(), given(branch));
                app.on_repo(
                    app.t("復元中", "Restoring"),
                    move |ctx, reg, path| async move { ops::restore_branch(&ctx, reg, &path, source, branch).await },
                    move |r| {
                        app.say(format!(
                            "{} {}",
                            app.t("復元したブランチ:", "Restored to the branch"),
                            r.branch
                        ));
                        app.warn(r.warnings);
                    },
                );
            },
        ))
}

fn restore_all(app: App, source: Source) -> Div {
    let name = repos::current(app)
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
        .unwrap_or_else(|| "repository".into());
    let to = signal(format!("~/{name}-restored"));
    sheet(app, Width::Medium, app.t("全体を復元", "Restore everything"))
        .child(new_path(app, to, app.t("新しいフォルダー", "New directory")))
        .end(done(
            app,
            app.t("復元", "Restore"),
            move || filled(to),
            move || {
                let (source, to) = (source.clone(), path_of(&to.get_untracked()));
                app.on_repo(
                    app.t("復元中", "Restoring"),
                    move |ctx, reg, path| async move { ops::restore_all(&ctx, reg, &path, source, &to).await },
                    move |r| {
                        app.say(format!("{} {}", app.t("復元先:", "Restored to"), r.path));
                        app.warn(r.warnings);
                    },
                );
            },
        ))
}

/// What most people look for stands first.
const COMMON: [&str; 8] = ["drive", "onedrive", "dropbox", "s3", "b2", "webdav", "sftp", "local"];

/// The name of a storage type. Most are names of products, which every language leaves as they are.
fn short(app: App, k: &rclone::StorageKind) -> &str {
    match k.name.as_str() {
        "s3" => app.t("S3互換ストレージ", "S3 compatible storage"),
        "local" => app.t("ローカルディスク", "Local disk"),
        "memory" => app.t("メモリー(試験用)", "Memory, for tests"),
        // Those of some types go on with the names of many services.
        _ => {
            let d = k.description.split(" including ").next().unwrap_or_default();
            d.split(" (").next().unwrap_or(d)
        }
    }
}

/// The storage types that rclone has, without those that only change another storage.
fn choose_kind(app: App) -> Div {
    app.load_kinds();
    let typed = signal(String::new());
    let list = dyn_view(move || {
        let Some(all) = app.kinds.get() else {
            return col().child(indeterminate_linear_progress().w(pct(100.0)));
        };
        let wanted = typed.with(|t| t.trim().to_lowercase());
        let mut some: Vec<_> = all
            .iter()
            .filter(|k| !k.wraps)
            .filter(|k| {
                let words = format!("{} {} {}", k.name, k.description, short(app, k));
                words.to_lowercase().contains(&wanted)
            })
            .collect();
        some.sort_by_key(|k| {
            let common = COMMON.iter().position(|c| *c == k.name).unwrap_or(COMMON.len());
            (common, k.tier.unwrap_or(9), k.description.to_lowercase())
        });
        if some.is_empty() {
            return col().child(muted(app.t("見つかりません", "Nothing was found")));
        }
        let all = some.into_iter().map(|k| {
            let name = k.name.clone();
            let end = k.tier.map(|t| {
                let (word, _, tone) = super::storage::tier(app, t);
                chip(word, tone)
            });
            half().child(entry(
                Entry {
                    symbol: match k.name.as_str() {
                        "local" => icons::HARD_DRIVE,
                        _ if k.browser_login => icons::CLOUD,
                        _ => icons::DNS,
                    },
                    name: short(app, k).to_owned(),
                    detail: k.name.clone(),
                    spoken: short(app, k).to_owned(),
                    end,
                },
                || false,
                move || app.form.set(Some(Form::AddStorage(Some(name.clone())))),
            ))
        });
        pairs(all.collect()).gap(4.0_f32)
    });
    sheet(app, Width::Large, app.t("ストレージを追加", "Add a storage"))
        .tall()
        .top(
            outlined_text_field(
                typed,
                TextFieldStyle::new()
                    .label(app.t("種類を検索", "Search the types"))
                    .leading(sized_icon(icons::SEARCH, 24.0)),
            )
            .w(pct(100.0)),
        )
        .child(list)
        .end(
            row()
                .justify_between()
                .child(super::storage::link(
                    app,
                    app.t("Tierの説明", "About the tiers"),
                    rclone::TIERS,
                ))
                .child(text_button(app.t("キャンセル", "Cancel")).on_click(move |_| app.form.set(None))),
        )
}

/// The name of a field and what it is for. rclone explains its fields only in English, so those
/// that nobody translated here keep its words.
fn field_words(app: App, f: &rclone::Field) -> (String, String) {
    let (ja, en, help) = match f.name.as_str() {
        "host" => ("ホスト名", "Host", "接続先のサーバー名またはIPアドレス"),
        "user" | "username" => ("ユーザー名", "User name", ""),
        "email" => ("メールアドレス", "Mail address", ""),
        "port" => ("ポート番号", "Port", "空欄なら標準の番号"),
        "pass" | "password" => ("パスワード", "Password", ""),
        "2fa" => ("2要素認証のコード", "Two-factor code", "2要素認証を使う場合のみ"),
        "otp_secret_key" => ("2要素認証の秘密鍵", "Secret of the two-factor codes", "使う場合のみ"),
        "provider" => ("サービス", "Service", "利用するサービスを選びます"),
        "client_id" => ("クライアントID", "Client ID", "OAuthクライアントのID"),
        "client_secret" => (
            "クライアントシークレット",
            "Client secret",
            "OAuthクライアントのシークレット",
        ),
        "scope" => ("アクセス範囲", "Scope", "空欄ならすべてのファイル"),
        "service_account_file" => (
            "サービスアカウントのファイル",
            "File of a service account",
            "通常は空欄",
        ),
        "access_key_id" => ("アクセスキーID", "Access key ID", ""),
        "secret_access_key" => ("シークレットアクセスキー", "Secret access key", ""),
        "region" => ("リージョン", "Region", "保存先の地域"),
        "endpoint" => ("エンドポイント", "Endpoint", "サービスの接続先。例: s3.example.com"),
        "location_constraint" => ("リージョンの制約", "Location constraint", "バケットを作成する地域"),
        "acl" => ("アクセス権(ACL)", "Access (ACL)", "空欄なら本人だけが読めます"),
        "server_side_encryption" => (
            "サーバー側の暗号化",
            "Encryption by the server",
            "鍵はサービスが管理します",
        ),
        "sse_kms_key_id" => ("KMSキーのID", "ID of the KMS key", ""),
        "storage_class" => ("ストレージクラス", "Storage class", "保存料金と取り出しの速さの区分"),
        "bucket_object_lock_enabled" => (
            "オブジェクトロック",
            "Object lock",
            "新しいバケットで、変更と削除を禁止できるようにします",
        ),
        "env_auth" => (
            "環境の認証情報を使う",
            "Credentials of the environment",
            "環境変数などにある認証情報を使います",
        ),
        "url" => ("URL", "URL", "例: https://cloud.example.com/remote.php/dav/files/USER/"),
        "vendor" => ("サーバーの種類", "Kind of server", "NextcloudやownCloudなど"),
        "bearer_token" => ("Bearerトークン", "Bearer token", "パスワードの代わりに使う場合のみ"),
        "account" => ("アカウント", "Account", "アカウント名またはキーのID"),
        "key" => ("キー", "Key", "アカウントのキー"),
        "api_key" => ("APIキー", "API key", ""),
        "access_token" => ("アクセストークン", "Access token", ""),
        "hard_delete" => (
            "完全に削除する",
            "Delete for good",
            "削除したファイルの旧版を残しません",
        ),
        "key_file" => ("SSH秘密鍵のファイル", "File with the SSH key", "例: ~/.ssh/id_ed25519"),
        "key_file_pass" => (
            "SSH秘密鍵のパスフレーズ",
            "Passphrase of the SSH key",
            "鍵にある場合のみ",
        ),
        "key_pem" => (
            "SSH秘密鍵の内容(PEM)",
            "SSH key (PEM)",
            "ファイルの代わりに使う場合のみ",
        ),
        "pubkey" => ("SSH証明書の内容", "SSH certificate", "証明書で認証する場合のみ"),
        "pubkey_file" => (
            "SSH証明書のファイル",
            "File with the SSH certificate",
            "証明書で認証する場合のみ",
        ),
        "key_use_agent" => (
            "SSHエージェントを使う",
            "Use the SSH agent",
            "指定した鍵ファイルの鍵をエージェントから使います",
        ),
        "use_insecure_cipher" => (
            "古い暗号方式を許可",
            "Allow weak ciphers",
            "安全ではないため推奨しません",
        ),
        "disable_hashcheck" => ("ハッシュの確認を無効にする", "No checks of hashes", "通常は空欄"),
        "ssh" => ("外部のsshコマンド", "External ssh command", "通常は空欄"),
        "tls" => ("FTPS(Implicit)を使う", "Implicit FTPS", ""),
        "explicit_tls" => ("FTPS(Explicit)を使う", "Explicit FTPS", ""),
        "domain" => ("ドメイン", "Domain", "空欄ならWORKGROUP"),
        "spn" => ("サービスプリンシパル名", "Service principal name", "通常は空欄"),
        "use_kerberos" => ("Kerberos認証を使う", "Use Kerberos", ""),
        "tenant" => ("テナント", "Tenant", "組織のアカウントを使う場合のみ"),
        _ => {
            let first = f.help.lines().next().unwrap_or("").to_owned();
            return (f.name.clone(), first);
        }
    };
    if app.japanese() {
        return (ja.into(), help.into());
    }
    (en.into(), f.help.lines().next().unwrap_or("").to_owned())
}

/// What few people need of the fields that rclone counts as the usual ones.
const SELDOM: [&str; 22] = [
    "2fa",
    "acl",
    "bearer_token",
    "bucket_object_lock_enabled",
    "disable_hashcheck",
    "env_auth",
    "explicit_tls",
    "hard_delete",
    "key_pem",
    "key_use_agent",
    "location_constraint",
    "otp_secret_key",
    "pubkey",
    "pubkey_file",
    "server_side_encryption",
    "spn",
    "sse_kms_key_id",
    "ssh",
    "storage_class",
    "tls",
    "use_insecure_cipher",
    "use_kerberos",
];

/// A field whose usual values can be chosen, while others can still be typed.
fn suggested(value: Value, label: &str, choices: &[rclone::Choice], about: String) -> Div {
    let open = signal(false);
    let anchor = node_ref();
    let items = choices
        .iter()
        .map(|c| {
            let v = c.value.clone();
            let shown = if c.value.is_empty() { "—" } else { &c.value };
            let first = c.help.lines().next().unwrap_or("").to_owned();
            menu_item(shown).supporting(first).on_click(move || {
                value.set(v.clone());
                open.set(false);
            })
        })
        .collect();
    let arrow = labelled_icon(icons::ARROW_DROP_DOWN, label, move || open.update(|o| *o = !*o));
    let style = TextFieldStyle::new()
        .label(label)
        .supporting(move || about.clone())
        .trailing(arrow);
    div()
        .w(pct(100.0))
        .node_ref(anchor)
        .child(outlined_text_field(value, style).w(pct(100.0)))
        .child(styled_menu(
            move || open.get(),
            move || open.set(false),
            vec![items],
            MenuStyle::new().anchor(anchor).match_anchor_width(),
        ))
}

fn labelled_icon(symbol: &'static icons::Symbol, name: &str, f: impl Fn() + 'static) -> Div {
    let label = name.to_owned();
    icon_button(symbol)
        .on_click(move |_| f())
        .access(move |a| a.role(Role::Button).label(label.clone()))
}

fn add_storage(app: App, kind: &str) -> Div {
    let all = app.kinds.get_untracked().unwrap_or_default();
    let Some(k) = all.iter().find(|k| k.name == kind).cloned() else {
        return choose_kind(app);
    };
    let name = signal(k.name.clone());
    let shared = signal(false);
    let (more, drive) = (signal(false), k.name == "drive");
    let values: Vec<(rclone::Field, Value)> = k.fields.iter().map(|f| (f.clone(), signal(String::new()))).collect();
    let service = values.iter().find(|(f, _)| f.name == "provider").map(|(_, v)| *v);
    let now = move || service.map(|s| s.get()).unwrap_or_default();
    let input = move |f: &rclone::Field, v: Value| {
        let (f, shown) = (f.clone(), f.clone());
        show(
            move || f.applies(&now()),
            move || {
                let (label, about) = field_words(app, &shown);
                let must = shown.required || shown.name == "provider";
                let label = if must { format!("{label} *") } else { label };
                if shown.secret {
                    let about = TextStyle::BODY_SMALL
                        .apply(div().px(16.0_f32).child(text(about)))
                        .dyn_style(|s| s.text_color(color_scheme().on_surface_variant));
                    return half().gap(4.0_f32).child(secret(v, label)).child(about);
                }
                let usual: Vec<_> = shown.choices.iter().filter(|c| !c.value.is_empty()).cloned().collect();
                if usual.is_empty() {
                    let style = TextFieldStyle::new().label(label).supporting(move || about.clone());
                    return half().child(outlined_text_field(v, style).w(pct(100.0)));
                }
                half().child(suggested(v, &label, &usual, about))
            },
        )
    };
    // A login with the browser asks for nothing else, but for the ID of one's own at Google.
    let first = |f: &rclone::Field| {
        f.required
            || f.name == "provider"
            || (!f.advanced && !SELDOM.contains(&f.name.as_str()))
                && (!k.browser_login || drive && f.name.starts_with("client_"))
    };
    let (main, rest): (Vec<_>, Vec<_>) = values.iter().cloned().partition(|(f, _)| first(f));
    let width = if drive || main.len() > 2 {
        Width::Large
    } else {
        Width::Medium
    };
    let mut d = sheet(app, width, short(app, &k)).child(
        outlined_text_field(
            name,
            TextFieldStyle::new()
                .label(app.t("このストレージの名前", "Name of this storage"))
                .supporting(move || {
                    app.t("半角英数字、ハイフン、ドット", "Letters, digits, hyphens and dots")
                        .into()
                }),
        )
        .w(pct(100.0)),
    );
    if let Some(t) = k.tier {
        let (word, about, tone) = super::storage::tier(app, t);
        d = d.child(row().child(chip(word, tone)).child(muted(about)));
    }
    if drive {
        d = d.child(drive_guide(app));
    }
    d = d.child(pairs(main.iter().map(|(f, v)| input(f, *v)).collect()));
    if drive {
        d = d.child(tick(
            shared,
            app.t(
                "共有のクライアントIDを使う(廃止が告知されているため非推奨)",
                "Use the shared client ID (not advised: it is being retired)",
            ),
        ));
    }
    if k.browser_login {
        d = d.child(muted(app.t(
            "「追加」を押すと、rcloneがログイン用のページをブラウザーで開きます。ログイン情報はrcloneの設定に保存されます。",
            "After \"Add\" rclone opens the page for the login in the browser. The login is kept in the settings of rclone.",
        )));
    }
    if !rest.is_empty() {
        let label = app.t("詳細項目を表示・非表示", "Show or hide more fields");
        d = d
            .child(row().child(text_button(label).on_click(move |_| more.update(|m| *m = !*m))))
            .child(show(
                move || more.get(),
                move || {
                    col()
                        .gap(16.0_f32)
                        .child(muted(app.t(
                            "通常は空欄のままで使えます。英語の説明はrcloneの原文です。",
                            "Most fields can stay empty. The explanations are those of rclone.",
                        )))
                        .child(pairs(rest.iter().map(|(f, v)| input(f, *v)).collect()))
                },
            ));
    }
    let (needed, kind) = (values.clone(), k.name.clone());
    let ready = move || {
        let here = now();
        let full = |n: &str| needed.iter().any(|(f, v)| f.name == n && filled(*v));
        filled(name)
            && service.is_none_or(filled)
            && (!drive || shared.get() || full("client_id") && full("client_secret"))
            && needed
                .iter()
                .all(|(f, v)| !f.required || !f.default.is_empty() || !f.applies(&here) || filled(*v))
    };
    d.end(done(app, app.t("追加", "Add"), ready, move || {
        let here = service.map(|s| s.get_untracked()).unwrap_or_default();
        let fields = values
            .iter()
            .filter(|(f, _)| f.applies(&here))
            .filter_map(|(f, v)| Some((f.name.clone(), take(*v)?)))
            .collect();
        app.add_storage(rclone::NewStorage {
            name: given(name).unwrap_or_default(),
            kind: kind.clone(),
            fields,
            shared_client: shared.get_untracked(),
        });
    }))
}

/// What rclone's documentation asks for, in short. Everything at Google is done by the user.
fn drive_guide(app: App) -> Div {
    let steps = [
        app.t(
            "Google Cloudのコンソールでプロジェクトを選び、Google Drive APIを有効にする",
            "Choose a project in the console of Google Cloud and enable the Google Drive API",
        ),
        app.t(
            "OAuth同意画面を「外部」で設定し、自分をテストユーザーに追加する",
            "Set up the OAuth consent screen as External and add yourself as a test user",
        ),
        app.t(
            "種類「デスクトップアプリ」のOAuthクライアントを作成する",
            "Create an OAuth client of the type Desktop app",
        ),
        app.t(
            "表示されたIDとシークレットを下に入力する",
            "Enter the ID and the secret below",
        ),
        app.t(
            "アプリを「公開」にする(テストのままだと、ログインは7日で切れます)",
            "Publish the app, because a login of an app in testing ends after 7 days",
        ),
    ];
    card()
        .child(title(app.t("自分のクライアントIDが必要です", "You need a client ID of your own")))
        .child(muted(app.t(
            "rcloneは、全利用者共有のIDの廃止を告知しています。Google側の設定はご自身で行ってください。GitMultiは何も作成・変更しません。",
            "rclone is retiring the ID that all its users share. Make your own at Google; GitMulti creates and changes nothing there.",
        )))
        .children(
            steps
                .iter()
                .enumerate()
                .map(|(i, s)| body(format!("{}. {s}", i + 1)))
                .collect::<Vec<_>>(),
        )
        .child(
            row()
                .child(super::storage::link(
                    app,
                    app.t("rcloneの手順を開く", "Open the guide of rclone"),
                    rclone::DRIVE_GUIDE,
                ))
                .child(super::storage::link(
                    app,
                    app.t("Google Cloudを開く", "Open Google Cloud"),
                    rclone::DRIVE_CONSOLE,
                )),
        )
}

/// What rclone asks in the middle of it, such as which drive of an account is meant.
fn answer(app: App) -> Div {
    let Some((setup, q)) = app.setup.get_untracked() else {
        return div();
    };
    let value = signal(q.default.clone());
    let mut d = sheet(
        app,
        Width::Medium,
        &format!(
            "{} — {}",
            setup.name(),
            app.t("rcloneからの質問", "rclone has a question")
        ),
    );
    if let Some(e) = &q.error {
        d = d.child(state_line(
            Mood::Bad,
            app.t("入力を確認してください", "Please check the input"),
            e.clone(),
            None,
        ));
    }
    d = d.child(body(q.help.clone()));
    d = if q.secret {
        d.child(secret(value, app.t("回答", "Answer")))
    } else if q.choices.is_empty() {
        d.child(field(value, app.t("回答", "Answer")))
    } else {
        d.child(col().gap(4.0_f32).children(q.choices.iter().map(|c| {
            let (mine, set) = (c.value.clone(), c.value.clone());
            entry(
                Entry {
                    symbol: icons::DNS,
                    name: if c.help.is_empty() {
                        c.value.clone()
                    } else {
                        c.help.clone()
                    },
                    detail: if c.help.is_empty() {
                        String::new()
                    } else {
                        c.value.clone()
                    },
                    spoken: c.value.clone(),
                    end: None,
                },
                move || value.with(|v| *v == mine),
                move || value.set(set.clone()),
            )
        })))
    };
    d.end(done(
        app,
        app.t("次へ", "Next"),
        || true,
        move || app.answer_storage(take(value).unwrap_or_else(|| Secret::new(String::new()))),
    ))
}

fn encrypt(app: App, on: String) -> Div {
    let local = app.storage.with_untracked(|s| {
        let Some(Ok(all)) = s else { return false };
        all.iter().any(|x| x.name == on && x.kind == "local")
    });
    let name = signal(format!("{on}-crypt"));
    let path = signal(if local {
        let home = std::env::home_dir().unwrap_or_default();
        home.join("gitmulti-backups").display().to_string()
    } else {
        "gitmulti".to_owned()
    });
    let (own, phrase) = (signal(false), signal(String::new()));
    let folder = if local {
        col()
            .child(field(
                path,
                app.t("保存するフォルダー(絶対パス)", "Directory (complete path)"),
            ))
            .child(row().child(chooser(app, true, move |p| {
                if path.is_alive() {
                    path.set(p.display().to_string());
                }
            })))
    } else {
        field(path, app.t("保存先のフォルダー名", "Directory in the storage"))
    };
    sheet(app, Width::Medium, app.t("暗号化リモートを作成", "Make an encrypted remote"))
        .child(muted(app.t(
            "ファイルは送信前にこのコンピューターで暗号化されます。ストレージの運営者は内容もファイル名も読めません。",
            "Files are encrypted on this computer before they are sent. Whoever runs the storage can read neither contents nor names.",
        )))
        .child(body(format!("{} {on}", app.t("保存先:", "On top of:"))))
        .child(field(name, app.t("暗号化リモートの名前", "Name of the encrypted remote")))
        .child(folder)
        .child(tick(
            own,
            app.t(
                "パスワードを自分で決める(通常は自動生成を推奨)",
                "Choose the password myself (a random one is better)",
            ),
        ))
        .child(show(
            move || own.get(),
            move || secret(phrase, app.t("暗号化パスワード", "Password for the encryption")),
        ))
        .end(done(
            app,
            app.t("作成", "Create"),
            move || filled(name) && filled(path) && (!own.get() || filled(phrase)),
            move || {
                let new = rclone::NewCrypt {
                    name: given(name).unwrap_or_default(),
                    on: on.clone(),
                    path: given(path).unwrap_or_default(),
                    password: take(phrase).filter(|_| own.get_untracked()),
                };
                let made = new.name.clone();
                app.run(
                    app.t("暗号化リモートを作成中", "Making the encrypted remote"),
                    move |ctx, _| async move { rclone::encrypt(&ctx, &new).await },
                    move |()| {
                        app.load_storage();
                        app.check("rclone", false);
                        app.go(crate::app::Place::Remote(made));
                        app.ask(
                            app.t("暗号化鍵の控えを作りますか?", "Save a copy of the keys?"),
                            app.t(
                                "鍵はこのコンピューターにしかありません。失うと、このリモートのバックアップは誰にも復元できません。",
                                "The keys exist only on this computer. If they are lost, nobody can restore the backups of this remote.",
                            ),
                            app.t("書き出す", "Export"),
                            move || app.form.set(Some(Form::ExportIdentity("rclone"))),
                        );
                    },
                );
            },
        ))
}

fn remove_storage(app: App, plan: rclone::Removal) -> Div {
    let typed = signal(String::new());
    let name = plan.name.clone();
    let text = match (plan.loses_keys, plan.keys_saved) {
        (true, false) => app.t(
            "暗号化鍵の控えがありません。削除すると、このリモートに保存したバックアップは誰にも復元できなくなります。",
            "There is no copy of its keys. Without them nobody can restore what is stored there.",
        ),
        (true, true) => app.t(
            "暗号化鍵をこのコンピューターから削除します。復元には、書き出した控えが必要になります。",
            "This deletes its keys from this computer. A restore then needs the exported copy.",
        ),
        _ => app.t(
            "このコンピューターの設定とログインを削除します。",
            "This deletes the settings and the login on this computer.",
        ),
    };
    let careful = plan.loses_keys;
    let mut d = sheet(
        app,
        Width::Small,
        app.t(
            "ストレージの設定を削除しますか?",
            "Remove the settings of this storage?",
        ),
    )
    .child(state_line(
        if careful { Mood::Bad } else { Mood::Note },
        plan.name.clone(),
        text,
        None,
    ))
    .child(muted(app.t(
        "ストレージに保存したファイルは削除されません。",
        "The stored files are not deleted.",
    )));
    if careful {
        d = d.child(field(
            typed,
            app.t("確認のため、名前を入力してください", "Type the name to confirm"),
        ));
    }
    let expected = name.clone();
    d.end(done(
        app,
        app.t("削除", "Remove"),
        move || !careful || typed.with(|t| t.trim() == expected),
        move || {
            let (name, shown) = (name.clone(), name.clone());
            app.run(
                app.t("設定を削除中", "Removing the settings"),
                move |ctx, _| async move { rclone::remove(&ctx, &name).await },
                move |()| {
                    app.say(format!(
                        "{shown}: {}",
                        app.t("設定を削除しました", "the settings are removed")
                    ));
                    app.load_storage();
                    app.check("rclone", false);
                    app.go(crate::app::Place::Storage);
                },
            );
        },
    ))
}
