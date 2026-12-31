//! File storage through rclone. Repositories are kept as Git bundles.

use async_trait::async_trait;
use gm_core::bundle_remote::{Remote, SCHEME};
use gm_core::config::Visibility;
use gm_core::provider::*;
use gm_core::remote_url::RemoteUrl;
use gm_core::{Ctx, Result};
use std::sync::Arc;

struct Bundles(&'static Descriptor);

pub fn all() -> Vec<Arc<dyn Provider>> {
    [&RCLONE, &RCLONE_GIT, &FILEBASE]
        .into_iter()
        .map(|d| Arc::new(Bundles(d)) as Arc<dyn Provider>)
        .collect()
}

const NOT_GIT: Support = Support::No("this is a backup target, not a Git remote; use `gm sync` and `gm restore`");
const RCLONE_LOGIN: Support = Support::No("rclone owns the credentials; run `rclone config`");
const TOOL: Tool = Tool {
    name: "rclone",
    install: "pacman -S rclone, or https://rclone.org/downloads/",
};

const fn caps(tested: Support) -> [(Capability, Support); 17] {
    [
        (Capability::AuthStatus, RCLONE_LOGIN),
        (Capability::Login, RCLONE_LOGIN),
        (Capability::Logout, RCLONE_LOGIN),
        (Capability::Identities, Support::No("storage has no identities")),
        (
            Capability::IdentityExport,
            Support::No("back up rclone.conf yourself; without the crypt passwords the data is lost"),
        ),
        (
            Capability::RepoCreate,
            Support::No("the first `gm sync` creates the directory"),
        ),
        (Capability::RepoList, NOT_GIT),
        (Capability::RepoInfo, NOT_GIT),
        (
            Capability::Clone,
            Support::Partial("use `gm restore --from-remote <url> --to <directory>`"),
        ),
        (
            Capability::Fetch,
            Support::Partial("use `gm restore --from-remote <url> --ref <ref>`"),
        ),
        // `gm sync` uploads bundles. `gm push` refuses this scheme.
        (Capability::Push, tested),
        (Capability::ForcePush, tested),
        (Capability::BranchCreate, tested),
        (
            Capability::BranchDelete,
            Support::Partial("every bundle is a full copy; older ones keep deleted branches"),
        ),
        (Capability::Tags, tested),
        (
            Capability::PrivateRepos,
            Support::Partial("private only on an rclone crypt remote"),
        ),
        (Capability::Lfs, tested),
    ]
}

static RCLONE: Descriptor = Descriptor {
    id: "rclone",
    name: "rclone storage (crypt)",
    kind: Kind::Storage,
    maturity: Maturity::Stable,
    evidence: Evidence::LocalRoundTrip,
    default_enabled: true,
    public_only: false,
    hosts: &[],
    schemes: &[SCHEME],
    homepage: "https://rclone.org/crypt/",
    tools: &[TOOL],
    token: None,
    limits: Limits {
        max_push_bytes: None,
        max_object_bytes: None,
        max_repo_bytes: None,
        note: "depends on the storage behind the rclone remote",
    },
    capabilities: &caps(Support::Yes),
    notes: &[
        "Tested with rclone 1.76.1 and a crypt remote on a local directory.",
        "URL: rclone-bundle://<rclone remote>/<path>. Only remotes of type crypt count as private.",
        "Back up rclone.conf separately: its passwords are the only way to read the data.",
    ],
};

static RCLONE_GIT: Descriptor = Descriptor {
    id: "rclone-git",
    name: "git-remote-rclone format",
    kind: Kind::Storage,
    maturity: Maturity::Experimental,
    evidence: Evidence::LocalRoundTrip,
    default_enabled: false,
    public_only: false,
    hosts: &[],
    schemes: &[gm_core::stage::ARCHIVE_SCHEME],
    homepage: "https://github.com/redstreet/git-remote-rclone",
    tools: &[TOOL],
    token: None,
    limits: Limits {
        max_push_bytes: None,
        max_object_bytes: None,
        max_repo_bytes: None,
        note: "depends on the storage behind the rclone remote; each push uploads the whole repository again",
    },
    capabilities: &caps(Support::Yes),
    notes: &[
        "URL: rclone://<rclone remote>/<path>. gm reads and writes the files itself, so git-remote-rclone is not needed, but it can read them.",
        "Prefer the `rclone` provider: this format keeps only the newest state and has no protection against two computers that upload at the same time.",
    ],
};

static FILEBASE: Descriptor = Descriptor {
    id: "filebase",
    name: "Filebase and other hosted IPFS storage",
    kind: Kind::Storage,
    maturity: Maturity::Experimental,
    evidence: Evidence::DocsOnly,
    default_enabled: false,
    public_only: false,
    hosts: &[],
    // Chosen by name when a target is added, because the URL looks like any rclone remote.
    schemes: &[],
    homepage: "https://filebase.com",
    tools: &[TOOL],
    token: None,
    limits: Limits {
        max_push_bytes: None,
        max_object_bytes: None,
        max_repo_bytes: None,
        note: "the plan's storage limit applies; check it on the website",
    },
    capabilities: &caps(Support::Partial("same code as `rclone`; not tested with Filebase")),
    notes: &[
        "Configure an rclone S3 remote for the service and a crypt remote on top of it, then use the crypt remote.",
        "Without crypt, content pinned to IPFS is public and cannot be withdrawn.",
    ],
};

#[async_trait]
impl Provider for Bundles {
    fn descriptor(&self) -> &'static Descriptor {
        self.0
    }

    async fn visibility(&self, ctx: &Ctx, url: &RemoteUrl) -> Result<Visibility> {
        // Encryption is what makes the copy private, wherever it is stored.
        Ok(if Remote::new(ctx, url)?.kind().await? == "crypt" {
            Visibility::Private
        } else {
            Visibility::Unknown
        })
    }

    async fn check(&self, ctx: &Ctx) -> Result<Vec<String>> {
        let program = gm_core::exec::require(TOOL.name, TOOL.install)?;
        let out = gm_core::exec::Cmd::new(program)
            .arg("version")
            .timeout(ctx.timeout())
            .output()
            .await?;
        Ok(vec![out.text().lines().next().unwrap_or("").to_owned()])
    }
}
