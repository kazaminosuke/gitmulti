//! Presses the buttons of the window and looks at what the core did.

mod common;

use anti_webui::prelude::{Color, Role};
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
    g.press("Add a repository");
    g.write("Path of the directory", &path);
    g.press("Add");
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
        g.app().add_repositories(vec![work]);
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
        g.press("Add a repository");
        g.write("Path of the directory", "~/設計");
        g.press("Add");
        g.sees("there is no such directory");
        g.press("Close");
        fs::create_dir(g.path("home/設計")).unwrap();
        g.press("Add a repository");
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
        common::demo(&g);
        g.open();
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
            Storage,
            Remote("drive".into()),
            Remote("drive-crypt".into()),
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

/// The command and the window share the key that was unlocked once, without a terminal.
#[test]
fn a_locked_key_is_opened_and_the_node_runs() {
    isolated("a_locked_key_is_opened_and_the_node_runs", |mut g| {
        g.radicle();
        g.settings("[providers.radicle]\nenabled = true\n");
        g.open();
        g.go(Place::Account("radicle"));
        g.sees("a passphrase protects it, and no SSH agent runs");
        assert!(!g.path("run/gmulti/ssh-agent").exists(), "looking starts no agent");

        g.press("Unlock the key");
        g.write("Passphrase", "wrong-phrase");
        g.press("Unlock");
        g.sees("The login failed");
        g.sees("invalid passphrase");
        g.sees_not("wrong-phrase");
        // The dialog leads back to where it can be corrected.
        g.press("Unlock the key");
        g.write("Passphrase", "open-sesame");
        assert!(g.path("home/node").metadata().is_err());
        g.press("Unlock");
        g.sees("unlocked in the SSH agent");
        g.sees("Running");
        g.sees_not("open-sesame");
        assert!(g.path("home/node").exists());

        g.press("Stop the node");
        g.sees("Stopped");
        g.press("Start the node");
        g.write("Passphrase of the key", "open-sesame");
        g.press("Start");
        g.sees("Running");

        // `rad` of the test writes it for ssh-add; the program itself keeps it nowhere.
        fs::remove_file(g.path("home/ask")).unwrap();
        for dir in ["home", "run"] {
            let found = std::process::Command::new("grep")
                .args(["-rIl", "--devices=skip", "open-sesame"])
                .arg(g.path(dir))
                .output()
                .unwrap();
            assert!(found.stdout.is_empty(), "{found:?}");
        }
    });
}

#[test]
fn storage_is_added_encrypted_saved_and_removed() {
    isolated("storage_is_added_encrypted_saved_and_removed", |mut g| {
        g.rclone();
        g.open();
        g.go(Place::Storage);
        g.sees("There is no storage yet");
        g.press("Add a storage");
        g.sees("Tier 1 · Core");
        g.sees_not("Encrypt/Decrypt a remote");
        g.write("Search the types", "google");
        g.sees_not("SSH/SFTP");
        g.press("Google Drive");
        g.sees("You need a client ID of your own");
        assert!(g.node(Role::Button, "Add").disabled, "an ID is needed");
        g.write("Client ID", "id.apps.example.invalid");
        g.write("Client secret", "hidden-client-secret");
        // rclone waits for the browser, and the page is shown in case none opened.
        g.press_until("Add", "http://127.0.0.1:53682/auth");
        fs::write(g.path("home/logged-in"), "").unwrap();
        g.settle();
        g.sees("Logged in");
        g.sees("Plain remote");
        g.sees_not("hidden-client-secret");

        g.press("Make an encrypted remote");
        g.press("Create");
        g.sees("Save a copy of the keys?");
        g.press("Export");
        g.write("Passphrase (10 characters or more, advised)", "four random words here");
        g.touch(
            Role::Checkbox,
            "I understand that whoever has this file can use the private key",
        );
        g.settle();
        g.press("Export");
        g.sees("Copy exists");
        g.sees("Encrypted remote");
        let copy = fs::read(g.path("home/gmulti-rclone-keys.age")).unwrap();
        assert!(copy.starts_with(b"age-encryption.org/v1\n-> scrypt "), "{copy:?}");
        g.sees("rclone-bundle://drive-crypt/");
        g.press("Check now");
        g.sees("can be read");

        // Some services ask for more after the login.
        g.press("Add a storage");
        g.press("Microsoft OneDrive");
        g.press("Add");
        g.sees("rclone has a question");
        g.press("sharepoint");
        g.press("Next");
        g.sees("Storage: onedrive");
        let conf = fs::read_to_string(g.path("home/.config/rclone/rclone.conf")).unwrap();
        assert!(conf.contains(r#""drive_type": "sharepoint""#), "{conf}");

        // What others stand on stays.
        g.go(Place::Remote("drive".into()));
        g.press("Remove the settings");
        g.sees("the remote drive-crypt stands on top of this one");
        g.press("Close");
        g.go(Place::Remote("drive-crypt".into()));
        g.press("Remove the settings");
        assert!(g.node(Role::Button, "Remove").disabled, "the name has to be typed");
        g.write("Type the name to confirm", "drive-crypt");
        g.press("Remove");
        g.sees("the settings are removed");
        assert!(g.all(Role::Button, "Storage: drive-crypt").is_empty());
        assert!(!g.all(Role::Button, "Storage: drive").is_empty());
    });
}

#[test]
fn repositories_of_the_command_appear_and_others_are_found() {
    isolated("repositories_of_the_command_appear_and_others_are_found", |mut g| {
        g.repository();
        for dir in ["home/develop/one", "home/develop/two", "home/もう一つ"] {
            fs::create_dir_all(g.path(dir)).unwrap();
            g.git(dir, &["init", "-q"]);
        }
        let paths = gm_core::paths::Paths::from_env().unwrap();
        // As the command does when it works in one.
        gm_core::known::add(&paths, &[g.path("work")]).unwrap();
        g.open();
        g.go(Place::Repositories);
        g.sees("Open: work");
        // One more while the window is open.
        gm_core::known::add(&paths, &[g.path("home/develop/one")]).unwrap();
        g.refocus();
        g.sees("Open: one");

        g.press("Add a repository");
        g.press("Look on this computer");
        g.sees("~/develop/two");
        g.sees_not("~/develop/one\nAdd");
        g.press("Cancel");
        g.drop_files(&[g.path("home/develop/two"), g.path("home/もう一つ")]);
        g.sees("Open: two");
        g.sees("Open: もう一つ");
        let listed: Vec<_> = gm_core::known::list(&paths)
            .unwrap()
            .into_iter()
            .map(|k| k.path)
            .collect();
        assert_eq!(listed.len(), 4, "the command sees them too: {listed:?}");

        g.press("Open: one");
        g.press("Remove from the list");
        g.press("Remove");
        assert!(g.path("home/develop/one/.git").exists());
        g.sees_not("Open: one");
    });
}

#[test]
fn the_layout_follows_the_width() {
    isolated("the_layout_follows_the_width", |mut g| {
        g.size = (560, 800);
        g.open();
        g.go(Place::Account("radicle"));
        // One page at a time, with the way back to the left of the title.
        let (back, title) = (
            g.node(Role::Button, "Back to the list").bounds,
            g.node(Role::Heading, "Radicle").bounds,
        );
        assert!(
            back.x + back.width <= title.x && back.y < title.y + title.height,
            "{back:?} {title:?}"
        );
        assert!(g.all(Role::Button, "GitHub: Official program needed").is_empty());
        g.press("Back to the list");
        assert_eq!(g.app().place.get_untracked(), Place::Accounts);
        assert!(g.all(Role::Heading, "Radicle").is_empty());

        // The list stays next to the page.
        g.resize(1200, 800);
        g.go(Place::Account("radicle"));
        assert!(g.all(Role::Button, "Back to the list").is_empty());
        let (list, page) = (
            g.node(Role::Heading, "Accounts").bounds,
            g.node(Role::Heading, "Radicle").bounds,
        );
        assert!(list.x < page.x, "{list:?} {page:?}");

        // Nothing stays empty on one side only.
        g.resize(2560, 1400);
        g.go(Place::Settings);
        let title = g.node(Role::Heading, "Settings").bounds;
        let (left, right) = (
            g.node(Role::Heading, "Appearance").bounds,
            g.node(Role::Heading, "Files").bounds,
        );
        assert!(left.x < right.x, "two columns: {left:?} {right:?}");
        let area = 2560.0 - title.x;
        assert!(title.x > 500.0 && area > 1240.0, "the page is in the middle: {title:?}");
    });
}

#[test]
fn dialogs_follow_the_size_of_the_window() {
    isolated("dialogs_follow_the_size_of_the_window", |mut g| {
        g.rclone();
        g.size = (560, 480);
        g.open();
        g.go(Place::Storage);
        g.press("Add a storage");
        g.press("Google Drive");
        // From the heading on the left to the button on the right, which is always in reach.
        let extent = |g: &Gui| {
            let (w, h) = (g.size.0 as f32, g.size.1 as f32);
            let (start, end) = (
                g.node(Role::Heading, "Google Drive").bounds,
                g.node(Role::Button, "Add").bounds,
            );
            assert!(start.x > 0.0 && start.y > 0.0, "{start:?}");
            assert!(end.x + end.width < w && end.y + end.height < h, "{end:?} in {w}x{h}");
            end.x + end.width - start.x
        };
        let beside = |g: &Gui| {
            let (id, secret) = (
                g.node(Role::TextInput, "Client ID").bounds,
                g.node(Role::TextInput, "Client secret").bounds,
            );
            id.x + id.width < secret.x
        };
        let narrow = extent(&g);
        assert!(!beside(&g), "one field below the other");
        g.resize(1280, 800);
        let middle = extent(&g);
        assert!(beside(&g), "two fields next to each other");
        g.resize(1920, 1080);
        let wide = extent(&g);
        assert!(
            narrow > 400.0 && middle > 800.0 && wide > middle + 150.0,
            "{narrow} {middle} {wide}"
        );
    });
}

#[test]
fn the_colour_is_chosen_apart_from_the_theme() {
    isolated("the_colour_is_chosen_apart_from_the_theme", |mut g| {
        g.open();
        g.go(Place::Settings);
        let own = anti_webui_md3e::color_scheme().primary;
        let press = |g: &mut Gui, l: &str| {
            let tree = g.tree();
            let role = tree.nodes.iter().find(|n| n.label.as_deref() == Some(l)).unwrap().role;
            g.touch(role, l);
            g.settle();
        };
        g.touch(Role::ToggleButton, "Purple");
        g.settle();
        let purple = anti_webui_md3e::color_scheme().primary;
        assert_ne!(own, purple);
        let kept = |g: &Gui| fs::read_to_string(g.path("home/.config/gm/gui.toml")).unwrap();
        assert!(
            kept(&g).contains("accent = \"#6750a4\"") && !kept(&g).contains("theme = \"dark\""),
            "{}",
            kept(&g)
        );
        g.sees("#6750a4");
        press(&mut g, "Dark");
        g.touch(Role::ToggleButton, "Black");
        g.settle();
        assert_eq!(
            anti_webui_md3e::color_scheme().surface,
            Color::from_rgb(0x000000),
            "really black"
        );
        press(&mut g, "Light");
        g.touch(Role::ToggleButton, "The colour of GitMulti");
        g.settle();
        assert_eq!(anti_webui_md3e::color_scheme().primary, own);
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
