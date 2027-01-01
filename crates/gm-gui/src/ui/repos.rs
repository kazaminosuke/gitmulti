//! Repositories, their backup targets, the copies, the scan for secrets and the history.

use super::kit::*;
use crate::app::{App, Form, Place};
use crate::ops::{self, RepoData, Source};
use crate::words::{size, time};
use anti_webui::core::prelude::*;
use anti_webui_md3e::components::*;
use anti_webui_md3e::icons;
use gm_core::config::BackupTarget;
use gm_core::copies::{CopyState, Replication};
use gm_core::git::Repo;
use gm_core::journal::{Operation, Status};
use gm_core::sync::{Comparison, TargetStatus};
use gm_core::{scan as core_scan, targets};
use std::path::PathBuf;
use std::rc::Rc;

pub fn name_of(path: &std::path::Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

fn add_button(app: App, style: ButtonStyle) -> Div {
    act(
        app.t("リポジトリを追加", "Add a repository"),
        style.icon(icons::ADD),
        move || app.form.set(Some(Form::AddRepository)),
    )
}

pub fn list(app: App) -> Div {
    let known = dyn_view(move || {
        let all = app.known.get();
        if all.is_empty() {
            return empty(
                icons::FOLDER,
                app.t("リポジトリはまだありません", "There are no repositories yet"),
                app.t(
                    "`gmulti` で使ったリポジトリは、ここに自動で並びます。フォルダーをウィンドウにドロップしても追加できます。",
                    "Repositories that `gmulti` has used appear here by themselves. You can also drop a directory on the window.",
                ),
                Some(add_button(app, ButtonStyle::filled())),
            );
        }
        col().gap(2.0_f32).children(all.iter().map(|k| {
            let (path, name) = (k.path.clone(), name_of(&k.path));
            let gone = !path.exists();
            let chosen = path.clone();
            entry(
                Entry {
                    symbol: if gone { icons::FOLDER_OFF } else { icons::FOLDER },
                    detail: home_path(&path),
                    spoken: format!("{}: {name}", app.t("開く", "Open")),
                    name,
                    end: gone.then(|| mark(Mood::Bad)),
                },
                move || app.prefs.with(|p| p.current.as_ref() == Some(&chosen)),
                move || {
                    app.open(path.clone());
                    // The chosen tab stays while one goes through the list.
                    if app.place.with_untracked(|p| p.list().is_none()) {
                        app.go(Place::Backups);
                    }
                },
            )
        }))
    });
    pane(
        Head::new(app.t("リポジトリ", "Repositories")).actions(vec![icon_act(
            icons::ADD,
            app.t("リポジトリを追加", "Add a repository"),
            move || app.form.set(Some(Form::AddRepository)),
        )]),
        known,
    )
}

/// `~/` is shorter and as clear.
pub fn home_path(path: &std::path::Path) -> String {
    match std::env::home_dir().and_then(|h| path.strip_prefix(h).ok().map(ToOwned::to_owned)) {
        Some(rest) => format!("~/{}", rest.display()),
        None => path.display().to_string(),
    }
}

pub fn nothing(app: App) -> Div {
    page(
        Head::default(),
        None,
        empty(
            icons::FOLDER_OPEN,
            app.t("リポジトリが選ばれていません", "No repository is chosen"),
            app.t(
                "一覧から選ぶか、新しく追加してください。",
                "Choose one from the list, or add one.",
            ),
            Some(add_button(app, ButtonStyle::tonal())),
        ),
    )
}

const TABS: [Place; 4] = [Place::Backups, Place::Restore, Place::Scan, Place::History];

/// Everything about the chosen repository.
pub fn one(app: App, place: Place) -> Div {
    let Some(path) = app.prefs.with_untracked(|p| p.current.clone()) else {
        return nothing(app);
    };
    let at = TABS.iter().position(|t| *t == place).unwrap_or(0);
    let labels = vec![
        tab(app.t("バックアップ", "Backups")),
        tab(app.t("復元", "Restore")),
        tab(app.t("機密検査", "Secrets")),
        tab(app.t("履歴", "History")),
    ];
    let bar = tabs(
        labels,
        Binding::new(move || at, move |i: usize| app.go(TABS[i.min(3)].clone())),
    );
    let (actions, content) = match place {
        Place::Restore => restore(app),
        Place::Scan => scan(app),
        Place::History => history(app),
        _ => backups(app),
    };
    let to_forget = path.clone();
    let mut all = vec![];
    all.extend(actions);
    all.push(icon_act(
        icons::PLAYLIST_REMOVE,
        app.t("一覧から外す", "Remove from the list"),
        move || {
            let path = to_forget.clone();
            app.ask(
                app.t("一覧から外しますか?", "Remove from the list?"),
                app.t(
                    "ファイル、バックアップ、設定はそのまま残ります。",
                    "The files, the backups and the settings stay.",
                ),
                app.t("外す", "Remove"),
                move || app.forget(&path),
            );
        },
    ));
    page(
        Head::new(&name_of(&path))
            .subtitle(home_path(&path))
            .back(super::back(app))
            .actions(all),
        Some(bar),
        content,
    )
}

type Part = (Vec<Div>, View);

/// What is known about the chosen repository, or the reason why there is nothing to show.
fn about_repo(app: App, content: impl Fn(Rc<RepoData>) -> Div + 'static) -> View {
    dyn_view(move || {
        if let Some(d) = app.repo.get() {
            return content(d);
        }
        if let Some(e) = app.repo_error.get() {
            let hint = e.hint.as_deref().map(|h| app.core(h));
            return card().child(state_line(Mood::Bad, app.error(e.code), app.core(&e.message), hint));
        }
        col().child(indeterminate_linear_progress().w(pct(100.0)))
    })
}

fn backups(app: App) -> Part {
    let some = move || {
        app.repo
            .with(|r| r.as_ref().is_some_and(|r| !r.config.backups.is_empty()))
    };
    let off = move || !some() || app.jobs.with(|j| !j.is_empty());
    let button = |label: &str, style: ButtonStyle, f: fn(App)| {
        labelled(label, style.disabled_when(off)).on_click(move |_| f(app))
    };
    let actions = vec![
        button(app.t("比較", "Compare"), ButtonStyle::outlined(), |a| {
            a.compare(vec![], false)
        }),
        button(
            app.t("失敗分を再試行", "Retry failed"),
            ButtonStyle::outlined(),
            |a| a.synchronise(vec![], true),
        ),
        button(
            app.t("すべて同期", "Synchronise all"),
            ButtonStyle::filled().icon(icons::SYNC),
            |a| a.synchronise(vec![], false),
        ),
    ];
    let view = about_repo(app, move |d| {
        let live = app.live.get();
        let add = act(
            app.t("バックアップ先を追加", "Add a backup target"),
            ButtonStyle::tonal().icon(icons::ADD),
            move || app.form.set(Some(Form::AddTarget(String::new()))),
        );
        let first = primary(app, &d);
        if d.config.backups.is_empty() {
            return col().gap(16.0_f32).child(first).child(empty(
                icons::CLOUD_OFF,
                app.t("バックアップ先がありません", "There is no backup target"),
                app.t(
                    "バックアップ先を追加すると、`gmulti push` のたびに同期します。",
                    "With a target, every `gmulti push` also updates the copy.",
                ),
                Some(add),
            ));
        }
        // What needs a look comes first, and the columns get the cards in turn.
        let trouble = |b: &BackupTarget| {
            let bad = d.states.get(&b.name).is_some_and(|s| s.status == TargetStatus::Failed);
            !(bad && b.enabled)
        };
        let mut targets: Vec<&BackupTarget> = d.config.backups.iter().collect();
        targets.sort_by_key(|b| trouble(b));
        let (mut left, mut right) = (vec![], vec![]);
        for (i, b) in targets.into_iter().enumerate() {
            let side = if i % 2 == 0 { &mut left } else { &mut right };
            side.push(target(app, &d, b, live.get(&b.name)));
        }
        col()
            .gap(16.0_f32)
            .child(first)
            .child(columns(left, right))
            .child(row().child(add))
    });
    (actions, view)
}

fn primary(app: App, d: &RepoData) -> Div {
    let current = d.config.primary.clone();
    let lines = d.remotes.iter().map(|(name, url)| {
        let (chosen, to_set) = (*name == current, name.clone());
        let mut line = row().justify_between().child(
            col()
                .gap(2.0_f32)
                .flex_1()
                .child(title(name.clone()))
                .child(muted(url.clone())),
        );
        if chosen {
            line = line.child(chip(app.t("プライマリ", "Primary"), Mood::Good));
        } else {
            line = line.child(act(
                app.t("プライマリにする", "Make primary"),
                ButtonStyle::outlined(),
                move || {
                    let name = to_set.clone();
                    app.ask(
                        app.t("プライマリを変更しますか?", "Change the primary?"),
                        app.t(
                            "以後の同期では、このリモートの内容をすべてのバックアップ先へ送ります。",
                            "From now on, every backup target gets the contents of this remote.",
                        ),
                        app.t("変更", "Change"),
                        move || {
                            let name = name.clone();
                            app.on_repo(
                                app.t("設定を保存中", "Saving the settings"),
                                move |ctx, _, path| async move {
                                    let repo = Repo::discover(&ctx, path).await?;
                                    targets::set_primary(&ctx, &repo, &name).await
                                },
                                |()| {},
                            );
                        },
                    );
                },
            ));
        }
        line
    });
    let content = if d.remotes.is_empty() {
        col().child(muted(app.t(
            "リモートがありません。`gmulti remote add origin <URL>` で追加してください。",
            "There is no remote. Add one with `gmulti remote add origin <URL>`.",
        )))
    } else {
        col().children(lines)
    };
    section(app.t("プライマリ", "Primary repository"), vec![], content)
}

fn copy_tone(s: CopyState) -> Mood {
    match s {
        CopyState::Sent | CopyState::Confirmed => Mood::Good,
        CopyState::Failed => Mood::Bad,
        CopyState::LocalOnly | CopyState::Waiting => Mood::Note,
        CopyState::Unknown => Mood::Quiet,
    }
}

fn target(app: App, d: &RepoData, b: &BackupTarget, live: Option<&Comparison>) -> Div {
    let state = d.states.get(&b.name);
    let status = state.map_or(TargetStatus::Never, |s| s.status);
    let tone = match status {
        TargetStatus::Synced | TargetStatus::UpToDate => Mood::Good,
        TargetStatus::Failed | TargetStatus::Running => Mood::Bad,
        _ => Mood::Note,
    };
    let mut chips = row().child(chip(app.target_status(status), tone));
    if let Some(c) = live {
        let tone = match c.live {
            "in_sync" => Mood::Good,
            "unreachable" => Mood::Bad,
            _ => Mood::Note,
        };
        chips = chips.child(chip(format!("{} {}", app.t("現在:", "Now:"), app.live(c.live)), tone));
    }
    // A fresh answer replaces the one of the last synchronisation.
    let copy: Option<&Replication> = live
        .and_then(|c| c.replication.as_ref())
        .or(state.and_then(|s| s.replication.as_ref()));
    if let Some(c) = copy {
        chips = chips.child(chip(app.copy_state(c.state), copy_tone(c.state)));
        if c.may_vanish {
            chips = chips.child(chip(app.t("長期保存は保証されない", "May disappear later"), Mood::Note));
        }
    }
    if !b.enabled {
        chips = chips.child(chip(app.t("停止中", "Switched off"), Mood::Quiet));
    }

    let mut facts = col().gap(4.0_f32);
    if let Some(s) = state {
        let last = s.last_success.as_deref().map_or("—".into(), time);
        facts = facts.child(muted(format!("{} {last}", app.t("最後の成功:", "Last success:"))));
        if let Some(t) = &s.last_confirmed {
            facts = facts.child(muted(format!(
                "{} {}",
                app.t("外部から読み戻した日時:", "Last read back from outside:"),
                time(t)
            )));
        }
    }
    if let Some(c) = copy {
        facts = facts.child(muted(app.core(&c.detail)));
    }
    let failed = matches!(status, TargetStatus::Failed | TargetStatus::Running);
    if let Some(e) = state.and_then(|s| s.error.as_ref()).filter(|_| failed) {
        let part = |k: &str| e[k].as_str().map(|t| app.core(t)).unwrap_or_default();
        facts = facts.child(state_line(
            Mood::Bad,
            app.t("失敗の理由", "Why it failed"),
            [part("message"), part("cause")].join("\n").trim().to_owned(),
            e["hint"].as_str().map(|h| app.core(h)),
        ));
    }
    if let Some(e) = live.and_then(|c| c.error.as_ref()) {
        facts = facts.child(state_line(
            Mood::Bad,
            app.error(e.code),
            app.core(&e.message),
            e.hint.as_deref().map(|h| app.core(h)),
        ));
    }
    if let Some(extra) = live.map(|c| c.extra_refs.len()).filter(|n| *n > 0) {
        facts = facts.child(muted(format!(
            "{} {extra}",
            app.t(
                "バックアップ先だけに残る参照(保護のため削除しません):",
                "Refs that only the backup still has (kept on purpose):"
            )
        )));
    }

    let name = Rc::new(b.name.clone());
    let one = {
        let name = name.clone();
        move || vec![(*name).clone()]
    };
    let (sync, confirm) = (one.clone(), one);
    let busy = move || app.jobs.with(|j| !j.is_empty());
    let (enabled, follows) = (b.enabled, b.after_push.unwrap_or(true));
    let buttons = row()
        .child(
            labelled(
                if failed {
                    app.t("再試行", "Try again")
                } else {
                    app.t("同期", "Synchronise")
                },
                ButtonStyle::tonal().disabled_when(busy),
            )
            .on_click(move |_| app.synchronise(sync(), false)),
        )
        .child(
            labelled(
                app.t("外部の複製を確認", "Verify the copy"),
                ButtonStyle::outlined().disabled_when(busy),
            )
            .on_click(move |_| app.compare(confirm(), true)),
        )
        .child(icon_act(
            icons::DELETE,
            app.t("設定から外す", "Remove from the settings"),
            {
                let name = name.clone();
                move || {
                    let name = name.clone();
                    app.ask(
                        app.t("バックアップ先を外しますか?", "Remove this backup target?"),
                        format!(
                            "{}: {}",
                            name,
                            app.t(
                                "今後は同期しません。サービス上のリポジトリは削除されません。",
                                "It will not be updated any more. The repository at the service stays."
                            )
                        ),
                        app.t("外す", "Remove"),
                        move || {
                            edit(app, &name, |ctx, repo, name| async move {
                                targets::remove(&ctx, &repo, &name, false).await
                            })
                        },
                    );
                }
            },
        ));
    let setting = |label: &'static str, on: bool, change: fn(&mut BackupTarget, bool)| {
        let name = name.clone();
        let flip = Binding::new(
            move || on,
            move |to| {
                edit(app, &name, move |ctx, repo, name| async move {
                    targets::edit(&ctx, &repo, &name, false, |b| change(b, to)).await
                })
            },
        );
        let spoken = format!("{}: {label}", b.name);
        row()
            .child(switch(flip).access(move |a| a.role(Role::Switch).label(spoken.clone()).checked(on)))
            .child(body(label))
    };
    card()
        .child(
            row()
                .justify_between()
                .child(title(format!("{} · {}", b.name, b.provider)))
                .child(chips),
        )
        .child(muted(gm_core::redact::redact(&b.url)))
        .child(facts)
        .child(
            row()
                .gap(24.0_f32)
                .child(setting(app.t("同期する", "In use"), enabled, |b, on| {
                    b.enabled = on
                }))
                .child(setting(
                    app.t("プッシュのたびに同期", "Follow every push"),
                    follows,
                    |b, on| b.after_push = Some(on),
                )),
        )
        .child(buttons)
}

fn edit<F>(app: App, name: &str, f: impl FnOnce(gm_core::Ctx, Repo, String) -> F + Send + 'static)
where
    F: Future<Output = gm_core::Result<()>>,
{
    let name = name.to_owned();
    app.on_repo(
        app.t("設定を保存中", "Saving the settings"),
        move |ctx, _, path| async move {
            let repo = Repo::discover(&ctx, path).await?;
            f(ctx, repo, name).await
        },
        |()| {},
    );
}

/// The two ways to use a source.
fn restore_buttons(app: App, source: Source, whole: bool) -> Div {
    let all = source.clone();
    let mut d = row().child(act(
        app.t("新しいブランチに復元", "Restore as a branch"),
        ButtonStyle::tonal(),
        move || app.form.set(Some(Form::RestoreBranch(source.clone()))),
    ));
    if whole {
        d = d.child(act(
            app.t("別のフォルダーに全体を復元", "Restore everything elsewhere"),
            ButtonStyle::outlined(),
            move || app.form.set(Some(Form::RestoreAll(all.clone()))),
        ));
    }
    d
}

fn restore(app: App) -> Part {
    let view = about_repo(app, move |d| {
        let versions = app.versions.get();
        let mut remote = col().gap(16.0_f32);
        if d.config.backups.is_empty() {
            remote = remote.child(muted(app.t("バックアップ先がありません", "There is no backup target")));
        }
        for b in &d.config.backups {
            let mut one = col()
                .gap(8.0_f32)
                .child(title(format!("{} · {}", b.name, b.provider)))
                .child(restore_buttons(app, Source::Target(b.name.clone(), None), true));
            if b.url.starts_with(gm_core::bundle_remote::SCHEME) {
                let name = b.name.clone();
                one = one.child(row().child(act(
                    app.t("保存済みの版を表示", "Show the stored versions"),
                    ButtonStyle::outlined(),
                    move || {
                        let (name, key) = (name.clone(), name.clone());
                        app.on_repo(
                            app.t("版の一覧を取得中", "Loading the versions"),
                            move |ctx, reg, path| async move { ops::versions(&ctx, reg, &path, &name).await },
                            move |list| {
                                app.versions.update(|v| {
                                    v.insert(key, list);
                                });
                            },
                        );
                    },
                )));
                let list = versions.get(&b.name).cloned().unwrap_or_default();
                one = one.children(list.into_iter().map(|e| {
                    let source = Source::Target(b.name.clone(), Some(e.file.clone()));
                    row()
                        .justify_between()
                        .child(muted(format!("{} · {}", time(&e.created_at), size(e.size))))
                        .child(act(
                            app.t("この版を復元", "Restore this version"),
                            ButtonStyle::outlined(),
                            move || app.form.set(Some(Form::RestoreAll(source.clone()))),
                        ))
                }));
            }
            remote = remote.child(one);
        }

        let ready = d.can_back_up;
        let create = labelled(
            app.t("今すぐ作成", "Create now"),
            ButtonStyle::tonal().icon(icons::BACKUP).disabled_when(move || !ready),
        )
        .on_click(move |_| {
            app.on_repo(
                app.t("暗号化バックアップを作成中", "Writing an encrypted backup"),
                |ctx, _, path| async move { ops::back_up(&ctx, &path).await },
                move |m| app.say(format!("{} {}", app.t("作成しました:", "Created:"), m.id)),
            );
        });
        let mut local = col().gap(16.0_f32);
        if !ready {
            local = local.child(muted(app.t(
                "作成するには、設定画面でバックアップ用の鍵を用意してください。",
                "Set up the backup key in the settings first.",
            )));
        } else if d.backups.is_empty() {
            local = local.child(muted(app.t("まだありません", "There is none yet")));
        }
        local = local.children(d.backups.iter().map(|m| {
            let id = m.id.clone();
            let mut chips = row().child(if m.verified == "decrypted" {
                chip(app.t("復号を確認済み", "Decrypted and checked"), Mood::Good)
            } else {
                chip(app.t("書き込み済み", "Written"), Mood::Note)
            });
            if m.sensitive {
                chips = chips.child(chip(
                    app.t("機密履歴を含む・外部送信禁止", "Holds purged history, never upload"),
                    Mood::Bad,
                ));
            }
            col()
                .gap(8.0_f32)
                .child(
                    row()
                        .justify_between()
                        .child(title(format!("{} · {}", time(&m.created_at), size(m.size))))
                        .child(chips),
                )
                .child(muted(m.reason.clone()))
                .child(restore_buttons(app, Source::Backup(m.id.clone()), true).child(act(
                    app.t("復元できるか検証", "Test the restore"),
                    ButtonStyle::outlined(),
                    move || {
                        let id = id.clone();
                        app.on_repo(
                            app.t("バックアップを検証中", "Testing the backup"),
                            move |ctx, _, path| async move {
                                let repo = Repo::discover(&ctx, path).await?;
                                let m = gm_core::backup::get(&ctx, &repo, &id)?;
                                gm_core::backup::verify(&ctx, &m, None).await
                            },
                            move |()| app.say(app.t("このバックアップは復元できます", "This backup can be restored")),
                        );
                    },
                )))
        }));
        col()
            .gap(16.0_f32)
            .child(muted(app.t(
                "復元は新しいブランチか新しいフォルダーに行います。現在のブランチは変更しません。",
                "A restore makes a new branch or a new directory. Your branches do not change.",
            )))
            .child(section(
                app.t("バックアップ先から", "From a backup target"),
                vec![],
                remote,
            ))
            .child(section(
                app.t(
                    "このコンピューターの暗号化バックアップ",
                    "Encrypted backups on this computer",
                ),
                vec![create],
                local,
            ))
    });
    (vec![], view)
}

fn scan(app: App) -> Part {
    let actions = vec![
        labelled(
            app.t("検査を実行", "Run the scan"),
            ButtonStyle::filled()
                .icon(icons::SEARCH)
                .disabled_when(move || app.repo.with(Option::is_none)),
        )
        .on_click(move |_| {
            app.on_repo(
                app.t("機密情報を検査中", "Looking for secrets"),
                |ctx, _, path| async move { ops::scan(&ctx, &path).await },
                move |r| app.report.set(Some(Rc::new(r))),
            );
        }),
    ];
    let view = about_repo(app, move |d| {
        let mut all = col().gap(16.0_f32).child(muted(app.t(
            "送信前の検査は、プッシュと同期のたびに自動で行われます。ここでは全ブランチとタグの履歴を検査できます。",
            "Every push and synchronisation is scanned anyway. This looks at the history of all branches and tags.",
        )));
        if let Some(r) = app.report.get() {
            let clean = r.findings.is_empty() && r.uninspectable.is_empty();
            let sum = if app.japanese() {
                format!(
                    "{}個のオブジェクトを {} で検査: 検出 {}件、検査不能 {}件",
                    r.objects + r.objects_cached,
                    r.engine,
                    r.findings.len(),
                    r.uninspectable.len()
                )
            } else {
                format!(
                    "{} objects with {}: {} finding(s), {} not inspected",
                    r.objects + r.objects_cached,
                    r.engine,
                    r.findings.len(),
                    r.uninspectable.len()
                )
            };
            let found = r
                .findings
                .iter()
                .map(|f| {
                    (
                        f.path.clone(),
                        format!("{} · {}:{}", f.rules.join(", "), f.object_type, f.line),
                        &f.fingerprint,
                    )
                })
                .chain(
                    r.uninspectable
                        .iter()
                        .map(|u| (u.path.clone(), u.details.join("; "), &u.fingerprint)),
                );
            let mut list = col().gap(16.0_f32);
            // A window that draws thousands of lines helps nobody.
            for (path, detail, print) in found.take(200) {
                let print = print.clone();
                list = list.child(
                    row()
                        .justify_between()
                        .child(state_line(Mood::Bad, path, detail, None).flex_1())
                        .child(act(
                            app.t("誤検出として許可", "Accept as harmless"),
                            ButtonStyle::outlined(),
                            move || app.form.set(Some(Form::Allow(print.clone()))),
                        )),
                );
            }
            let more = (r.findings.len() + r.uninspectable.len()).saturating_sub(200);
            if more > 0 {
                list = list.child(muted(format!("+ {more}")));
            }
            list = list.children(r.warnings.iter().map(|w| muted(app.core(w))));
            let word = if clean {
                chip(app.t("検出なし", "Nothing found"), Mood::Good)
            } else {
                chip(app.t("確認が必要", "Needs a look"), Mood::Bad)
            };
            all = all.child(section(
                app.t("検査結果", "Result"),
                vec![word],
                col().gap(16.0_f32).child(body(sum)).child(list),
            ));
        }
        let allowed = if d.allowed.is_empty() {
            col().child(muted(app.t("許可した項目はありません", "Nothing was accepted")))
        } else {
            col().gap(16.0_f32).children(d.allowed.iter().map(|a| {
                let print = a.fingerprint.clone();
                row()
                    .justify_between()
                    .child(
                        state_line(
                            Mood::Note,
                            format!("{} · {}", a.path, a.rules.join(", ")),
                            format!("{} ({})", a.reason, time(&a.added_at)),
                            None,
                        )
                        .flex_1(),
                    )
                    .child(act(
                        app.t("許可を取り消す", "Withdraw"),
                        ButtonStyle::outlined(),
                        move || {
                            let print = print.clone();
                            app.on_repo(
                                app.t("設定を保存中", "Saving the settings"),
                                move |ctx, _, path| async move {
                                    let repo = Repo::discover(&ctx, path).await?;
                                    core_scan::set_allowed(&repo, &print, None).map(drop)
                                },
                                |()| {},
                            );
                        },
                    ))
            }))
        };
        all.child(section(app.t("許可した項目", "Accepted findings"), vec![], allowed))
    });
    (actions, view)
}

fn operation(app: App, o: &Operation) -> Div {
    let tone = match o.status {
        Status::Succeeded => Mood::Good,
        Status::Failed => Mood::Bad,
        _ => Mood::Note,
    };
    let mut d = card().child(
        row()
            .justify_between()
            .child(title(format!("{} · {} → {}", time(&o.started_at), o.kind, o.target)))
            .child(chip(app.operation(o.status), tone)),
    );
    let short = |x: &Option<String>| x.as_deref().map_or("—", |x| &x[..x.len().min(10)]).to_owned();
    d = d.children(o.changes.iter().take(12).map(|c| {
        let text = format!("{}  {} → {}", c.name, short(&c.old), short(&c.new));
        let mut line = row().child(muted(text));
        if c.destructive {
            line = line.child(chip(app.t("履歴の置き換え", "Replaced history"), Mood::Note));
        }
        line
    }));
    if o.changes.len() > 12 {
        d = d.child(muted(format!("+ {}", o.changes.len() - 12)));
    }
    if let Some(e) = o.error.as_ref().and_then(|e| e["message"].as_str()) {
        d = d.child(state_line(
            Mood::Bad,
            app.t("失敗の理由", "Why it failed"),
            app.core(e),
            None,
        ));
    }
    if let Some(n) = &o.note {
        d = d.child(muted(app.core(n)));
    }
    if !o.rescues.is_empty() {
        d = d
            .child(chip(
                format!("{} {}", app.t("保護された履歴:", "Protected commits:"), o.rescues.len()),
                Mood::Good,
            ))
            .children(o.rescues.iter().map(|r| {
                let place = r
                    .remote_ref
                    .as_ref()
                    .or(r.local_ref.as_ref())
                    .cloned()
                    .unwrap_or_default();
                muted(format!(
                    "{} = {} ({place})",
                    r.original,
                    &r.commit[..r.commit.len().min(10)]
                ))
            }))
            .child(restore_buttons(
                app,
                Source::Operation(o.id.clone()),
                o.backup.is_some(),
            ));
    }
    d
}

fn history(app: App) -> Part {
    let only_protected = signal(false);
    let shown = signal(30usize);
    let view = about_repo(app, move |d| {
        let mut all = col().gap(16.0_f32);
        if d.purged {
            all = all.child(state_line(
                Mood::Note,
                app.t("削除済みの機密履歴を遮断中", "Purged history is blocked"),
                app.t(
                    "意図的に消した履歴は、どのリモートにも再送されません。`gmulti history purged` で確認できます。",
                    "Commits that were purged on purpose are never sent again. `gmulti history purged` lists them.",
                ),
                None,
            ));
        }
        let wanted = only_protected.get();
        let list: Vec<&Operation> = d
            .operations
            .iter()
            .filter(|o| !wanted || !o.rescues.is_empty())
            .collect();
        let n = shown.get();
        all = all.child(row().child(filter_chip(
            app.t("保護された履歴がある操作のみ", "Only with protected commits"),
            only_protected,
        )));
        if list.is_empty() {
            all = all.child(empty(
                icons::MANAGE_HISTORY,
                app.t("操作の記録はありません", "There are no records"),
                app.t(
                    "プッシュや同期を行うと、変更内容と保護された履歴がここに残ります。",
                    "Pushes and synchronisations leave their changes and protected commits here.",
                ),
                None,
            ));
        }
        let more = list.len() > n;
        all = all.children(list.into_iter().take(n).map(|o| operation(app, o)));
        if more {
            all = all.child(row().child(act(
                app.t("さらに表示", "Show more"),
                ButtonStyle::outlined(),
                move || shown.update(|n| *n += 30),
            )));
        }
        all
    });
    (vec![], view)
}

/// For the form of a new repository: the chosen one, if any.
pub fn current(app: App) -> Option<PathBuf> {
    app.repo.with_untracked(|r| r.as_ref().map(|r| r.path.clone()))
}
