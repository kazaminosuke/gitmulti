//! Questions that need typed answers. A secret stays in its field only until the form ends.

use super::kit::*;
use super::repos;
use super::sheet;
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
use std::path::PathBuf;

pub fn host(app: App) -> impl IntoView {
    dialog(
        move || app.form.with(Option::is_some),
        move || app.form.set(None),
        move || match app.form.get_untracked() {
            None => div(),
            Some(f) => div().max_h(680.0).overflow_y_scroll().child(form(app, f)),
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
        Form::AddTarget => add_target(app),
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
fn secret(value: Value, label: &'static str) -> Div {
    let focused = signal(false);
    let input = TextStyle::BODY_LARGE
        .apply(text_input())
        .purpose(ImePurpose::Password)
        .value(value)
        .access(move |a| {
            a.label(label)
                .value_text(value.with(|v| if v.is_empty() { "" } else { "•••" }))
        })
        .on_focus_change(move |on| focused.set(on))
        .w(pct(100.0))
        .py(14.0_f32)
        .bg(Color::TRANSPARENT)
        .dyn_style(|s| {
            let c = color_scheme();
            s.text_color(c.on_surface).caret_color(c.primary)
        });
    let name = TextStyle::BODY_SMALL
        .apply(text(label))
        .dyn_style(|s| s.text_color(color_scheme().on_surface_variant));
    let frame = div().px(16.0_f32).rounded(4.0_f32).child(input).dyn_style(move |s| {
        let c = color_scheme();
        let (width, color) = if focused.get() {
            (2.0_f32, c.primary)
        } else {
            (1.0, c.outline)
        };
        s.border(width).border_color(color)
    });
    col().gap(4.0_f32).child(name).child(frame)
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
    let mut f = sheet(&format!("{} — {}", d.name, app.t("ログイン", "Login")));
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
    f.child(done(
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
    let mut news = who.map(|who| format!("{}: {who}", d.name)).unwrap_or_default();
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

fn unlock(app: App, id: &'static str) -> Div {
    let d = descriptor(app, id);
    let phrase = signal(String::new());
    sheet(app.t("鍵のロックを解除", "Unlock the key"))
        .child(muted(app.t(
            "パスフレーズは公式クライアントへ渡すだけで、保存しません。鍵はSSHエージェントが動いている間だけ使えます。",
            "The passphrase only goes to the official program. The key stays open as long as the SSH agent runs.",
        )))
        .child(secret(phrase, app.t("パスフレーズ", "Passphrase")))
        .child(done(
            app,
            app.t("解除", "Unlock"),
            move || filled(phrase),
            move || {
                let Some(phrase) = take(phrase) else { return };
                app.run(
                    app.t("鍵のロックを解除中", "Unlocking the key"),
                    move |ctx, reg| async move { ops::unlock(&ctx, reg, id, phrase).await },
                    move |who| signed_in(app, d, who),
                );
            },
        ))
}

fn new_identity(app: App, id: &'static str) -> Div {
    let d = descriptor(app, id);
    let (name, email, phrase) = (signal(String::new()), signal(String::new()), signal(String::new()));
    let exports = d.feature(Capability::IdentityExport).implementation == Implementation::Implemented;
    sheet(&format!("{} — {}", d.name, app.t("アカウントを作成", "New account")))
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
        .child(done(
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
    sheet(&format!(
        "{} — {}",
        d.name,
        app.t("アカウントを取り込み", "Import an account")
    ))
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
    .child(done(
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
                move |who| signed_in(app, d, who),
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
    let to = signal(format!("~/gmulti-{id}-identity"));
    let (phrase, yes) = (signal(String::new()), signal(false));
    sheet(&format!("{} — {}", d.name, app.t("アカウントを書き出し", "Export the account")))
        .child(muted(app.t(
            "秘密鍵を読み取れる形でファイルに書き出します。画面には表示しません。書き出し後は、オフラインの媒体など安全な場所へ移してください。",
            "This writes the private key to a file in readable form. It is never shown here. Move the file to a safe place afterwards.",
        )))
        .child(new_path(app, to, app.t("保存先(新しいファイル)", "New file")))
        .child(secret(phrase, app.t("ファイルのパスフレーズ(必要な場合)", "Passphrase for the file (if needed)")))
        .child(understood(app, yes))
        .child(done(app, app.t("書き出す", "Export"), move || yes.get() && filled(to), move || {
            let (to, phrase) = (path_of(&to.get_untracked()), take(phrase));
            app.run(
                app.t("アカウントを書き出し中", "Exporting the account"),
                move |ctx, reg| async move {
                    accounts::export(&ctx, reg.get(id)?.as_ref(), &to, phrase.as_ref()).await
                },
                move |files| app.say(format!("{} {}", app.t("書き出しました:", "Wrote"), files.join(", "))),
            );
        }))
}

fn export_backup_key(app: App) -> Div {
    let (to, yes) = (signal("~/gmulti-backup-key.txt".to_owned()), signal(false));
    sheet(app.t("バックアップ用の鍵を書き出し", "Export the backup key"))
        .child(muted(app.t(
            "この鍵がないと、暗号化バックアップを復元できません。別の場所に控えを保管してください。",
            "Nobody can read the encrypted backups without this key. Keep a copy in another place.",
        )))
        .child(new_path(app, to, app.t("保存先(新しいファイル)", "New file")))
        .child(understood(app, yes))
        .child(done(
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

/// A choice between a few values, as buttons that stay pressed.
fn choice<T: Copy + PartialEq + 'static>(value: Signal<T>, all: Vec<(T, &'static str)>) -> Div {
    row().children(all.into_iter().map(|(v, label)| {
        filter_chip(
            label,
            Binding::new(
                move || value.get() == v,
                move |on| {
                    if on {
                        value.set(v)
                    }
                },
            ),
        )
    }))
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
    let mut f = sheet(&format!("{} — {}", d.name, app.t("リポジトリを作成", "New repository")))
        .child(field(name, app.t("名前(必要なら 所有者/名前)", "Name, or OWNER/NAME")))
        .child(choice(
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
            .child(filter_chip(
                app.t(
                    "選択中のリポジトリのバックアップ先にする",
                    "Use it as a backup of the chosen repository",
                ),
                attach,
            ))
            .child(muted(shown))
            .child(show(
                move || attach.get(),
                move || field(target, app.t("バックアップ先の名前", "Name of the backup target")),
            ));
    }
    f.child(done(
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

fn add_target(app: App) -> Div {
    let (name, url) = (signal(String::new()), signal(String::new()));
    let visibility = signal(Visibility::Unknown);
    let allow = signal(false);
    sheet(app.t("バックアップ先を追加", "Add a backup target"))
        .child(field(name, app.t("名前(半角英数字)", "Name")))
        .child(field(
            url,
            app.t("既存リポジトリのURL", "URL of an existing repository"),
        ))
        .child(muted(app.t(
            "新しいリポジトリは、アカウント画面の各サービスから作成できます。",
            "New repositories are created on the page of the service.",
        )))
        .child(choice(
            visibility,
            vec![
                (Visibility::Unknown, app.t("自動で確認", "Ask the service")),
                (Visibility::Private, app.visibility(Visibility::Private)),
                (Visibility::Public, app.visibility(Visibility::Public)),
            ],
        ))
        .child(filter_chip(
            app.t(
                "非公開の内容を公開先へ送ることを許可",
                "Allow private contents in a public copy",
            ),
            allow,
        ))
        .child(done(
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
    sheet(app.t("誤検出として許可", "Accept as harmless"))
        .child(muted(app.t(
            "本物の資格情報なら許可せず、先に失効させてから履歴から削除してください。許可はこの1か所だけに有効です。",
            "Do not accept a real credential: revoke it, then remove it from the history. This covers only this one place.",
        )))
        .child(field(reason, app.t("機密情報ではない理由", "Why it is no secret")))
        .child(done(app, app.t("許可", "Accept"), move || filled(reason), move || {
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
    sheet(app.t("新しいブランチに復元", "Restore as a branch"))
        .child(muted(app.t(
            "現在のブランチは変更しません。空欄なら名前を自動で決めます。",
            "Your branches do not change. Without a name, one is chosen.",
        )))
        .child(field(branch, app.t("ブランチ名", "Name of the branch")))
        .child(done(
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
    sheet(app.t("全体を復元", "Restore everything"))
        .child(new_path(app, to, app.t("新しいフォルダー", "New directory")))
        .child(done(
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
