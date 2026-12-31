//! Presses the buttons of the window and looks at what the core did.

mod common;

use anti_webui::prelude::Role;
use common::{Gui, isolated, service};
use gm_core::secretstore::SecretStore;
use gm_gui::app::{Form, Place};
use std::fs;
use std::os::unix::fs::PermissionsExt;

fn token() -> String {
    format!("glpat-{}", "Zx81Qw92Er73Ty64Ui55")
}

fn gitgud(line: &str) -> (u16, String) {
    match line {
        "GET /user" => (200, r#"{"username":"alice","id":1}"#.into()),
        l if l.starts_with("GET /projects?") => (
            200,
            r#"[{"path_with_namespace":"alice/demo","visibility":"private","http_url_to_repo":"https://gitgud.io/alice/demo.git"}]"#.into(),
        ),
        _ => (404, r#"{"message":"404 Not Found"}"#.into()),
    }
}

/// Adds the repository of the test and `far.git` as its target, only with the window.
fn with_target(g: &mut Gui) {
    g.repository();
    g.open();
    g.go(Place::Repositories);
    let path = g.path("work").display().to_string();
    g.write("Path of the directory", &path);
    g.press("Add");
    g.press("Open");
    g.sees("There is no backup target");
    g.press("Add a backup target");
    g.write("Name", "far");
    let far = g.path("far.git").display().to_string();
    g.write("URL of an existing repository", &far);
    g.press("Add");
    g.sees("Never synchronised");
}

#[test]
fn a_token_login_is_stored_checked_and_ended() {
    isolated("a_token_login_is_stored_checked_and_ended", |mut g| {
        let (url, log) = service(gitgud);
        g.settings(&format!("[providers.gitgud]\nendpoint = \"{url}\"\n"));
        g.open();
        g.sees("GitGud: Login needed");
        g.press("GitGud: Login needed");
        g.press("Log in with a token");
        assert!(g.node(Role::Button, "Log in").disabled, "there is no token yet");
        g.write("Access token", &token());
        g.sees_not(&token());
        g.press("Log in");
        g.sees("Ready");
        g.sees("alice");
        g.sees_not(&token());
        assert_eq!(
            g.secrets.get("token:gitgud:default").unwrap().unwrap().expose(),
            token()
        );
        assert!(log.lock().unwrap().iter().any(|r| r.contains(&token())));

        g.press("Load the list");
        g.sees("alice/demo");

        g.press("Log out");
        g.sees("Log out?");
        assert!(
            g.secrets.get("token:gitgud:default").unwrap().is_some(),
            "nobody said yes"
        );
        g.press("Cancel");
        assert!(g.secrets.get("token:gitgud:default").unwrap().is_some());
        g.press("Log out");
        g.press("Log out");
        assert!(g.secrets.get("token:gitgud:default").unwrap().is_none());
        g.sees("Login needed");
    });
}

#[test]
fn a_refused_token_is_explained_and_not_kept() {
    isolated("a_refused_token_is_explained_and_not_kept", |mut g| {
        let (url, _) = service(|_| (401, r#"{"message":"401 Unauthorized"}"#.into()));
        g.settings(&format!("[providers.gitgud]\nendpoint = \"{url}\"\n"));
        g.open();
        g.go(Place::Account("gitgud"));
        g.press("Log in with a token");
        g.write("Access token", &token());
        g.press("Log in");
        g.sees("The login failed");
        g.sees_not(&token());
        assert!(g.secrets.get("token:gitgud:default").unwrap().is_none());
        g.press("Close");
        g.sees_not("The login failed");
    });
}

#[test]
fn an_official_program_gets_a_terminal() {
    isolated("an_official_program_gets_a_terminal", |mut g| {
        g.tool(
            "keybase",
            r#"in=$HOME/in; case "$1" in
              status) if [ -e "$in" ]; then echo '{"Username":"alice","LoggedIn":true}'; else echo '{"Username":"","LoggedIn":false}'; fi;;
              login) touch "$in";;
              version) echo 'Client: 6.7.2';; esac"#,
        );
        g.tool("git-remote-keybase", "true");
        g.settings("[providers.keybase]\nenabled = true\n");
        g.open();
        g.go(Place::Account("keybase"));
        g.press("Log in with the official program");
        g.press("Log in");
        g.sees("no terminal program was found");
        g.press("Close");
        // It runs what stands behind its own options.
        g.tool("foot", r#"echo "$*" > "$HOME/terminal"; exec "$@""#);
        g.press("Log in with the official program");
        g.press("Log in");
        let run = fs::read_to_string(g.path("home/terminal")).unwrap();
        assert!(run.trim_end().ends_with("keybase login"), "{run}");
        g.sees("alice");
    });
}

#[test]
fn a_provider_is_switched_on_after_its_remarks() {
    isolated("a_provider_is_switched_on_after_its_remarks", |mut g| {
        g.open();
        g.go(Place::Account("freenet"));
        g.touch(Role::Switch, "Use this provider");
        g.settle();
        g.sees("Switch this provider on?");
        let file = g.path("home/.config/gm/config.toml");
        let text = || fs::read_to_string(&file).unwrap_or_default();
        assert!(!text().contains("freenet"));
        g.press("Switch on");
        assert!(text().contains("[providers.freenet]\nenabled = true"), "{}", text());
        g.touch(Role::Switch, "Use this provider");
        g.settle();
        assert!(text().contains("[providers.freenet]\nenabled = false"), "{}", text());
    });
}

#[test]
fn a_target_is_added_synchronised_and_repaired() {
    isolated("a_target_is_added_synchronised_and_repaired", |mut g| {
        with_target(&mut g);
        g.press("Synchronise all");
        g.sees("Synchronised");
        let head = g.git("work", &["rev-parse", "main"]);
        assert_eq!(g.git("far.git", &["rev-parse", "main"]), head);
        g.press("Compare");
        g.sees("Now: In sync");

        // The target goes away, which has to be shown with its reason.
        fs::rename(g.path("far.git"), g.path("gone.git")).unwrap();
        let next = g.commit("b.txt", "two\n");
        g.git("work", &["push", "-q", "origin", "main"]);
        g.press("Synchronise all");
        g.sees("Failed");
        g.sees("Why it failed");
        fs::rename(g.path("gone.git"), g.path("far.git")).unwrap();
        g.press("Retry failed");
        g.sees_not("Why it failed");
        assert_eq!(g.git("far.git", &["rev-parse", "main"]), next);

        // The settings are those of the command line.
        g.touch(Role::Switch, "far: Follow every push");
        g.settle();
        let config = || fs::read_to_string(g.path("work/.git/gm/config.toml")).unwrap();
        assert!(config().contains("after_push = false"), "{}", config());
        let before = config();
        g.press("Remove from the settings");
        g.press("Cancel");
        assert_eq!(fs::read_to_string(g.path("work/.git/gm/config.toml")).unwrap(), before);
        g.press("Remove from the settings");
        g.press("Remove");
        g.sees("There is no backup target");
        assert_eq!(g.git("far.git", &["rev-parse", "main"]), next);
    });
}

#[test]
fn replaced_history_is_shown_and_restored() {
    isolated("replaced_history_is_shown_and_restored", |mut g| {
        with_target(&mut g);
        let old = g.commit("b.txt", "precious\n");
        g.git("work", &["push", "-q", "origin", "main"]);
        g.press("Synchronise all");
        g.git("work", &["reset", "-q", "--hard", "HEAD~1"]);
        g.commit("c.txt", "other\n");
        g.git("work", &["push", "-q", "--force", "origin", "main"]);
        g.git("work", &["reflog", "expire", "--expire=now", "--all"]);
        g.press("Synchronise all");
        g.go(Place::History);
        g.sees("Protected commits: 1");
        g.sees("Replaced history");
        g.press("Restore as a branch");
        g.write("Name of the branch", "saved");
        g.press("Restore");
        assert_eq!(g.git("work", &["rev-parse", "saved"]), old);

        // The whole target in a new directory.
        g.go(Place::Restore);
        g.press("Restore everything elsewhere");
        let form = Form::RestoreAll(gm_gui::ops::Source::Target("far".into(), None));
        assert_eq!(g.app().form.get_untracked(), Some(form));
        g.press("Restore");
        g.sees("Restored to");
        assert!(g.path("home/work-restored/c.txt").exists());
    });
}

#[test]
fn a_running_operation_can_be_stopped() {
    isolated("a_running_operation_can_be_stopped", |mut g| {
        with_target(&mut g);
        let hook = g.path("far.git/hooks/pre-receive");
        fs::write(&hook, "#!/bin/sh\ntouch started\nsleep 60\n").unwrap();
        fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
        g.touch(Role::Button, "Synchronise all");
        let begin = std::time::Instant::now();
        while !g.path("far.git/started").exists() {
            assert!(begin.elapsed().as_secs() < 30, "it did not start");
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        // The window goes on while it runs.
        g.ui.as_mut()
            .unwrap()
            .wait_for_images(std::time::Duration::from_millis(100));
        g.frame();
        g.sees("Sending");
        g.app().go(Place::Settings);
        g.frame();
        g.sees("Appearance");
        g.app().go(Place::Backups);
        g.frame();
        g.press("Stop");
        assert!(begin.elapsed().as_secs() < 40, "the operation was not stopped");
        assert!(g.app().jobs.with_untracked(Vec::is_empty));
        fs::remove_file(&hook).unwrap();
        g.press("Synchronise all");
        assert_eq!(
            g.git("far.git", &["rev-parse", "main"]),
            g.git("work", &["rev-parse", "main"])
        );
    });
}

#[test]
fn findings_are_accepted_one_by_one_and_withdrawn() {
    isolated("findings_are_accepted_one_by_one_and_withdrawn", |mut g| {
        let secret = format!("ghp_{}", "aB3dE5fG7hI9jK1mN3pQ5rS7tU9vW1xY3zA5");
        with_target(&mut g);
        g.commit("notes.txt", &format!("{secret}\n"));
        g.git("work", &["push", "-q", "origin", "main"]);
        g.press("Synchronise all");
        g.sees("1 possible secret(s) found");
        g.sees_not(&secret);
        assert!(g.git("far.git", &["for-each-ref"]).is_empty(), "nothing may be sent");

        g.go(Place::Scan);
        g.press("Run the scan");
        g.sees("notes.txt");
        g.sees("github-pat");
        g.sees_not(&secret);
        g.press("Accept as harmless");
        assert!(g.node(Role::Button, "Accept").disabled, "a reason is needed");
        g.write("Why it is no secret", "例としてのトークン");
        g.press("Accept");
        g.sees("例としてのトークン");
        g.sees("Nothing found");
        g.press("Withdraw");
        g.sees("Nothing was accepted");
    });
}

#[test]
fn the_backup_key_is_exported_only_after_an_explicit_yes() {
    isolated("the_backup_key_is_exported_only_after_an_explicit_yes", |mut g| {
        g.repository();
        g.open();
        let work = g.path("work");
        g.app().add_repository(work);
        g.settle();
        g.go(Place::Settings);
        g.press("Create the key");
        g.sees("Export the backup key");
        assert!(g.node(Role::Button, "Export").disabled);
        g.touch(
            Role::Checkbox,
            "I understand that whoever has this file can use the private key",
        );
        g.settle();
        g.press("Export");
        let file = g.path("home/gmulti-backup-key.txt");
        let text = fs::read_to_string(&file).unwrap();
        assert!(text.contains("AGE-SECRET-KEY"));
        assert_eq!(fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
        g.sees_not("AGE-SECRET-KEY");
        g.sees("A copy was exported");

        g.go(Place::Restore);
        g.press("Create now");
        g.press("Test the restore");
        g.sees("This backup can be restored");
    });
}

#[test]
fn theme_and_language_change_at_once_and_stay() {
    isolated("theme_and_language_change_at_once_and_stay", |mut g| {
        g.open();
        g.go(Place::Settings);
        let light = anti_webui_md3e::color_scheme().surface;
        let on = |g: &Gui, l: &str| {
            let tree = g.tree();
            let n = tree.nodes.iter().find(|n| n.label.as_deref() == Some(l)).unwrap();
            (n.id, n.role)
        };
        let press = |g: &mut Gui, l: &str| {
            let (_, role) = on(g, l);
            g.touch(role, l);
            g.settle();
        };
        press(&mut g, "Dark");
        assert_ne!(anti_webui_md3e::color_scheme().surface, light);
        press(&mut g, "日本語");
        g.sees("表示");
        g.sees_not("Appearance");
        g.go(Place::Account("gitmoap"));
        g.sees("トークンでログイン");
        g.sees("公開リポジトリには公開グループが必要です");
        let kept = fs::read_to_string(g.path("home/.config/gm/gui.toml")).unwrap();
        assert!(
            kept.contains("theme = \"dark\"") && kept.contains("language = \"ja\""),
            "{kept}"
        );
        assert!(
            !g.path("home/.config/gm/config.toml").exists(),
            "the settings of the core did not change"
        );
    });
}

#[test]
fn a_wrong_directory_is_explained_and_not_listed() {
    isolated("a_wrong_directory_is_explained_and_not_listed", |mut g| {
        g.open();
        g.go(Place::Repositories);
        g.write("Path of the directory", "~/設計");
        g.press("Add");
        g.sees("there is no directory");
        g.press("Close");
        fs::create_dir(g.path("home/設計")).unwrap();
        g.write("Path of the directory", "~/設計");
        g.press("Add");
        g.sees("This is no Git repository");
        g.press("Close");
        g.sees("There are no repositories yet");
    });
}

#[test]
fn the_checks_are_those_of_the_doctor() {
    isolated("the_checks_are_those_of_the_doctor", |mut g| {
        with_target(&mut g);
        g.go(Place::Doctor);
        g.press("Run the checks");
        for x in ["Credential store", "Local backup key", "Backup far", "GitHub"] {
            g.sees(x);
        }
    });
}

/// Whoever cannot see the window has to know every button, and no page may break in a small one.
#[test]
fn every_page_and_form_opens_and_names_its_buttons() {
    isolated("every_page_and_form_opens_and_names_its_buttons", |mut g| {
        g.size = (560, 600);
        g.repository();
        g.open();
        let work = g.path("work");
        g.app().add_repository(work);
        g.settle();
        let ids: Vec<&'static str> = g.app().backend.registry.0.iter().map(|p| p.descriptor().id).collect();
        let check = |g: &Gui, at: &str| {
            for n in &g.tree().nodes {
                let control = [
                    Role::Button,
                    Role::ToggleButton,
                    Role::Switch,
                    Role::Checkbox,
                    Role::TextInput,
                ];
                if control.contains(&n.role) {
                    assert!(n.label.as_ref().is_some_and(|l| !l.is_empty()), "{at}: {n:?}");
                }
            }
        };
        use Place::*;
        for p in [
            Accounts,
            Repositories,
            Backups,
            Restore,
            Scan,
            History,
            Doctor,
            Settings,
        ] {
            g.app().go(p.clone());
            g.frame();
            check(&g, &format!("{p:?}"));
        }
        for id in ids {
            g.app().go(Account(id));
            g.frame();
            check(&g, id);
            for f in [
                Form::Token(id),
                Form::Unlock(id),
                Form::NewIdentity(id),
                Form::ImportIdentity(id),
                Form::ExportIdentity(id),
                Form::NewRepository(id),
            ] {
                let name = format!("{f:?}");
                g.app().form.set(Some(f));
                g.frame();
                check(&g, &name);
                g.press("Cancel");
                assert!(g.app().form.get_untracked().is_none(), "{name}");
            }
        }
    });
}

/// Git starts the program of the window for a token.
#[test]
fn the_program_answers_git_and_ends_without_a_screen() {
    isolated("the_program_answers_git_and_ends_without_a_screen", |g| {
        let run = |args: &[&str]| {
            std::process::Command::new(env!("CARGO_BIN_EXE_gmulti-gui"))
                .args(args)
                .output()
                .unwrap()
        };
        let version = run(&["--version"]);
        assert!(String::from_utf8_lossy(&version.stdout).starts_with("gmulti-gui 0."));
        assert_eq!(run(&["push"]).status.code(), Some(2));
        // There is no credential store here, which is told to Git and not shown in a window.
        let asked = run(&["git-credential", "gitgud", "get"]);
        assert!(asked.stdout.is_empty());
        assert!(run(&["git-credential", "unknown", "get"]).stdout.is_empty());

        fs::create_dir_all(g.path("home/.radicle/bin")).unwrap();
        let begin = std::time::Instant::now();
        let shown = run(&[]);
        assert!(!shown.status.success() && begin.elapsed().as_secs() < 30);
        assert!(
            String::from_utf8_lossy(&shown.stderr).contains("could not be opened"),
            "{shown:?}"
        );
    });
}
