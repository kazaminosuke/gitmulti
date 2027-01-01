//! Pictures of every page, to look at them without opening the window.
//!
//! `GM_GUI_PICTURES=<directory> cargo test --test pictures` writes them. Without the variable, and
//! in a place without a graphics card, there is nothing to do.

mod common;

use anti_webui::app::headless::{render_driven_rgba, write_png};
use anti_webui::core::Ui;
use common::{Gui, demo, isolated, settle};
use gm_gui::app::{App, Form, Place};
use gm_gui::prefs::{Accent, Language, Theme};
use std::path::PathBuf;
use std::time::Duration;

fn picture(g: &Gui, to: &std::path::Path, name: &str, size: (u32, u32), prepare: impl Fn(App, &mut Ui)) {
    let view = g.view();
    let app = g.app.clone();
    let pixels = render_driven_rgba(size.0, size.1, 1.0, view, |ui| {
        let app = app.get().unwrap();
        settle(ui, app);
        prepare(app, ui);
        settle(ui, app);
        // Springs of the real clock come to rest.
        std::thread::sleep(Duration::from_millis(50));
        settle(ui, app);
    })
    .unwrap();
    write_png(to.join(format!("{name}.png")), size.0, size.1, &pixels).unwrap();
}

fn look(a: App, theme: Theme, accent: Accent) {
    a.remember(|p| (p.theme, p.accent, p.language) = (theme, accent, Language::Ja));
}

#[test]
fn pages() {
    let Some(to) = std::env::var_os("GM_GUI_PICTURES").map(PathBuf::from) else {
        return;
    };
    isolated("pages", move |g| {
        demo(&g);
        let only = std::env::var("GM_GUI_ONLY").unwrap_or_default();
        let wide = (1920, 1140);
        let normal = (1180, 800);
        let small = (560, 900);
        let go = |p: Place| {
            move |a: App, ui: &mut Ui| {
                look(a, Theme::Dark, Accent::Own);
                settle(ui, a);
                a.go(p.clone());
            }
        };
        let form = |p: Place, f: Form| {
            move |a: App, ui: &mut Ui| {
                look(a, Theme::Dark, Accent::Own);
                a.go(p.clone());
                settle(ui, a);
                a.load_kinds();
                settle(ui, a);
                a.form.set(Some(f.clone()));
            }
        };
        type Prepare = Box<dyn Fn(App, &mut Ui)>;
        let all: Vec<(&str, (u32, u32), Prepare)> = vec![
            ("wide-accounts", wide, Box::new(go(Place::Accounts))),
            ("wide-radicle", wide, Box::new(go(Place::Account("radicle")))),
            ("wide-backups", wide, Box::new(go(Place::Backups))),
            ("wide-storage", wide, Box::new(go(Place::Remote("drive-crypt".into())))),
            ("wide-settings", wide, Box::new(go(Place::Settings))),
            ("normal-radicle", normal, Box::new(go(Place::Account("radicle")))),
            ("normal-storage", normal, Box::new(go(Place::Storage))),
            ("normal-remote", normal, Box::new(go(Place::Remote("drive".into())))),
            ("normal-history", normal, Box::new(go(Place::History))),
            (
                "normal-doctor",
                normal,
                Box::new(move |a, ui| {
                    go(Place::Doctor)(a, ui);
                    a.diagnose(false);
                }),
            ),
            (
                "normal-settings-light",
                normal,
                Box::new(move |a, ui| {
                    look(a, Theme::Light, Accent::Seed(0x6750a4));
                    settle(ui, a);
                    a.go(Place::Settings);
                }),
            ),
            (
                "normal-accounts-light",
                normal,
                Box::new(move |a, ui| {
                    look(a, Theme::Light, Accent::Seed(0x3f5f90));
                    settle(ui, a);
                    a.go(Place::Account("github"));
                }),
            ),
            ("small-accounts", small, Box::new(go(Place::Accounts))),
            ("small-radicle", small, Box::new(go(Place::Account("radicle")))),
            ("small-backups", small, Box::new(go(Place::Backups))),
            (
                "form-unlock",
                normal,
                Box::new(form(Place::Account("radicle"), Form::Unlock("radicle"))),
            ),
            (
                "form-kinds",
                normal,
                Box::new(form(Place::Storage, Form::AddStorage(None))),
            ),
            (
                "form-drive",
                normal,
                Box::new(form(Place::Storage, Form::AddStorage(Some("drive".into())))),
            ),
            (
                "form-encrypt",
                normal,
                Box::new(form(Place::Storage, Form::Encrypt("drive".into()))),
            ),
            (
                "form-repository",
                normal,
                Box::new(form(Place::Repositories, Form::AddRepository)),
            ),
            (
                "form-target",
                normal,
                Box::new(form(Place::Backups, Form::AddTarget(String::new()))),
            ),
            (
                "failure",
                normal,
                Box::new(move |a, ui| {
                    go(Place::Account("radicle"))(a, ui);
                    a.failure.set(Some(
                        gm_core::GmError::new(gm_core::ErrorCode::AuthFailed, "Radicle could not unlock the key")
                            .target("radicle")
                            .cause("✗ Error: could not decrypt secret key: invalid passphrase")
                            .hint("the passphrase is wrong; nothing was changed, so try again"),
                    ));
                }),
            ),
        ];
        for (name, size, prepare) in all {
            if name.contains(&only) {
                picture(&g, &to, name, size, prepare);
            }
        }
    });
}
