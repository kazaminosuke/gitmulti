//! The state of the window. It lives as long as the window; pages only show it.

use crate::backend::{Backend, Stop};
use crate::desktop;
use crate::ops::{self, Account, RepoData, Safe, Source};
use crate::prefs::{self, Accent, Prefs};
use crate::theme::{self, Desktop};
use anti_webui::prelude::*;
use anti_webui_md3e::components::{Snackbar, Snackbars, snackbars};
use anti_webui_md3e::{motion, set_color_scheme, set_color_scheme_animated};
use gm_core::doctor::Check;
use gm_core::known::{Found, Known};
use gm_core::provider::{NodeState, Registry, RepoInfo};
use gm_core::scan::ScanReport;
use gm_core::secretstore::Secret;
use gm_core::sync::{Comparison, TargetStatus};
use gm_core::watch::{Phase, Progress, Watch};
use gm_core::{Ctx, ErrorCode, GmError, Result, bundle_remote};
use gm_providers::rclone;
use std::any::Any;
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Place {
    Accounts,
    Account(&'static str),
    Repositories,
    Backups,
    Restore,
    Scan,
    History,
    Storage,
    /// One remote of rclone, by name.
    Remote(String),
    Doctor,
    Settings,
}

/// The entries of the navigation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Area {
    Accounts,
    Repositories,
    Storage,
    Doctor,
    Settings,
}

impl Place {
    pub fn area(&self) -> Area {
        match self {
            Self::Accounts | Self::Account(_) => Area::Accounts,
            Self::Repositories | Self::Backups | Self::Restore | Self::Scan | Self::History => Area::Repositories,
            Self::Storage | Self::Remote(_) => Area::Storage,
            Self::Doctor => Area::Doctor,
            Self::Settings => Area::Settings,
        }
    }

    /// The list that this place belongs to, or nothing for a list and for a page without one.
    pub fn list(&self) -> Option<Self> {
        let list = match self.area() {
            Area::Accounts => Self::Accounts,
            Area::Repositories => Self::Repositories,
            Area::Storage => Self::Storage,
            Area::Doctor | Area::Settings => return None,
        };
        (*self != list).then_some(list)
    }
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
    StartNode(&'static str),
    AddRepository,
    /// With the address, if it is known already.
    AddTarget(String),
    /// The type, once it is chosen.
    AddStorage(Option<String>),
    /// What rclone still wants to know.
    Answer,
    /// On top of this remote.
    Encrypt(String),
    RemoveStorage(rclone::Removal),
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
    /// A page that somebody has to open if the browser did not.
    pub page: Option<String>,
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
    Page(u64, String),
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
    pub desktop: Signal<Desktop>,
    /// How much of the window Hyprland lets through: active, and not active.
    pub opacity: Signal<Option<(f32, f32)>>,
    pub width: Signal<f32>,
    pub height: Signal<f32>,
    pub place: Signal<Place>,
    pub form: Signal<Option<Form>>,
    pub question: Signal<Option<Question>>,
    pub failure: Signal<Option<GmError>>,
    pub bars: Snackbars,
    pub jobs: Signal<Vec<Job>>,
    pub rows: Signal<BTreeMap<&'static str, Row>>,
    pub nodes: Signal<BTreeMap<&'static str, NodeState>>,
    /// The list that the command shares.
    pub known: Signal<Rc<Vec<Known>>>,
    /// Repositories that a search found.
    pub found: Signal<Option<Rc<Vec<Found>>>>,
    /// The remotes of rclone, or why they cannot be read.
    pub storage: Signal<Option<Result<Rc<Vec<rclone::Storage>>>>>,
    pub kinds: Signal<Option<Rc<Vec<rclone::StorageKind>>>>,
    /// A storage that waits for an answer.
    pub setup: Signal<Option<(Arc<rclone::Setup>, rclone::Question)>>,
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
            Message::Page(id, url) => jobs.update(|all| {
                if let Some(j) = all.iter_mut().find(|j| j.id == id) {
                    j.page = Some(url);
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
            desktop: signal(Desktop::default()),
            opacity: signal(None),
            width: signal(1200.0),
            height: signal(800.0),
            place: signal(Place::Accounts),
            form: signal(None),
            question: signal(None),
            failure: signal(trouble),
            bars: snackbars(),
            jobs,
            rows: signal(rows),
            nodes: signal(BTreeMap::new()),
            known: signal(Rc::default()),
            found: signal(None),
            storage: signal(None),
            kinds: signal(None),
            setup: signal(None),
            repo: signal(None),
            repo_error: signal(None),
            live: signal(BTreeMap::new()),
            report: signal(None),
            versions: signal(BTreeMap::new()),
            checks: signal(None),
            safe: signal(None),
        };
        let first = Cell::new(true);
        effect(move || {
            let (theme, accent) = app.prefs.with(|p| (p.theme, p.accent));
            let desktop = app.desktop.get();
            let colours = theme::scheme(theme::seed(accent, desktop), theme::is_dark(theme, desktop));
            if first.replace(false) {
                set_color_scheme(colours);
            } else {
                untrack(|| set_color_scheme_animated(colours, motion::default_effects()));
            }
        });
        app
    }

    /// The first questions, none of which leaves this computer except for logins that only a
    /// service can check.
    pub fn begin(self) {
        self.look_at_desktop();
        self.check_all();
        self.check_safe();
        self.load_storage();
        self.first_search();
        if let Some(path) = self.prefs.with_untracked(|p| p.current.clone()) {
            self.open(path);
        }
        // The command may have changed something while another window was in front.
        let was = Cell::new(true);
        effect(move || {
            let active = window_active();
            if active && !was.replace(active) {
                untrack(|| self.refresh());
            }
            was.set(active);
        });
    }

    fn look_at_desktop(self) {
        self.start(
            None,
            Stop::Drop,
            |_, _| async { Ok((desktop::colours(), desktop::hyprland_opacity().await)) },
            move |r| {
                if let Ok((colours, opacity)) = r {
                    self.desktop.set_if_changed(colours);
                    self.opacity.set_if_changed(opacity);
                }
            },
        );
    }

    /// Reads again what is cheap to read and asks no service.
    fn refresh(self) {
        self.look_at_desktop();
        self.load_known();
        self.load_storage();
        self.reload();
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

    pub fn is_dark(self) -> bool {
        theme::is_dark(self.prefs.with(|p| p.theme), self.desktop.get())
    }

    /// Shows a colour at once, and remembers it when it has not changed for a moment.
    pub fn preview(self, accent: Accent) {
        thread_local! {
            static SAVING: RefCell<Option<Timeout>> = const { RefCell::new(None) };
        }
        self.prefs.update(|p| p.accent = accent);
        let save = set_timeout(Duration::from_millis(300), move || {
            self.remember(|p| p.accent = accent);
        });
        SAVING.with(|s| *s.borrow_mut() = Some(save));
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
                page: None,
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
        if self.backend.registry.get(id).is_ok_and(|p| p.has_node()) {
            self.check_node(id);
        }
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

    /// Shows a repository and remembers which one it was.
    pub fn open(self, path: PathBuf) {
        if self.repo.with_untracked(|r| r.as_ref().is_none_or(|r| r.path != path)) {
            self.repo.set(None);
            self.repo_error.set(None);
            self.live.set(BTreeMap::new());
            self.report.set(None);
            self.versions.set(BTreeMap::new());
        }
        if self.prefs.with_untracked(|p| p.current.as_ref() != Some(&path)) {
            self.remember(|p| p.current = Some(path));
        }
        self.reload();
    }

    pub fn load_known(self) {
        match gm_core::known::list(&self.backend.paths) {
            Ok(list) => self.known.set(Rc::new(list)),
            Err(e) => self.failed(e),
        }
    }

    /// Takes over the list of an older version, and looks once for repositories that the command
    /// used before there was a list.
    fn first_search(self) {
        let old = self.prefs.with_untracked(|p| p.repositories.clone());
        if !old.is_empty() {
            match gm_core::known::add(&self.backend.paths, &old) {
                Ok(_) => self.remember(|p| p.repositories.clear()),
                Err(e) => self.failed(e),
            }
        }
        self.load_known();
        if !gm_core::known::was_searched(&self.backend.paths) {
            self.start(
                None,
                Stop::Drop,
                |ctx, _| async move { ops::first_search(&ctx) },
                move |r| match r {
                    Ok(_) => self.load_known(),
                    Err(e) => self.failed(e),
                },
            );
        }
    }

    /// Looks for repositories below a directory. Nothing is added by this.
    pub fn search(self, root: Option<PathBuf>) {
        self.found.set(None);
        self.run(
            self.t("リポジトリを検索中", "Looking for repositories"),
            move |ctx, _| async move { ops::search(&ctx, root) },
            move |list| self.found.set(Some(Rc::new(list))),
        );
    }

    pub fn forget(self, path: &Path) {
        if let Err(e) = gm_core::known::forget(&self.backend.paths, path) {
            return self.failed(e);
        }
        self.load_known();
        if self.prefs.with_untracked(|p| p.current.as_deref() == Some(path)) {
            self.remember(|p| p.current = None);
            self.repo.set(None);
            self.repo_error.set(None);
            self.go(Place::Repositories);
        }
    }

    /// Adds directories that somebody chose. Only repositories get on the list, and a directory
    /// inside of one stands for all of it.
    pub fn add_repositories(self, paths: Vec<PathBuf>) {
        if paths.is_empty() {
            return;
        }
        self.run(
            self.t("リポジトリを確認中", "Looking at the repository"),
            move |ctx, _| async move { ops::register(&ctx, paths).await },
            move |(added, refused)| {
                self.load_known();
                self.found.update(|f| {
                    if let Some(all) = f {
                        let mut list = (**all).clone();
                        list.iter_mut().for_each(|x| x.listed |= added.contains(&x.path));
                        *f = Some(Rc::new(list));
                    }
                });
                if let Some(path) = added.last() {
                    self.open(path.clone());
                    self.go(Place::Backups);
                    self.say(format!("{} {}", self.t("追加しました:", "Added:"), names(&added)));
                }
                if let Some(e) = refused {
                    self.failed(e);
                }
            },
        );
    }

    pub fn load_storage(self) {
        self.start(
            None,
            Stop::Drop,
            |ctx, _| async move { rclone::storages(&ctx).await },
            move |r| self.storage.set(Some(r.map(Rc::new))),
        );
    }

    pub fn load_kinds(self) {
        if self.kinds.with_untracked(Option::is_some) {
            return;
        }
        self.start(
            None,
            Stop::Drop,
            |ctx, _| async move { rclone::kinds(&ctx).await },
            move |r| match r {
                Ok(list) => self.kinds.set(Some(Rc::new(list))),
                Err(e) => {
                    self.form.set(None);
                    self.failed(e);
                }
            },
        );
    }

    /// One step of a storage that is being added or connected. rclone may open the browser.
    fn storage_step<F>(self, label: &str, f: impl FnOnce(Ctx, Arc<rclone::Tell>) -> F + Send + 'static)
    where
        F: Future<Output = Result<(Arc<rclone::Setup>, rclone::Progress)>>,
    {
        let id = NEXT.with(Cell::get);
        let sender = self.sender;
        let tell: Arc<rclone::Tell> = Arc::new(move |url: &str| sender.send(Message::Page(id, url.into())));
        self.run(
            label,
            move |ctx, _| f(ctx, tell),
            move |(setup, progress)| match progress {
                rclone::Progress::Done => {
                    let name = setup.name().to_owned();
                    self.say(format!("{name}: {}", self.t("利用できます", "ready")));
                    self.load_storage();
                    self.check("rclone", false);
                    self.go(Place::Remote(name));
                }
                rclone::Progress::Ask(q) => {
                    self.setup.set(Some((setup, *q)));
                    self.form.set(Some(Form::Answer));
                }
            },
        );
    }

    pub fn add_storage(self, new: rclone::NewStorage) {
        self.storage_step(
            self.t("ストレージを追加中", "Adding the storage"),
            move |ctx, tell| async move {
                let (setup, progress) = rclone::Setup::add(&ctx, &new, &*tell).await?;
                Ok((Arc::new(setup), progress))
            },
        );
    }

    pub fn connect_storage(self, name: String) {
        self.storage_step(
            self.t("ブラウザーでログイン中", "Logging in with the browser"),
            move |ctx, tell| async move {
                let (setup, progress) = rclone::Setup::connect(&ctx, &name, &*tell).await?;
                Ok((Arc::new(setup), progress))
            },
        );
    }

    pub fn answer_storage(self, answer: Secret) {
        let Some((setup, q)) = self.setup.get_untracked() else {
            return;
        };
        self.setup.set(None);
        self.storage_step(
            self.t("ストレージを設定中", "Setting up the storage"),
            move |_, tell| async move {
                let progress = setup.answer(&q, &answer, &*tell).await?;
                Ok((setup, progress))
            },
        );
    }

    /// What a provider with a program for its network says about that.
    pub fn check_node(self, id: &'static str) {
        self.start(
            None,
            Stop::Drop,
            move |ctx, reg| async move { reg.get(id)?.node(&ctx).await },
            move |r| {
                // A tool that is missing is said elsewhere.
                self.nodes.update(|n| {
                    match r {
                        Ok(state) => n.insert(id, state),
                        Err(_) => n.remove(id),
                    };
                });
            },
        );
    }

    pub fn start_node(self, id: &'static str, phrase: Option<Secret>) {
        self.run(
            self.t("ノードを起動中", "Starting the node"),
            move |ctx, reg| async move { reg.get(id)?.start_node(&ctx, phrase.as_ref()).await },
            move |state| {
                self.nodes.update(|n| drop(n.insert(id, state)));
                self.say(self.t("ノードを起動しました", "The node runs"));
                self.check(id, false);
            },
        );
    }

    pub fn stop_node(self, id: &'static str) {
        self.run(
            self.t("ノードを停止中", "Stopping the node"),
            move |ctx, reg| async move { reg.get(id)?.stop_node(&ctx).await },
            move |state| {
                self.nodes.update(|n| drop(n.insert(id, state)));
                self.say(self.t("ノードを停止しました", "The node is stopped"));
                self.check(id, false);
            },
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

fn names(paths: &[PathBuf]) -> String {
    let name = |p: &PathBuf| p.file_name().map(|n| n.to_string_lossy().into_owned());
    paths.iter().filter_map(name).collect::<Vec<_>>().join(", ")
}
