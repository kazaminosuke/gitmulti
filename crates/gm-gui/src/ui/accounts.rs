//! Which services can be used, and everything about the accounts there.

use super::kit::*;
use crate::app::{App, Form, Place, Row};
use crate::desktop;
use crate::ops;
use crate::words::size;
use anti_webui::core::prelude::*;
use anti_webui_md3e::components::*;
use anti_webui_md3e::icons;
use gm_core::accounts;
use gm_core::provider::*;
use gm_core::setup::ToolState;
use std::sync::Arc;

fn implemented(d: &Descriptor, c: Capability) -> bool {
    d.feature(c).implementation == Implementation::Implemented
}

fn provider(app: App, id: &str) -> Arc<dyn Provider> {
    // Every id comes from the registry itself.
    app.backend.registry.get(id).expect("a known provider")
}

/// The state in one word.
fn summary(app: App, r: &Row) -> (String, Mood) {
    let Some(a) = &r.account else {
        return match &r.error {
            Some(e) => (app.error(e.code).into(), Mood::Bad),
            None => (app.t("確認中", "Checking").into(), Mood::Quiet),
        };
    };
    let s = &a.setup;
    let missing = s.tools.iter().find(|t| !t.installed);
    let (text, tone) = if !s.enabled {
        (app.t("無効", "Switched off"), Mood::Quiet)
    } else if missing.is_some() {
        (app.t("公式クライアントが必要", "Program missing"), Mood::Bad)
    } else if s.authenticated == Some(false) {
        (app.t("ログインが必要", "Login needed"), Mood::Note)
    } else if s.reachable == Some(false) {
        (app.t("接続できない", "No connection"), Mood::Bad)
    } else if s.ready {
        (app.t("利用可能", "Ready"), Mood::Good)
    } else {
        (app.t("対応が必要", "Needs attention"), Mood::Note)
    };
    (text.into(), tone)
}

/// What a person calls this account. "default" is only the name of a place in the credential store.
fn label(i: &Identity) -> String {
    i.label
        .clone()
        .filter(|l| l != "default")
        .unwrap_or_else(|| i.id.clone())
}

fn account_name(a: &ops::Account) -> Option<String> {
    let known = a.identities.iter().find(|i| i.active).or(a.identities.first());
    a.login.as_ref().and_then(|l| l.account.clone()).or(known.map(label))
}

/// A public key is longer than a line of the list. Its page shows all of it.
fn shortened(name: &str) -> String {
    let all: Vec<char> = name.chars().collect();
    if all.len() <= 28 {
        return name.to_owned();
    }
    all[..14].iter().chain(&['…']).chain(&all[all.len() - 8..]).collect()
}

fn symbol(k: Kind) -> &'static icons::Symbol {
    match k {
        Kind::Hosted => icons::CLOUD,
        Kind::Decentralized => icons::HUB,
        Kind::Helper => icons::TERMINAL,
        Kind::Storage => icons::DATABASE,
    }
}

pub fn list(app: App) -> Div {
    let all: Vec<_> = app.backend.registry.0.iter().map(|p| p.descriptor()).collect();
    let lines = dyn_view(move || {
        let rows = app.rows.get();
        // What is in use comes first, so that it is not lost between the others.
        let (mut used, mut others): (Vec<&Descriptor>, Vec<_>) = all
            .iter()
            .copied()
            .partition(|d| rows[d.id].account.as_ref().is_some_and(|a| a.setup.enabled));
        let mut d = col().gap(2.0_f32);
        for (name, part) in [
            (app.t("利用中", "In use"), &mut used),
            (app.t("その他のサービス", "Other services"), &mut others),
        ] {
            part.sort_by_key(|d| d.name.to_lowercase());
            if !part.is_empty() {
                d = d
                    .child(group(name))
                    .children(part.iter().map(|d| line(app, d, &rows[d.id])).collect::<Vec<_>>());
            }
        }
        d
    });
    let head = Head::new(app.t("アカウント", "Accounts")).actions(vec![icon_act(
        icons::REFRESH,
        app.t("すべて再確認", "Check all again"),
        move || {
            app.check_all();
            app.check_safe();
        },
    )]);
    let mut content = col().gap(8.0_f32);
    if !super::two_panes(app) {
        content = content.child(super::system::first_steps(app));
    }
    pane(head, content.child(lines))
}

fn line(app: App, d: &'static Descriptor, r: &Row) -> Div {
    let (state, tone) = summary(app, r);
    let who = r.account.as_ref().and_then(account_name).map(|w| shortened(&w));
    let end = if r.busy {
        div().child(indeterminate_circular_progress().w(20.0).h(20.0))
    } else if tone == Mood::Quiet {
        div()
    } else {
        mark(tone)
    };
    let detail = match (&who, tone) {
        (Some(who), Mood::Good) => who.clone(),
        (_, Mood::Quiet) => app.kind(d.kind).to_owned(),
        _ => state.clone(),
    };
    entry(
        Entry {
            symbol: symbol(d.kind),
            name: app.core(d.name),
            detail,
            spoken: format!("{}: {state}", app.core(d.name)),
            end: Some(end),
        },
        move || app.place.with(|p| *p == Place::Account(d.id)),
        move || app.go(Place::Account(d.id)),
    )
}

/// Beside the list as long as no service is chosen.
pub fn nothing(app: App) -> Div {
    page(
        Head::new(app.t("ようこそ", "Welcome")),
        None,
        col().gap(16.0_f32).child(super::system::first_steps(app)).child(empty(
            icons::ACCOUNT_CIRCLE,
            app.t("サービスを選んでください", "Choose a service"),
            app.t(
                "ログイン、公式クライアント、アカウントの鍵を管理できます。",
                "Its page has the login, the official programs and the keys.",
            ),
            None,
        )),
    )
}

pub fn one(app: App, id: &'static str) -> Div {
    let p = provider(app, id);
    let d = p.descriptor();
    let page_of = d.homepage;
    let mut actions = vec![act(
        app.t("接続を確認", "Check now"),
        ButtonStyle::tonal().icon(icons::REFRESH),
        move || app.check(id, true),
    )];
    if page_of.starts_with("https://") {
        actions.push(icon_act(
            icons::OPEN_IN_BROWSER,
            app.t("サービスのページを開く", "Open the website"),
            move || {
                app.start(
                    None,
                    crate::backend::Stop::Drop,
                    move |_, _| desktop::browse(page_of),
                    move |r| {
                        if let Err(e) = r {
                            app.failed(e);
                        }
                    },
                )
            },
        ));
    }
    let subtitle = match d.maturity {
        Maturity::Stable => app.kind(d.kind).to_owned(),
        Maturity::Experimental => format!("{} · {}", app.kind(d.kind), app.t("実験的", "experimental")),
    };
    let content = dyn_view(move || {
        let r = app.rows.with(|r| r[id].clone());
        let p = provider(app, id);
        let mut left = vec![state(app, p.as_ref(), &r), login(app, p.as_ref(), &r)];
        if p.has_node() {
            left.push(node(app, d, app.nodes.with(|n| n.get(id).cloned())));
        }
        if implemented(d, Capability::IdentityCreate) || implemented(d, Capability::IdentityImport) {
            left.push(identities(app, d));
        }
        let mut right = vec![];
        if d.kind == Kind::Storage {
            right.push(storage_link(app));
        }
        if !d.tools.is_empty() {
            right.push(programs(app, d, &r));
        }
        if implemented(d, Capability::RepoList) || implemented(d, Capability::RepoCreate) {
            right.push(repositories(app, d, &r));
        }
        right.push(about(app, d));
        columns(left, right)
    });
    page(
        Head::new(&app.core(d.name))
            .subtitle(subtitle)
            .back(super::back(app))
            .actions(actions),
        None,
        content,
    )
}

fn storage_link(app: App) -> Div {
    section(
        app.t("ストレージ", "Storage"),
        vec![act(
            app.t("ストレージを開く", "Open the storage"),
            ButtonStyle::tonal().icon(icons::DATABASE),
            move || app.go(Place::Storage),
        )],
        muted(app.t(
            "クラウドストレージの追加、ログイン、暗号化は「ストレージ」画面で行います。",
            "Cloud storage is added, connected and encrypted on the page Storage.",
        )),
    )
}

/// The program that connects this computer to a network.
fn node(app: App, d: &'static Descriptor, state: Option<NodeState>) -> Div {
    let id = d.id;
    let busy = move || app.jobs.with(|j| !j.is_empty());
    let Some(s) = state else {
        return section(
            app.t("ノード", "Node"),
            vec![],
            muted(app.t(
                "公式クライアントを導入すると、ここで状態を確認できます",
                "Its state is shown here when the official program is installed",
            )),
        );
    };
    let (word, tone) = if s.running {
        (app.t("起動中", "Running"), Mood::Good)
    } else {
        (app.t("停止中", "Stopped"), Mood::Note)
    };
    let detail = match (s.running, app.japanese()) {
        (true, _) if s.connections == 0 => app
            .t(
                "まだ他のノードに接続していません。",
                "It is not connected to other nodes yet.",
            )
            .into(),
        (true, true) => format!("他の{}台のノードに接続しています。", s.connections),
        (true, false) => format!("Connected to {} other node(s).", s.connections),
        (false, _) => app
            .t(
                "停止している間は、変更が他のノードに届きません。",
                "While it is stopped, other nodes get none of your changes.",
            )
            .into(),
    };
    let mut content = col().child(muted(detail));
    if let Some(name) = &s.id {
        content = content.child(copyable(app, name.clone()));
    }
    let needs = s.needs_passphrase;
    let button = if s.running {
        labelled(
            app.t("停止", "Stop the node"),
            ButtonStyle::outlined().icon(icons::STOP).disabled_when(busy),
        )
        .on_click(move |_| app.stop_node(id))
    } else {
        labelled(
            app.t("起動", "Start the node"),
            ButtonStyle::filled().icon(icons::PLAY_ARROW).disabled_when(busy),
        )
        .on_click(move |_| {
            if needs {
                app.form.set(Some(Form::StartNode(id)));
            } else {
                app.start_node(id, None);
            }
        })
    };
    section(
        app.t("ノード", "Node"),
        vec![chip(word, tone)],
        content.child(row().child(button).child(act(
            app.t("状態を更新", "Look again"),
            ButtonStyle::text(),
            move || app.check_node(id),
        ))),
    )
}

fn state(app: App, p: &dyn Provider, r: &Row) -> Div {
    let d = p.descriptor();
    let id = d.id;
    let on = app.is_enabled(id);
    let toggle = Binding::new(
        move || app.is_enabled(id),
        move |on| {
            let remarks = if on { accounts::remarks(d) } else { vec![] };
            if remarks.is_empty() {
                enable(app, d, on);
            } else {
                app.ask(
                    app.t("このプロバイダーを有効にしますか?", "Switch this provider on?"),
                    remarks.iter().map(|r| app.core(r)).collect::<Vec<_>>().join("\n"),
                    app.t("有効にする", "Switch on"),
                    move || enable(app, d, true),
                );
            }
        },
    );
    let name = app.t("このプロバイダーを利用する", "Use this provider");
    let mut lines = col();
    if let Some(e) = &r.error {
        lines = lines.child(state_line(
            Mood::Bad,
            app.error(e.code),
            app.core(&e.message),
            e.hint.as_deref().map(|h| app.core(h)),
        ));
    }
    if let Some(a) = &r.account {
        // What is fine with the official programs stands in their own section.
        let tools = &a.setup.tools;
        let shown =
            |s: &&Step| s.name != "enabled" && (s.status != StepStatus::Ok || !tools.iter().any(|t| t.name == s.name));
        lines = lines.children(a.setup.steps.iter().filter(shown).map(|s| {
            let tone = match s.status {
                StepStatus::Ok => Mood::Good,
                StepStatus::Note => Mood::Note,
                StepStatus::Todo => Mood::Bad,
            };
            let solve = (s.status != StepStatus::Ok)
                .then(|| solution(app, p, &s.name))
                .flatten();
            let fix = s.fix.as_deref().filter(|_| solve.is_none()).map(|f| app.core(f));
            solved_line(tone, app.step(&s.name), app.core(&s.detail), fix, solve)
        }));
        if let Some(login) = &a.login {
            let who = match login.managed_by.as_str() {
                "gm" => app
                    .t("OSの資格情報ストア", "the credential store of the system")
                    .to_owned(),
                "environment" => app.t("環境変数", "an environment variable").to_owned(),
                tool => tool.to_owned(),
            };
            let title = app.t("資格情報の保管場所", "Credential kept by");
            lines = lines.child(state_line(Mood::Good, title, who, None));
        }
        if a.setup.steps.len() < 2 && !on {
            lines = lines.child(muted(
                app.t("有効にすると、詳しい状態を確認します", "Switch it on to see more"),
            ));
        }
    }
    if r.busy {
        lines = lines.child(indeterminate_linear_progress().w(pct(100.0)));
    }
    let (word, tone) = summary(app, r);
    section(
        app.t("状態", "State"),
        vec![chip(word, tone)],
        col()
            .child(
                row()
                    .justify_between()
                    .child(body(name))
                    .child(switch(toggle).access(move |a| a.role(Role::Switch).label(name).checked(on))),
            )
            .child(divider())
            .child(lines),
    )
}

/// The button that does what a step asks for, if this window can.
fn solution(app: App, p: &dyn Provider, step: &str) -> Option<Div> {
    let d = p.descriptor();
    let id = d.id;
    let form = |label: &str, f: Form| Some(act(label, ButtonStyle::tonal(), move || app.form.set(Some(f.clone()))));
    match step {
        "key" if p.unlocks() => form(app.t("鍵のロックを解除", "Unlock the key"), Form::Unlock(id)),
        "account" if implemented(d, Capability::Login) => form(app.t("ログイン", "Log in"), Form::Token(id)),
        "crypt remote" | "key copy" | "storage login" | "client ID" => Some(act(
            app.t("ストレージを開く", "Open the storage"),
            ButtonStyle::tonal(),
            move || app.go(Place::Storage),
        )),
        _ => None,
    }
}

fn enable(app: App, d: &'static Descriptor, on: bool) {
    app.run(
        app.t("設定を保存中", "Saving the settings"),
        move |ctx, _| async move { accounts::switch(&ctx, d, on) },
        move |_| app.check(d.id, false),
    );
}

/// What to say about the version of an official program.
fn version(app: App, t: &ToolState) -> (String, Mood) {
    let Some(v) = &t.version else {
        return if t.installed {
            (
                app.t("導入済み(版は不明)", "Installed, version unknown").into(),
                Mood::Good,
            )
        } else {
            (app.t("未導入", "Not installed").into(), Mood::Bad)
        };
    };
    let older = |than: Option<&str>| than.is_some_and(|m| gm_core::setup::older(v, m));
    if older(t.minimum) {
        (format!("{v} — {}", app.t("更新が必要", "too old")), Mood::Bad)
    } else if older(t.tested) {
        (
            format!("{v} — {}", app.t("更新を推奨", "an update is advised")),
            Mood::Note,
        )
    } else {
        (v.clone(), Mood::Good)
    }
}

fn programs(app: App, d: &'static Descriptor, r: &Row) -> Div {
    let tools = r.account.as_ref().map(|a| a.setup.tools.clone()).unwrap_or_default();
    let lines = tools.iter().map(|t| {
        let (word, tone) = version(app, t);
        let mut known = vec![];
        if let Some(m) = t.minimum {
            known.push(format!("{} {m}", app.t("必要な版:", "needs")));
        }
        if let Some(m) = t.tested {
            known.push(format!("{} {m}", app.t("動作を確認した版:", "tested with")));
        }
        let mut one = col()
            .gap(6.0_f32)
            .child(row().child(title(t.name)).child(chip(word, tone)))
            .child(muted(known.join(" / ")));
        if tone != Mood::Good {
            // `pacman -S x, or https://…`: only the command is worth copying.
            let command = t
                .install
                .split(", or ")
                .next()
                .filter(|c| c.contains(" -") || c.starts_with("cargo "));
            one = one.child(muted(app.core(t.install)));
            if let Some(c) = command {
                one = one.child(copyable(app, c));
            }
        }
        one
    });
    let hint = app.t(
        "導入と更新は公式の手順で行います。終わったら再確認してください。",
        "Install and update them as their makers say, then check again.",
    );
    let id = d.id;
    section(
        app.t("公式クライアント", "Official programs"),
        vec![act(
            app.t("再確認", "Check again"),
            ButtonStyle::outlined(),
            move || app.check(id, false),
        )],
        col().gap(16.0_f32).child(muted(hint)).children(lines),
    )
}

fn login(app: App, p: &dyn Provider, r: &Row) -> Div {
    let d = p.descriptor();
    let id = d.id;
    let known = r.account.as_ref().and_then(|a| a.setup.authenticated);
    let mut buttons = vec![];
    // Without the official program there is nobody to log in with, and its section says how to get it.
    let absent = d.token.is_none()
        && r.account
            .as_ref()
            .is_some_and(|a| a.setup.tools.iter().any(|t| !t.installed));
    // The state has the button that unlocks a key, next to the line that says it is locked.
    if implemented(d, Capability::Login) && !p.unlocks() && !absent {
        let label = match (d.token.is_some(), known) {
            (_, Some(true)) => app.t("別のアカウントでログイン", "Log in again"),
            (true, _) => app.t("トークンでログイン", "Log in with a token"),
            (false, _) => app.t("公式クライアントでログイン", "Log in with the official program"),
        };
        buttons.push(act(label, ButtonStyle::filled().icon(icons::LOGIN), move || {
            app.form.set(Some(Form::Token(id)));
        }));
    }
    if implemented(d, Capability::Logout) && known != Some(false) && !absent {
        buttons.push(act(
            app.t("ログアウト", "Log out"),
            ButtonStyle::outlined().icon(icons::LOGOUT),
            move || {
                app.ask(
                    app.t("ログアウトしますか?", "Log out?"),
                    app.t(
                        "このコンピューターのログインを終了します。アカウントとリポジトリは残ります。",
                        "This ends the login on this computer. The account and its repositories stay.",
                    ),
                    app.t("ログアウト", "Log out"),
                    move || {
                        app.run(
                            app.t("ログアウト中", "Logging out"),
                            move |ctx, reg| async move { ops::logout(&ctx, reg, id).await },
                            move |detail| {
                                app.say(detail.unwrap_or_else(|| app.t("ログアウトしました", "Logged out").into()));
                                app.check(id, false);
                            },
                        );
                    },
                );
            },
        ));
    }
    let chooses = p.selects_accounts();
    let known = r.account.as_ref().map(|a| a.identities.clone()).unwrap_or_default();
    let several = known.len() > 1;
    let lines = known.into_iter().map(|i| {
        let mut line = row().justify_between().child(
            col()
                .gap(2.0_f32)
                .flex_1()
                .child(body(label(&i)))
                .children((label(&i) != i.id).then(|| muted(i.id.clone()))),
        );
        if i.active {
            line = line.child(chip(app.t("使用中", "In use"), Mood::Good));
        } else if chooses && several {
            let account = i.id.clone();
            line = line.child(act(app.t("使用する", "Use"), ButtonStyle::outlined(), move || {
                let account = account.clone();
                app.run(
                    app.t("アカウントを切り替え中", "Changing the account"),
                    move |ctx, reg| async move { accounts::choose(&ctx, reg.get(id)?.as_ref(), &account, false).await },
                    move |()| app.check(id, false),
                );
            }));
        }
        line
    });
    let mut content = col().children(lines);
    if absent {
        content = content.child(muted(app.t(
            "ログインには公式クライアントが必要です。",
            "The login needs the official program.",
        )));
    }
    if let Some(t) = d.token {
        content = content.child(muted(format!(
            "{} {}",
            app.t("トークンの作成場所:", "Create a token at"),
            t.help
        )));
    } else if let Implementation::Unsupported = d.feature(Capability::Login).implementation {
        content = content.child(muted(app.core(d.feature(Capability::Login).note)));
    }
    content = content.child(row().children(buttons));
    section(app.t("ログイン", "Login"), vec![], content)
}

fn identities(app: App, d: &'static Descriptor) -> Div {
    let id = d.id;
    let offer = |c, label: &str, symbol, form: Form| {
        implemented(d, c).then(|| {
            act(label, ButtonStyle::outlined().icon(symbol), move || {
                app.form.set(Some(form.clone()))
            })
        })
    };
    let buttons = [
        offer(
            Capability::IdentityCreate,
            app.t("新規作成", "Create"),
            icons::PERSON_ADD,
            Form::NewIdentity(id),
        ),
        offer(
            Capability::IdentityImport,
            app.t("取り込み", "Import"),
            icons::DOWNLOAD,
            Form::ImportIdentity(id),
        ),
        offer(
            Capability::IdentityExport,
            app.t("書き出し", "Export"),
            icons::FILE_UPLOAD,
            Form::ExportIdentity(id),
        ),
    ];
    let words = if implemented(d, Capability::IdentityExport) {
        app.t(
            "秘密鍵そのものがアカウントです。失うと誰も復旧できないため、書き出して安全な場所に保管してください。",
            "The private key is the account. Nobody can restore a lost one, so export it and keep it in a safe place.",
        )
    } else {
        app.t(
            "公式クライアントの手順で作成します。",
            "The official program asks for what it needs.",
        )
    };
    section(
        app.t("アカウントの作成と移行", "Create and move accounts"),
        vec![],
        col()
            .child(muted(words))
            .child(row().children(buttons.into_iter().flatten())),
    )
}

fn repositories(app: App, d: &'static Descriptor, r: &Row) -> Div {
    let id = d.id;
    let mut buttons = vec![];
    if implemented(d, Capability::RepoList) {
        buttons.push(act(
            app.t("一覧を取得", "Load the list"),
            ButtonStyle::outlined(),
            move || {
                app.run(
                    app.t("リポジトリ一覧を取得中", "Loading the repositories"),
                    move |ctx, reg| async move { ops::list_repositories(&ctx, reg, id).await },
                    move |list| {
                        app.rows.update(|rows| {
                            rows.entry(id).or_default().repositories = Some(list);
                        });
                    },
                );
            },
        ));
    }
    if implemented(d, Capability::RepoCreate) {
        buttons.push(act(
            app.t("作成", "Create"),
            ButtonStyle::tonal().icon(icons::ADD),
            move || app.form.set(Some(Form::NewRepository(id))),
        ));
    }
    let content = match &r.repositories {
        None => col().child(muted(app.t(
            "このアカウントのリポジトリを表示します",
            "Shows the repositories of this account",
        ))),
        Some(list) if list.is_empty() => col().child(muted(app.t("リポジトリはありません", "There are none"))),
        Some(list) => col().children(list.iter().map(|x| {
            let mut line = col().gap(4.0_f32).child(
                row()
                    .child(title(x.name.clone()))
                    .child(chip(app.visibility(x.visibility), Mood::Quiet)),
            );
            if let Some(u) = &x.clone_url {
                line = line.child(copyable(app, u.clone()));
            }
            line
        })),
    };
    section(app.t("リポジトリ", "Repositories"), buttons, content)
}

fn about(app: App, d: &'static Descriptor) -> Div {
    let open = signal(false);
    let mut facts = col().children(d.notes.iter().map(|n| state_line(Mood::Note, app.core(n), "", None)));
    let l = d.limits;
    for (name, bytes) in [
        (app.t("1回のプッシュの上限", "Largest push"), l.max_push_bytes),
        (app.t("1ファイルの上限", "Largest file"), l.max_object_bytes),
        (app.t("リポジトリの上限", "Largest repository"), l.max_repo_bytes),
    ] {
        if let Some(b) = bytes {
            facts = facts.child(body(format!("{name}: {}", size(b))));
        }
    }
    let table = show(
        move || open.get(),
        move || {
            col().gap(6.0_f32).children(Capability::ALL.iter().map(|c| {
                let f = d.feature(*c);
                let (tone, word) = match f.implementation {
                    Implementation::Implemented => (Mood::Good, app.verification(f.verification)),
                    Implementation::Unsupported => (Mood::Quiet, app.t("サービスが非対応", "not possible there")),
                    _ => (Mood::Note, app.t("未実装", "not written yet")),
                };
                state_line(tone, format!("{} — {word}", app.capability(*c)), app.core(f.note), None)
            }))
        },
    );
    section(
        app.t("注意点と対応機能", "Remarks and features"),
        vec![],
        col()
            .child(facts)
            .child(
                row().child(
                    text_button(app.t("対応機能の一覧を表示・非表示", "Show or hide the features"))
                        .on_click(move |_| open.update(|o| *o = !*o)),
                ),
            )
            .child(table),
    )
}
