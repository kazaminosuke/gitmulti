//! The state of the window. It lives as long as the window; pages only show it.

use crate::backend::{Backend, Stop};
use crate::desktop;
use crate::ops::{self, Account, RepoData, Safe, Source};
use crate::prefs::{self, Prefs, Theme};
use anti_webui::prelude::*;
use anti_webui_md3e::components::{Snackbar, Snackbars, snackbars};
use anti_webui_md3e::{ColorScheme, set_color_scheme};
use gm_core::doctor::Check;
use gm_core::provider::{Registry, RepoInfo};
use gm_core::scan::ScanReport;
use gm_core::sync::{Comparison, TargetStatus};
use gm_core::watch::{Phase, Progress, Watch};
use gm_core::{Ctx, ErrorCode, GmError, Result, bundle_remote};
use std::any::Any;
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::rc::Rc;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Place {
    Accounts,
    Account(&'static str),
    Repositories,
    Backups,
    Restore,
    Scan,
    History,
    Doctor,
    Settings,
}

/// A form in the middle of the window.
#[derive(Clone, Debug, PartialEq)]
pub enum Form {
    Token(&'static str),
    Unlock(&'static str),
    NewIdentity(&'static str),
    ImportIdentity(&'static str),
    ExportIdentity(&'static str),
    ExportBackupKey,
    NewRepository(&'static str),
    AddTarget,
    Allow(String),
    RestoreBranch(Source),
    RestoreAll(Source),
}

/// Something that a person has to say yes to.
#[derive(Clone)]
pub struct Question {
    pub title: String,
    pub text: String,
    pub yes: String,
    pub action: Rc<dyn Fn()>,
    /// Only something to read: there is nothing to say no to.
    pub notice: bool,
}

/// A running operation at the bottom of the window.
#[derive(Clone)]
pub struct Job {
    pub id: u64,
    pub label: String,
    pub watch: Watch,
    pub phases: BTreeMap<String, Phase>,
    pub stopping: bool,
}

/// What one provider answered, and whether an answer is on its way.
#[derive(Clone, Default)]
pub struct Row {
    pub busy: bool,
    /// Whether the service itself was asked.
    pub online: bool,
    pub account: Option<Account>,
    pub repositories: Option<Vec<RepoInfo>>,
    pub error: Option<GmError>,
}

enum Message {
    Progress(u64, Progress),
    Done(u64, Box<dyn Any + Send>),
}

type Then = Box<dyn FnOnce(Box<dyn Any + Send>)>;

thread_local! {
    /// What happens with the result of each running operation. It stays on the thread of the
    /// window, so it may hold signals.
    static WAITING: RefCell<HashMap<u64, Then>> = RefCell::default();
    static NEXT: Cell<u64> = const { Cell::new(1) };
}

#[derive(Clone, Copy)]
pub struct App {
    pub backend: &'static Backend,
    sender: &'static UiSender<Message>,
    pub prefs: Signal<Prefs>,
    pub dark_desktop: Signal<bool>,
    pub width: Signal<f32>,
    pub place: Signal<Place>,
    pub form: Signal<Option<Form>>,
    pub question: Signal<Option<Question>>,
    pub failure: Signal<Option<GmError>>,
    pub bars: Snackbars,
    pub jobs: Signal<Vec<Job>>,
    pub rows: Signal<BTreeMap<&'static str, Row>>,
    pub repo: Signal<Option<Rc<RepoData>>>,
    /// Why the chosen repository cannot be read.
    pub repo_error: Signal<Option<GmError>>,
    pub live: Signal<BTreeMap<String, Comparison>>,
    pub report: Signal<Option<Rc<ScanReport>>>,
    pub versions: Signal<BTreeMap<String, Vec<bundle_remote::Entry>>>,
    pub checks: Signal<Option<Rc<Vec<Check>>>>,
    pub safe: Signal<Option<Safe>>,
}

impl App {
    /// `backend` lives as long as the process, because operations go on when a page is closed.
    pub fn new(backend: &'static Backend) -> Self {
        let (prefs, trouble) = match prefs::load(&backend.paths) {
            Ok(p) => (p, None),
            Err(e) => (Prefs::default(), Some(e)),
        };
        let jobs: Signal<Vec<Job>> = signal(vec![]);
        let sender = ui_channel(move |m| match m {
            Message::Progress(id, p) => jobs.update(|all| {
                if let Some(j) = all.iter_mut().find(|j| j.id == id) {
                    j.phases.insert(p.target, p.phase);
                }
            }),
            Message::Done(id, value) => {
                if jobs.with_untracked(|all| all.iter().any(|j| j.id == id)) {
                    jobs.update(|all| all.retain(|j| j.id != id));
                }
                let then = WAITING.with(|w| w.borrow_mut().remove(&id));
                if let Some(then) = then {
                    then(value);
                }
            }
        });
        let rows = backend
            .registry
            .0
            .iter()
            .map(|p| (p.descriptor().id, Row::default()))
            .collect();
        let app = Self {
            backend,
            sender: Box::leak(Box::new(sender)),
            prefs: signal(prefs),
            dark_desktop: signal(false),
            width: signal(1200.0),
            place: signal(Place::Accounts),
            form: signal(None),
            question: signal(None),
            failure: signal(trouble),
            bars: snackbars(),
            jobs,
            rows: signal(rows),
            repo: signal(None),
            repo_error: signal(None),
            live: signal(BTreeMap::new()),
            report: signal(None),
            versions: signal(BTreeMap::new()),
            checks: signal(None),
            safe: signal(None),
        };
        effect(move || {
            let dark = match app.prefs.get().theme {
                Theme::System => app.dark_desktop.get(),
                Theme::Light => false,
                Theme::Dark => true,
            };
            let seed = Color::from_rgb(0x2e6b5e);
            set_color_scheme(ColorScheme::from_seed(seed, dark));
        });
        app
    }

    /// The first questions, none of which leaves this computer except for logins that only a
    /// service can check.
    pub fn begin(self) {
        self.start(
            None,
            Stop::Drop,
            |_, _| async { Ok(desktop::prefers_dark()) },
            move |dark| {
                if let Ok(Some(dark)) = dark {
                    self.dark_desktop.set(dark);
                }
            },
        );
        self.check_all();
        self.check_safe();
        if let Some(path) = self.prefs.with_untracked(|p| p.current.clone()) {
            self.open(path);
        }
    }

    /// The text for the language of the window. Pages are built again when it changes.
    pub fn t(self, ja: &'static str, en: &'static str) -> &'static str {
        if self.japanese() { ja } else { en }
    }

    pub fn japanese(self) -> bool {
        self.prefs.with_untracked(|p| p.language.is_japanese())
    }

    pub fn remember(self, f: impl FnOnce(&mut Prefs)) {
        match prefs::change(&self.backend.paths, f) {
            Ok(p) => self.prefs.set(p),
            Err(e) => self.failure.set(Some(e)),
        }
    }

    pub fn go(self, place: Place) {
        self.place.set_if_changed(place);
    }

    /// News takes the place of older news, instead of waiting behind it.
    pub fn say(self, text: impl Into<String>) {
        self.bars.dismiss();
        self.bars.show(Snackbar::new(text).closable());
    }

    /// A warning stays until somebody closes it.
    pub fn warn(self, warnings: Vec<String>) {
        if !warnings.is_empty() {
            self.question.set(Some(Question {
                title: self.t("ご確認ください", "Please note").into(),
                text: warnings.join("\n"),
                yes: "OK".into(),
                action: Rc::new(|| {}),
                notice: true,
            }));
        }
    }

    pub fn ask(self, title: &str, text: impl Into<String>, yes: &str, action: impl Fn() + 'static) {
        self.question.set(Some(Question {
            title: title.into(),
            text: text.into(),
            yes: yes.into(),
            action: Rc::new(action),
            notice: false,
        }));
    }

    /// Runs `f` away from the window, and `then` here with the result. With a label the operation
    /// is shown at the bottom, where it can be stopped.
    pub fn start<T, F>(
        self,
        label: Option<String>,
        stop: Stop,
        f: impl FnOnce(Ctx, &'static Registry) -> F + Send + 'static,
        then: impl FnOnce(Result<T>) + 'static,
    ) where
        T: Send + 'static,
        F: Future<Output = Result<T>>,
    {
        let id = NEXT.with(|n| n.replace(n.get() + 1));
        let sender = self.sender;
        let watch = Watch::new(move |p| sender.send(Message::Progress(id, p)));
        if let Some(label) = label {
            let job = Job {
                id,
                label,
                watch: watch.clone(),
                phases: BTreeMap::new(),
                stopping: false,
            };
            self.jobs.update(|all| all.push(job));
        }
        let receive = move |value: Box<dyn Any + Send>| {
            if let Ok(result) = value.downcast::<Result<T>>() {
                then(*result);
            }
        };
        WAITING.with(|w| w.borrow_mut().insert(id, Box::new(receive)));
        let work = sender.work();
        self.backend.spawn(watch, stop, f, move |result| {
            sender.send(Message::Done(id, Box::new(result)));
            drop(work);
        });
    }

    /// The usual case: a failure is shown, and a success goes on.
    pub fn run<T, F>(
        self,
        label: &str,
        f: impl FnOnce(Ctx, &'static Registry) -> F + Send + 'static,
        then: impl FnOnce(T) + 'static,
    ) where
        T: Send + 'static,
        F: Future<Output = Result<T>>,
    {
        self.start(Some(label.into()), Stop::Drop, f, move |r| match r {
            Ok(v) => then(v),
            Err(e) => self.failed(e),
        });
    }

    pub fn failed(self, e: GmError) {
        if e.code == ErrorCode::Cancelled {
            self.say(self.t("中止しました", "Stopped"));
        } else {
            self.failure.set(Some(e));
        }
    }

    pub fn stop(self, id: u64) {
        self.jobs.update(|all| {
            if let Some(j) = all.iter_mut().find(|j| j.id == id) {
                j.stopping = true;
                j.watch.stop();
            }
        });
    }

    pub fn is_enabled(self, id: &str) -> bool {
        self.rows.with(|r| {
            r.get(id)
                .and_then(|r| r.account.as_ref())
                .is_some_and(|a| a.setup.enabled)
        })
    }

    /// Asks one provider. A provider that is switched off is only looked at on this computer.
    pub fn check(self, id: &'static str, online: bool) {
        self.rows.update(|r| {
            let row = r.entry(id).or_default();
            row.busy = true;
            row.error = None;
        });
        self.start(
            None,
            Stop::Drop,
            move |ctx, reg| async move {
                let on = gm_core::provider::is_enabled(&ctx, reg.get(id)?.descriptor());
                let online = online || on;
                Ok((ops::account(&ctx, reg, id, online).await?, online))
            },
            move |r| {
                self.rows.update(|rows| {
                    let row = rows.entry(id).or_default();
                    row.busy = false;
                    match r {
                        Ok((a, online)) => (row.account, row.online) = (Some(a), online),
                        Err(e) => row.error = Some(e),
                    }
                });
            },
        );
    }

    pub fn check_all(self) {
        for p in &self.backend.registry.0 {
            self.check(p.descriptor().id, false);
        }
    }

    pub fn check_safe(self) {
        self.start(
            None,
            Stop::Drop,
            |ctx, _| async move { ops::safe(&ctx).await },
            move |r| match r {
                Ok(s) => self.safe.set(Some(s)),
                Err(e) => self.failed(e),
            },
        );
    }

    /// Shows a repository and remembers it.
    pub fn open(self, path: PathBuf) {
        if self.repo.with_untracked(|r| r.as_ref().is_none_or(|r| r.path != path)) {
            self.repo.set(None);
            self.live.set(BTreeMap::new());
            self.report.set(None);
            self.versions.set(BTreeMap::new());
        }
        let known = self
            .prefs
            .with_untracked(|p| p.current.as_ref() == Some(&path) && p.repositories.contains(&path));
        if !known {
            self.remember(|p| {
                if !p.repositories.contains(&path) {
                    p.repositories.push(path.clone());
                    p.repositories.sort();
                }
                p.current = Some(path.clone());
            });
        }
        self.reload();
    }

    pub fn forget(self, path: &Path) {
        self.remember(|p| {
            p.repositories.retain(|r| r != path);
            if p.current.as_deref() == Some(path) {
                p.current = None;
            }
        });
        if self.repo.with_untracked(|r| r.as_ref().is_some_and(|r| r.path == path)) {
            self.repo.set(None);
        }
        self.repo_error.set(None);
    }

    /// Adds a directory after a look whether it is a repository.
    pub fn add_repository(self, path: PathBuf) {
        let to_check = path.clone();
        self.run(
            self.t("リポジトリを確認中", "Looking at the repository"),
            move |ctx, _| async move { ops::repository(&ctx, &to_check).await.map(drop) },
            move |()| self.open(path),
        );
    }

    /// Reads the chosen repository again.
    pub fn reload(self) {
        let Some(path) = self.prefs.with_untracked(|p| p.current.clone()) else {
            return;
        };
        let asked = path.clone();
        self.start(
            None,
            Stop::Drop,
            move |ctx, _| async move { ops::repository(&ctx, &path).await },
            move |r| {
                // The user may have chosen another one in the meantime.
                if self.prefs.with_untracked(|p| p.current.as_ref() != Some(&asked)) {
                    return;
                }
                match r {
                    Ok(d) => {
                        self.repo.set(Some(Rc::new(d)));
                        self.repo_error.set(None);
                    }
                    Err(e) => {
                        self.repo.set(None);
                        self.repo_error.set(Some(e));
                    }
                }
            },
        );
    }

    fn path(self) -> Option<PathBuf> {
        self.repo.with_untracked(|r| r.as_ref().map(|r| r.path.clone()))
    }

    /// An operation on the chosen repository, which is read again afterwards.
    pub fn on_repo<T, F>(
        self,
        label: &str,
        f: impl FnOnce(Ctx, &'static Registry, PathBuf) -> F + Send + 'static,
        then: impl FnOnce(T) + 'static,
    ) where
        T: Send + 'static,
        F: Future<Output = Result<T>>,
    {
        let Some(path) = self.path() else { return };
        self.start(
            Some(label.into()),
            Stop::Drop,
            move |ctx, reg| f(ctx, reg, path),
            move |r| {
                match r {
                    Ok(v) => then(v),
                    Err(e) => self.failed(e),
                }
                self.reload();
            },
        );
    }

    pub fn synchronise(self, targets: Vec<String>, retry_failed: bool) {
        let Some(path) = self.path() else { return };
        let label = self.t("バックアップ先と同期中", "Synchronising the backups");
        self.start(
            Some(label.into()),
            Stop::Itself,
            move |ctx, reg| async move { ops::synchronise(&ctx, reg, &path, targets, retry_failed).await },
            move |r| {
                match r {
                    Ok(report) => {
                        self.live.update(|l| {
                            report.targets.iter().for_each(|t| {
                                l.remove(&t.target);
                            });
                        });
                        let failed = report.failed().len();
                        let waiting = report
                            .targets
                            .iter()
                            .filter(|t| t.status == TargetStatus::Waiting)
                            .count();
                        self.say(match (report.targets.len(), failed, waiting) {
                            (0, ..) => self
                                .t("同期が必要な対象はありません", "Nothing needs a synchronisation")
                                .to_owned(),
                            (n, 0, 0) if self.japanese() => format!("{n}件の同期が完了しました"),
                            (n, 0, 0) => format!("{n} target(s) are synchronised"),
                            (n, f, w) if self.japanese() => {
                                format!("{n}件中 {f}件が失敗、{w}件が外部での確認待ちです")
                            }
                            (n, f, w) => format!("Of {n} target(s), {f} failed and {w} wait for a confirmation"),
                        });
                        self.warn(report.warnings);
                    }
                    Err(e) => self.failed(e),
                }
                self.reload();
            },
        );
    }

    /// Compares targets with the primary remote, and with `verify` reads them back from outside.
    pub fn compare(self, targets: Vec<String>, verify: bool) {
        let label = if verify {
            self.t("外部から読み戻して確認中", "Reading the copies back from outside")
        } else {
            self.t("バックアップ先を確認中", "Comparing the backups")
        };
        self.on_repo(
            label,
            move |ctx, reg, path| async move { ops::compare(&ctx, reg, &path, targets, verify).await },
            move |list| {
                self.live
                    .update(|l| list.into_iter().for_each(|c| drop(l.insert(c.target.clone(), c))));
            },
        );
    }

    pub fn diagnose(self, online: bool) {
        let path = self.path();
        self.run(
            self.t("診断中", "Running the checks"),
            move |ctx, reg| async move { ops::diagnose(&ctx, reg, path.as_deref(), online).await },
            move |list| self.checks.set(Some(Rc::new(list))),
        );
    }
}
