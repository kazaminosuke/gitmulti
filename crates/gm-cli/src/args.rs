//! Command-line definition. The help text is the reference for people and agents.

use clap::{Args, Parser, Subcommand, ValueEnum};
use gm_core::config::Visibility;
use std::path::PathBuf;

#[derive(Debug, Parser)]
#[command(
    name = "gmulti",
    version,
    about = "One Git workflow for many hosting services, with protected pushes and independent backups",
    long_about = "GitMulti runs the system's Git and adds what Git does not do: it scans everything a push would \
send for secrets, saves commits before they are replaced, copies the primary repository to independent backup targets, \
and restores from them. `gm` is an optional short name for the same program.\n\nCommands with the same name as a Git command accept Git's options.",
    after_long_help = EXIT_CODES,
    subcommand_required = true,
    arg_required_else_help = true
)]
pub struct Cli {
    #[command(flatten)]
    pub global: Global,
    #[command(subcommand)]
    pub command: Command,
}

const EXIT_CODES: &str = "Exit codes:
  0  success
  1  the operation failed (Git, an external tool, a backup or a refused request)
  2  wrong usage, configuration or URL
  3  authentication or credential store problem
  4  confirmation required: review `error.details.plan`, then repeat with --confirm <plan id>
  5  secrets found, or history that was purged earlier
  6  the secret scan could not run
  7  another gm process holds the lock, or the remote changed
  8  network problem, timeout or rate limit (safe to retry)
  9  the provider is disabled or does not support the operation
 10  a size limit of the provider
 11  partial failure: the main change succeeded, something else did not
 12  the visibility policy refused to send private data
 13  a required program is missing
 14  not found, or not a Git repository

With --json, standard output holds one document: {schema, command, ok, data, warnings, error}.
`error.code` is stable; messages may change. GitMulti never asks questions with --json or --non-interactive.
Without --json, the commands init, clone, add, commit, pull, fetch, status, branch, remote and log end with Git's own
exit code when Git was started.";

#[derive(Debug, Args, Clone)]
pub struct Global {
    /// Print one JSON document on standard output
    #[arg(long, global = true)]
    pub json: bool,
    /// Never ask questions. Confirmations are still required and must be given with --confirm
    #[arg(long, global = true, env = "GM_NON_INTERACTIVE", value_parser = clap::builder::FalseyValueParser::new(), action = clap::ArgAction::SetTrue)]
    pub non_interactive: bool,
    /// Show what would happen without changing anything
    #[arg(long, global = true)]
    pub dry_run: bool,
    /// Run as if gm was started in this directory. Goes before the command, as in Git
    #[arg(short = 'C', value_name = "PATH")]
    pub directory: Option<PathBuf>,
    /// Print more diagnostics on standard error (repeat for more)
    #[arg(short, long, action = clap::ArgAction::Count)]
    pub verbose: u8,
}

/// Arguments that go to Git unchanged.
#[derive(Debug, Args, Clone, Default)]
pub struct GitArgs {
    /// Options and arguments for the Git command of the same name
    #[arg(trailing_var_arg = true, allow_hyphen_values = true, value_name = "GIT ARGUMENTS")]
    pub args: Vec<String>,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Create a Git repository (git init)
    #[command(disable_help_flag = true)]
    Init(GitArgs),
    /// Clone a repository after checking its URL and provider (git clone)
    #[command(disable_help_flag = true)]
    Clone(GitArgs),
    /// Add file contents to the index (git add)
    #[command(disable_help_flag = true)]
    Add(GitArgs),
    /// Record changes (git commit)
    #[command(disable_help_flag = true)]
    Commit(GitArgs),
    /// Scan, protect and push commits, then synchronise the backups
    Push(PushArgs),
    /// Fetch and integrate changes (git pull)
    #[command(disable_help_flag = true)]
    Pull(GitArgs),
    /// Download objects and refs (git fetch)
    #[command(disable_help_flag = true)]
    Fetch(GitArgs),
    /// Show the working tree status (git status)
    #[command(disable_help_flag = true)]
    Status(GitArgs),
    /// List, create or delete local branches (git branch)
    #[command(disable_help_flag = true)]
    Branch(GitArgs),
    /// Manage remotes (git remote); new URLs are checked
    #[command(disable_help_flag = true)]
    Remote(GitArgs),
    /// Show commits (git log)
    #[command(disable_help_flag = true)]
    Log(GitArgs),
    /// Copy the primary remote to every backup target
    Sync(SyncArgs),
    /// Restore replaced or lost commits; without gm's options, run git restore
    Restore(RestoreArgs),
    /// Show what gm did to remotes in this repository
    History {
        #[command(subcommand)]
        command: Option<HistoryCommand>,
        /// Number of operations to show
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
    /// Read and change gm's settings (not Git's)
    #[command(subcommand)]
    Config(ConfigCommand),
    /// Log in, log out and check credentials
    #[command(subcommand)]
    Auth(AuthCommand),
    /// Show and select accounts and identities
    #[command(subcommand)]
    Account(AccountCommand),
    /// Create, list and inspect repositories on a provider
    #[command(subcommand)]
    Repo(RepoCommand),
    /// Show, enable and check providers
    #[command(subcommand)]
    Provider(ProviderCommand),
    /// Add, encrypt and check the storage that rclone keeps backups on
    #[command(subcommand)]
    Storage(StorageCommand),
    /// Manage backup targets and encrypted local backups
    #[command(subcommand)]
    Backup(BackupCommand),
    /// Replace a lost primary repository
    #[command(subcommand)]
    Primary(PrimaryCommand),
    /// Check the installation and this repository
    Doctor {
        /// Also contact the enabled providers
        #[arg(long)]
        online: bool,
    },
    /// Look for secrets in commits
    Scan(ScanArgs),
    /// Archive public open source in Software Heritage (off by default, always manual)
    #[command(subcommand)]
    Archive(ArchiveCommand),
    /// Credential helper that Git calls. Not for direct use
    #[command(hide = true, name = "git-credential")]
    GitCredential { provider: String, action: String },
}

#[derive(Debug, Clone, Copy, ValueEnum, PartialEq, Eq)]
pub enum Rescue {
    /// Save replaced commits in a branch on the remote and in this clone
    Remote,
    /// Save replaced commits only in this clone
    Local,
}

#[derive(Debug, Args)]
#[command(
    after_help = "Replacing or deleting remote commits needs confirmation. gm prints a plan ID; repeat the command \
with --confirm <plan id>. The ID is valid only while the remote and local refs stay the same.\n\nExamples:\n  \
gm push\n  gm push -u origin main\n  gm push --force-with-lease origin topic --json\n  \
gm push origin --delete old-branch --confirm 1f2e3d4c5b6a7988"
)]
pub struct PushArgs {
    /// Remote, backup target or URL
    pub repository: Option<String>,
    /// What to push, as in Git
    #[arg(allow_hyphen_values = false)]
    pub refspec: Vec<String>,
    /// Allow replacing remote commits. gm still uses a lease on the state it saw
    #[arg(short, long)]
    pub force: bool,
    /// Replace remote commits only if the remote is in the expected state
    #[arg(long, value_name = "REF[:EXPECT]", num_args = 0..=1, require_equals = true, default_missing_value = "")]
    pub force_with_lease: Vec<String>,
    /// Delete the named remote refs
    #[arg(short, long)]
    pub delete: bool,
    /// Push all branches
    #[arg(long, visible_alias = "branches", conflicts_with_all = ["delete", "refspec"])]
    pub all: bool,
    /// Push all tags
    #[arg(long, conflicts_with = "delete")]
    pub tags: bool,
    /// Also push annotated tags that point to pushed commits
    #[arg(long)]
    pub follow_tags: bool,
    /// Remember the remote branch as upstream
    #[arg(short = 'u', long)]
    pub set_upstream: bool,
    /// Skip the repository's pre-push hook. gm's own checks always run
    #[arg(long)]
    pub no_verify: bool,
    /// Update all refs or none, if the server supports it
    #[arg(long)]
    pub atomic: bool,
    /// Send an option to the server
    #[arg(short = 'o', long = "push-option", value_name = "OPTION")]
    pub push_options: Vec<String>,
    /// Accept the plan with this ID
    #[arg(long, value_name = "PLAN ID")]
    pub confirm: Option<String>,
    /// Where to keep commits that this push replaces
    #[arg(long, value_enum, default_value_t = Rescue::Remote, conflicts_with = "purge_sensitive")]
    pub rescue: Rescue,
    /// Remove history that contains secrets: makes an encrypted local backup, creates no rescue refs,
    /// and blocks the old commits from later pushes
    #[arg(long)]
    pub purge_sensitive: bool,
    /// Accept sending a private repository to a destination that is not private
    #[arg(long)]
    pub allow_public: bool,
    /// Same as --dry-run
    #[arg(short = 'n')]
    pub short_dry_run: bool,
    /// Do not synchronise the backup targets afterwards
    #[arg(long)]
    pub no_sync: bool,
}

#[derive(Debug, Args)]
pub struct SyncArgs {
    /// Targets to synchronise (default: all enabled targets)
    pub targets: Vec<String>,
    /// Only targets whose last synchronisation failed or never finished
    #[arg(long)]
    pub retry_failed: bool,
    /// Compare the recorded state with the real remote refs, without changing anything
    #[arg(long, conflicts_with = "retry_failed")]
    pub status: bool,
    /// With --status: show only what gm recorded, without network access
    #[arg(long, requires = "status")]
    pub offline: bool,
    /// Like --status, and also get each copy from outside of this computer into an empty directory and compare it.
    /// Takes as long as a clone of each target
    #[arg(long, conflicts_with_all = ["retry_failed", "offline"])]
    pub verify: bool,
}

#[derive(Debug, Args)]
#[command(
    after_help = "gm restores into a new local branch or a new directory and never changes the primary remote.\n\n\
Examples:\n  gm restore --op op-20260101T000000Z-1a2b3c4d\n  gm restore --from-backup bk-... --ref main --branch rescued\n  \
gm restore --from-remote my-backup --ref main\n  gm restore --from-remote rclone-bundle://enc/project --to ./project\n  \
gm restore --from-remote https://example.com/me/project.git --to ./project\n  \
gm restore --staged file.txt        (git restore)"
)]
pub struct RestoreArgs {
    /// Restore commits that this operation replaced
    #[arg(long, value_name = "OPERATION", group = "source")]
    pub op: Option<String>,
    /// Restore from an encrypted local backup of this repository
    #[arg(long, value_name = "BACKUP", group = "source")]
    pub from_backup: Option<String>,
    /// Restore from a backup file, for example when the original clone is gone (needs --to)
    #[arg(long, value_name = "FILE", group = "source", requires = "to")]
    pub from_file: Option<PathBuf>,
    /// Restore from a remote, a backup target or a URL
    #[arg(long, value_name = "REMOTE", group = "source")]
    pub from_remote: Option<String>,
    /// With --from-remote and storage of rclone: list the versions that are still there
    #[arg(long, requires = "from_remote", conflicts_with_all = ["to", "reference", "branch", "at_version"])]
    pub versions: bool,
    /// An older version from that list, for example from before a forced push (needs --to)
    #[arg(long, value_name = "FILE", requires_all = ["from_remote", "to"])]
    pub at_version: Option<String>,
    /// Ref to restore
    #[arg(long = "ref", value_name = "REF")]
    pub reference: Option<String>,
    /// Name of the new local branch
    #[arg(long)]
    pub branch: Option<String>,
    /// Restore everything into this new directory
    #[arg(long, value_name = "DIRECTORY")]
    pub to: Option<PathBuf>,
    /// age identity file, if the key is not in the credential store
    #[arg(long, value_name = "FILE")]
    pub identity_file: Option<PathBuf>,
    /// Options and paths for git restore
    #[arg(trailing_var_arg = true, allow_hyphen_values = true, value_name = "GIT ARGUMENTS")]
    pub git: Vec<String>,
}

#[derive(Debug, Subcommand)]
pub enum HistoryCommand {
    /// Show one operation in full
    Show { id: String },
    /// List what was purged and is blocked from later pushes
    Purged,
    /// Allow purged content again, after you checked that it is not sensitive
    Release {
        /// A purge operation, or one commit or file object
        id: String,
        #[arg(long)]
        reason: String,
    },
}

#[derive(Debug, Args, Clone)]
pub struct Scope {
    /// Use the settings of the user instead of this repository
    #[arg(long)]
    pub global: bool,
}

#[derive(Debug, Subcommand)]
pub enum ConfigCommand {
    /// Show all settings
    List(Scope),
    /// Show one setting
    Get {
        key: String,
        #[command(flatten)]
        scope: Scope,
    },
    /// Change one setting
    Set {
        key: String,
        #[arg(required = true)]
        values: Vec<String>,
        #[command(flatten)]
        scope: Scope,
    },
    /// Return one setting to its default
    Unset {
        key: String,
        #[command(flatten)]
        scope: Scope,
    },
    /// Show where gm keeps its files
    Path,
    /// Take providers that gm no longer supports out of the settings. Keeps a copy of each changed
    /// file, turns their backup targets off and deletes no repository, key or token
    Migrate,
    /// Write the settings to a new file. Credentials are never included
    Export {
        file: PathBuf,
        #[command(flatten)]
        scope: Scope,
    },
    /// Replace the settings with an exported file. The old file is kept as a copy
    Import {
        file: PathBuf,
        #[command(flatten)]
        scope: Scope,
    },
}

#[derive(Debug, Subcommand)]
pub enum AuthCommand {
    /// Show whether credentials work
    Status { provider: Option<String> },
    /// Store a token, or start the official tool's login
    Login {
        provider: String,
        /// Read the token from standard input
        #[arg(long, conflicts_with = "passphrase_stdin")]
        token_stdin: bool,
        /// Unlock the key of an identity with the passphrase from standard input (Radicle)
        #[arg(long)]
        passphrase_stdin: bool,
        /// Account name for the login. Some services use it as the user name
        #[arg(long)]
        account: Option<String>,
    },
    /// Remove gm's token, or end the session of the official tool. Private identity keys stay
    Logout { provider: String },
}

#[derive(Debug, Subcommand)]
pub enum AccountCommand {
    /// List public account names and identities (npub, DID, user name)
    List { provider: Option<String> },
    /// Select which stored account gm uses for a provider
    Use { provider: String, account: String },
    /// Create a new identity on networks where a key is the account. Never replaces one
    Create {
        provider: String,
        /// Name for the identity. Many networks publish it
        #[arg(long)]
        name: Option<String>,
        /// Email address, for networks that write one into the identity. It is public
        #[arg(long)]
        email: Option<String>,
        /// Read a passphrase that protects the key from standard input
        #[arg(long)]
        passphrase_stdin: bool,
    },
    /// Take over an identity from a file that `gm account export` or the official tool wrote. Never replaces one
    Import {
        provider: String,
        #[arg(long, value_name = "FILE")]
        from: PathBuf,
        /// Name under which the tool stores the identity
        #[arg(long)]
        name: Option<String>,
        /// Read the passphrase of the file from standard input
        #[arg(long)]
        passphrase_stdin: bool,
    },
    /// Write a private identity to a new file. The file is a secret
    Export {
        provider: String,
        #[arg(long, value_name = "FILE")]
        to: PathBuf,
        /// Confirm that the private key may be written to disk
        #[arg(long)]
        confirm_secret_export: bool,
        /// Read a passphrase for the file from standard input. Some tools export only encrypted keys
        #[arg(long)]
        passphrase_stdin: bool,
    },
}

#[derive(Debug, Args, Clone, Copy)]
#[group(multiple = false)]
pub struct VisibilityFlags {
    #[arg(long)]
    pub private: bool,
    #[arg(long)]
    pub public: bool,
    /// Readable by everyone who has the link
    #[arg(long)]
    pub unlisted: bool,
}

impl VisibilityFlags {
    pub fn get(self) -> Option<Visibility> {
        if self.private {
            Some(Visibility::Private)
        } else if self.public {
            Some(Visibility::Public)
        } else if self.unlisted {
            Some(Visibility::Unlisted)
        } else {
            None
        }
    }
}

#[derive(Debug, Subcommand)]
pub enum RepoCommand {
    /// Create a repository on a provider. Private unless you say otherwise
    Create {
        /// NAME or OWNER/NAME
        name: String,
        #[arg(long)]
        provider: Option<String>,
        #[command(flatten)]
        visibility: VisibilityFlags,
        #[arg(long)]
        description: Option<String>,
        /// Add the new repository as a Git remote with this name
        #[arg(long, value_name = "NAME", conflicts_with = "backup")]
        remote: Option<String>,
        /// Add the new repository as a backup target with this name
        #[arg(long, value_name = "NAME")]
        backup: Option<String>,
    },
    /// List your repositories on a provider
    List {
        #[arg(long)]
        provider: Option<String>,
        #[arg(long, default_value_t = 100)]
        limit: usize,
    },
    /// List the repositories on this computer that gm works with. The window shows the same list
    Known,
    /// Add repositories on this computer to the list
    Register {
        /// Default: the current directory
        paths: Vec<PathBuf>,
    },
    /// Take a repository off the list. Nothing in it changes
    Forget { path: PathBuf },
    /// Look for repositories below a directory
    Discover {
        /// Default: your home directory
        directory: Option<PathBuf>,
        /// Add those that gm has already used to the list
        #[arg(long)]
        register: bool,
    },
    /// Show visibility, size and default branch
    Info {
        /// NAME, OWNER/NAME, a remote, or a URL (default: the primary remote)
        name: Option<String>,
        #[arg(long)]
        provider: Option<String>,
    },
}

#[derive(Debug, Subcommand)]
pub enum ProviderCommand {
    /// List providers, what gm can do with each one and how that was tested
    List,
    /// Show every feature with its state, the tests, limits and warnings
    Info { provider: String },
    /// Allow gm to use a provider
    Enable { provider: String },
    /// Stop gm from using a provider. Nothing is deleted
    Disable { provider: String },
    /// Show what is missing before a provider works, and how to get it. Changes nothing
    Setup {
        /// Default: every enabled provider
        provider: Option<String>,
        /// Also ask the service whether the login works
        #[arg(long)]
        online: bool,
    },
    /// Test a provider with the real service, in a repository that exists only for this test
    ///
    /// gm pushes, clones, replaces and deletes in the repository that you name, and nowhere else. It refuses a
    /// repository that has any other content. One repository is enough: every run uses it again.
    #[command(
        after_help = "Examples:\n  gm provider verify gitgud --create gmulti-verify\n  gm provider verify generic --repo ssh://me@example.org/~/gmulti-verify.git"
    )]
    Verify {
        provider: String,
        /// An empty repository, or the one of an earlier test
        #[arg(
            long,
            value_name = "URL",
            required_unless_present = "create",
            conflicts_with = "create"
        )]
        repo: Option<String>,
        /// Create the test repository, or use it again if it exists
        #[arg(long, value_name = "NAME")]
        create: Option<String>,
        #[command(flatten)]
        visibility: VisibilityFlags,
        /// Sign the test commits with your own name and email, for services that refuse unknown ones
        #[arg(long)]
        own_identity: bool,
    },
    /// Like `setup --online` for one provider, but fails when something is missing
    Check { provider: String },
    /// Show, start or stop the program that connects this computer to a network such as Radicle
    Node {
        provider: String,
        #[arg(value_enum, default_value_t = NodeAction::Status)]
        action: NodeAction,
        /// Read the passphrase of the key from standard input
        #[arg(long)]
        passphrase_stdin: bool,
    },
}

#[derive(Debug, Clone, Copy, ValueEnum, PartialEq, Eq)]
pub enum NodeAction {
    Status,
    Start,
    Stop,
}

#[derive(Debug, Subcommand)]
pub enum StorageCommand {
    /// List the configured storage, with what is encrypted and which logins are missing
    List,
    /// List the storage types of the installed rclone with their support tier
    Kinds {
        /// Only this type, with its fields
        name: Option<String>,
    },
    /// Add a storage. rclone opens the browser for a login
    #[command(
        after_help = "Examples:\n  gm storage add usb local\n  gm storage add mydrive drive --set client_id=<your ID> --set scope=drive.file\n  \
printf 'pass=%s\\n' \"$PASSWORD\" | gm storage add nas sftp --set host=nas.local --set user=me --fields-stdin"
    )]
    Add {
        /// A new name, for example mydrive
        name: String,
        /// The type, as `gm storage kinds` prints it
        kind: String,
        /// A field that is no secret
        #[arg(long = "set", value_name = "FIELD=VALUE")]
        set: Vec<String>,
        /// Read more fields, such as passwords, as lines `field=value` from standard input
        #[arg(long)]
        fields_stdin: bool,
        /// Use the client ID that all users of rclone share for Google Drive. It is being retired
        #[arg(long)]
        shared_client: bool,
    },
    /// Put an encrypted remote (crypt) on top of a storage. Use this one for private repositories
    Encrypt {
        /// A new name for the encrypted remote
        name: String,
        /// The storage that keeps the encrypted files
        #[arg(long, value_name = "STORAGE")]
        on: String,
        /// Directory of the encrypted files. For a storage of type local a complete path
        #[arg(long, default_value = "gitmulti")]
        dir: String,
        /// Read a password of your own from standard input. Otherwise gm makes a random one
        #[arg(long)]
        password_stdin: bool,
    },
    /// Log in to a storage again with the browser
    Connect { name: String },
    /// Check whether a storage can be read
    Check { name: String },
    /// Remove the settings of a storage. Stored files stay, but an encrypted one loses its keys
    Remove {
        name: String,
        /// Repeat the name to confirm
        #[arg(long, value_name = "NAME")]
        confirm: Option<String>,
    },
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum Declared {
    Public,
    Unlisted,
    Private,
}
impl From<Declared> for Visibility {
    fn from(d: Declared) -> Self {
        match d {
            Declared::Public => Self::Public,
            Declared::Unlisted => Self::Unlisted,
            Declared::Private => Self::Private,
        }
    }
}

#[derive(Debug, Subcommand)]
pub enum PrimaryCommand {
    /// Copy every branch and tag of a backup to the primary remote, which must be new and empty
    #[command(
        after_help = "First create an empty repository and point the primary remote to it:\n  gm remote set-url origin <new URL>\n  \
gm primary rebuild --from <backup> --dry-run\n  gm primary rebuild --from <backup>\n\nThe command only adds refs. It never replaces or deletes any."
    )]
    Rebuild {
        /// A backup target or the URL of a backup
        #[arg(long, value_name = "BACKUP")]
        from: String,
        /// Accept sending a private repository to a new primary that is not private
        #[arg(long)]
        allow_public: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum BackupCommand {
    /// Add a repository that receives a copy of the primary
    Add {
        name: String,
        /// Existing, empty repository, or rclone-bundle://<rclone remote>/<path>
        url: String,
        #[arg(long)]
        provider: Option<String>,
        /// Declared visibility, used when the service cannot tell
        #[arg(long, value_enum)]
        visibility: Option<Declared>,
        /// Accept copying a private repository to this target although it is not private
        #[arg(long)]
        allow_public: bool,
        /// Whether `gm push` also synchronises this target. Default: true
        #[arg(long, value_name = "BOOL")]
        after_push: Option<bool>,
        /// Whether the files of Git LFS are copied too. Default: true, where the target can
        #[arg(long, value_name = "BOOL")]
        lfs: Option<bool>,
    },
    /// Change the settings of a target. Options that are left out stay as they are
    Edit {
        name: String,
        /// Declared visibility, used when the service cannot tell
        #[arg(long, value_enum)]
        visibility: Option<Declared>,
        /// Accept copying a private repository to this target although it is not private
        #[arg(long, value_name = "BOOL")]
        allow_public: Option<bool>,
        /// Whether `gm push` also synchronises this target
        #[arg(long, value_name = "BOOL")]
        after_push: Option<bool>,
        /// Whether the files of Git LFS are copied too
        #[arg(long, value_name = "BOOL")]
        lfs: Option<bool>,
    },
    /// List backup targets with their last result
    List,
    /// Stop using a target. Its data stays where it is
    Remove { name: String },
    /// Use a target again
    Enable { name: String },
    /// Keep a target in the list without using it
    Disable { name: String },
    /// Write an encrypted backup of all local refs to this computer
    Create {
        #[arg(long, default_value = "manual")]
        reason: String,
    },
    /// List encrypted local backups
    Local,
    /// Decrypt a local backup and rebuild the repository from it in a temporary directory
    Verify {
        id: String,
        #[arg(long, value_name = "FILE")]
        identity_file: Option<PathBuf>,
    },
    /// Manage the key for local backups
    #[command(subcommand)]
    Key(KeyCommand),
}

#[derive(Debug, Subcommand)]
pub enum KeyCommand {
    /// Create a key in the system credential store
    Init,
    /// Print the public recipient (age1...)
    Show,
    /// Write the private key to a new file, to store it outside this computer
    Export {
        #[arg(long, value_name = "FILE")]
        to: PathBuf,
        /// Confirm that the private key may be written to disk
        #[arg(long)]
        confirm_secret_export: bool,
    },
}

#[derive(Debug, Args)]
#[command(args_conflicts_with_subcommands = true)]
pub struct ScanArgs {
    #[command(subcommand)]
    pub command: Option<ScanCommand>,
    /// Commits or refs to scan with their whole history (default: all local branches and tags)
    pub revisions: Vec<String>,
}

#[derive(Debug, Subcommand)]
pub enum ScanCommand {
    /// Accept one false positive. The reason is recorded
    Allow {
        fingerprint: String,
        #[arg(long)]
        reason: String,
    },
    /// Withdraw an accepted finding
    Disallow { fingerprint: String },
    /// List accepted findings
    Allowed,
}

#[derive(Debug, Subcommand)]
#[command(
    after_help = "Archived history is public and permanent. Review each repository by hand; gm never sends anything on a schedule."
)]
pub enum ArchiveCommand {
    /// Turn the feature on. Sends nothing
    Enable,
    /// Turn the feature off
    Disable,
    /// Remember a repository so that `list --due` shows it
    Track {
        #[arg(long)]
        url: Option<String>,
    },
    /// List remembered repositories
    List {
        /// Only those not reviewed for archive.review_after_days
        #[arg(long)]
        due: bool,
    },
    /// Check that a repository is public and free of secrets, and print a review ID
    Review {
        #[arg(long)]
        url: Option<String>,
    },
    /// Ask Software Heritage to archive a reviewed repository
    Request {
        #[arg(long)]
        url: Option<String>,
        /// Review ID that a person or agent accepted after the manual checks
        #[arg(long, value_name = "REVIEW ID")]
        approve: Option<String>,
    },
    /// Read the state of the last request and the SWHID
    Status {
        #[arg(long)]
        url: Option<String>,
    },
    /// Download an archived snapshot into a new directory
    Restore {
        swhid: String,
        #[arg(long, value_name = "DIRECTORY")]
        to: PathBuf,
        /// Seconds to wait while the archive prepares the download
        #[arg(long, default_value_t = 0)]
        wait: u64,
    },
}
