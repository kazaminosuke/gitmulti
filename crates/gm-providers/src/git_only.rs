//! Destinations that gm reaches only through Git itself or an installed remote helper.

use async_trait::async_trait;
use gm_core::provider::*;
use gm_core::{Ctx, Result};
use std::sync::Arc;

struct GitOnly(&'static Descriptor);

pub fn all() -> Vec<Arc<dyn Provider>> {
    [&GITFLOW, &GOSH, &IPFS, &RCLONE_GIT, &GITOPIA, &RETICULUM, &GENERIC]
        .into_iter()
        .map(|d| Arc::new(GitOnly(d)) as Arc<dyn Provider>)
        .collect()
}

const UNKNOWN: Limits = Limits {
    max_push_bytes: None,
    max_object_bytes: None,
    max_repo_bytes: None,
    note: "unknown",
};
const BY_HAND: Support = Support::No("gm has no interface for this; use the service's own tools");

const fn caps(
    git: Support,
    force: Support,
    tags: Support,
    private: Support,
    lfs: Support,
    create: Support,
) -> [(Capability, Support); 17] {
    [
        (Capability::AuthStatus, BY_HAND),
        (Capability::Login, BY_HAND),
        (Capability::Logout, BY_HAND),
        (Capability::Identities, BY_HAND),
        (Capability::IdentityExport, BY_HAND),
        (Capability::RepoCreate, create),
        (Capability::RepoList, BY_HAND),
        (Capability::RepoInfo, BY_HAND),
        (Capability::Clone, git),
        (Capability::Fetch, git),
        (Capability::Push, git),
        (Capability::ForcePush, force),
        (Capability::BranchCreate, git),
        (Capability::BranchDelete, force),
        (Capability::Tags, tags),
        (Capability::PrivateRepos, private),
        (Capability::Lfs, lfs),
    ]
}

const HELPER: Support = Support::Partial("passed to the installed remote helper; not tested");

static GENERIC: Descriptor = Descriptor {
    id: "generic",
    name: "Generic Git remote",
    kind: Kind::Helper,
    maturity: Maturity::Stable,
    evidence: Evidence::LocalRoundTrip,
    default_enabled: true,
    public_only: false,
    hosts: &[],
    schemes: &[],
    homepage: "https://git-scm.com",
    tools: &[],
    token: None,
    limits: Limits {
        note: "unknown; the server decides",
        ..UNKNOWN
    },
    capabilities: &caps(
        Support::Yes,
        Support::Yes,
        Support::Yes,
        Support::Partial("gm cannot ask the server; declare the visibility yourself"),
        Support::Partial("Git LFS uploads the files if the server supports it"),
        Support::No("create the repository on the server first"),
    ),
    notes: &["Any https, ssh or local Git repository. Other helper schemes need security.allowed_schemes."],
};

const DOCS: Support = Support::Partial("standard Git transport according to the website; not tested");
static GITFLOW: Descriptor = Descriptor {
    id: "gitflow",
    name: "GitFlow Cloud",
    kind: Kind::Hosted,
    maturity: Maturity::Experimental,
    evidence: Evidence::DocsOnly,
    default_enabled: false,
    public_only: false,
    hosts: &["gitflow.cloud"],
    schemes: &[],
    homepage: "https://gitflow.cloud",
    tools: &[],
    token: None,
    limits: Limits {
        note: "the website names 3 private repositories and 10 GiB for the free plan",
        ..UNKNOWN
    },
    capabilities: &caps(
        DOCS,
        DOCS,
        DOCS,
        DOCS,
        Support::No("not documented"),
        Support::No(
            "no API or CLI documentation was found (the usual addresses returned 404 on 2026-12-30); use the website",
        ),
    ),
    notes: &["Only the landing page was available for checking."],
};

static GOSH: Descriptor = Descriptor {
    id: "gosh",
    name: "GOSH",
    kind: Kind::Decentralized,
    maturity: Maturity::Experimental,
    evidence: Evidence::DocsOnly,
    default_enabled: false,
    public_only: true,
    hosts: &[],
    schemes: &["gosh"],
    homepage: "https://gosh.sh",
    tools: &[Tool {
        name: "git-remote-gosh",
        install: "https://github.com/gosh-sh/gosh",
    }],
    token: None,
    limits: UNKNOWN,
    capabilities: &caps(
        HELPER,
        HELPER,
        HELPER,
        Support::No("the data is stored on a public blockchain"),
        Support::No("not documented"),
        Support::No("create the repository in the GOSH web application"),
    ),
    notes: &[
        "The source repository had no push since August 2024; the project looks dormant.",
        "Needs a GOSH account whose seed phrase is the identity.",
    ],
};

static IPFS: Descriptor = Descriptor {
    id: "ipfs",
    name: "Git IPFS Remote Bridge",
    kind: Kind::Helper,
    maturity: Maturity::Experimental,
    evidence: Evidence::SourceRead,
    default_enabled: false,
    public_only: true,
    hosts: &[],
    schemes: &["ipfs"],
    homepage: "https://github.com/ElettraSciComp/Git-IPFS-Remote-Bridge",
    tools: &[
        Tool {
            name: "git-remote-ipfs",
            install: "https://github.com/ElettraSciComp/Git-IPFS-Remote-Bridge",
        },
        Tool {
            name: "ipfs",
            install: "pacman -S kubo, or https://docs.ipfs.tech/install/",
        },
    ],
    token: None,
    limits: Limits {
        note: "content disappears when nobody pins it",
        ..UNKNOWN
    },
    capabilities: &caps(
        HELPER,
        HELPER,
        HELPER,
        Support::No("IPFS content is public"),
        Support::No("the bridge does not support Git LFS"),
        Support::No("the first push creates the repository"),
    ),
    notes: &[
        "`git ipfs install` replaces hooks and the origin remote; gm does not run it.",
        "Needs a running Kubo node.",
        "A push creates a new address and the helper edits the remote's URL. Only an address with an IPNS key can stay a fixed backup target.",
    ],
};

static RCLONE_GIT: Descriptor = Descriptor {
    id: "rclone-git",
    name: "git-remote-rclone",
    kind: Kind::Helper,
    maturity: Maturity::Experimental,
    evidence: Evidence::SourceRead,
    default_enabled: false,
    public_only: false,
    hosts: &[],
    schemes: &["rclone"],
    homepage: "https://github.com/redstreet/git-remote-rclone",
    tools: &[
        Tool {
            name: "git-remote-rclone",
            install: "https://github.com/redstreet/git-remote-rclone",
        },
        Tool {
            name: "rclone",
            install: "pacman -S rclone, or https://rclone.org/downloads/",
        },
    ],
    token: None,
    limits: UNKNOWN,
    capabilities: &caps(
        Support::Partial("branches only"),
        Support::No("the helper uses fast-import and cannot replace or delete refs"),
        Support::No("the helper copies only refs/heads/*"),
        Support::Partial("private only on an rclone crypt remote; declare the visibility yourself"),
        Support::No("not supported by the helper"),
        Support::No("the first push creates the repository"),
    ),
    notes: &[
        "Prefer the `rclone` provider: this helper re-creates commits, so signed commits can change their ID, and it has no lock.",
    ],
};

static GITOPIA: Descriptor = Descriptor {
    id: "gitopia",
    name: "Gitopia",
    kind: Kind::Decentralized,
    maturity: Maturity::Experimental,
    evidence: Evidence::DocsOnly,
    default_enabled: false,
    public_only: true,
    hosts: &[],
    schemes: &["gitopia"],
    homepage: "https://gitopia.com",
    tools: &[Tool {
        name: "git-remote-gitopia",
        install: "https://docs.gitopia.com/git-remote-gitopia",
    }],
    token: None,
    limits: UNKNOWN,
    capabilities: &caps(
        HELPER,
        HELPER,
        HELPER,
        Support::No("the data is public"),
        Support::No("not documented"),
        Support::No("create the repository on the Gitopia website"),
    ),
    notes: &["Every push is a blockchain transaction that costs LORE tokens."],
};

static RETICULUM: Descriptor = Descriptor {
    id: "reticulum",
    name: "Reticulum Git",
    kind: Kind::Decentralized,
    maturity: Maturity::Experimental,
    evidence: Evidence::SourceRead,
    default_enabled: false,
    public_only: false,
    hosts: &[],
    schemes: &["rns"],
    homepage: "https://reticulum.network",
    tools: &[Tool {
        name: "git-remote-rns",
        install: "pip install rns",
    }],
    token: None,
    limits: Limits {
        note: "depends on the node; radio links can be very slow",
        ..UNKNOWN
    },
    capabilities: &caps(
        HELPER,
        HELPER,
        HELPER,
        Support::Partial("the node's operator controls access"),
        Support::No("not documented"),
        Support::No("run `rngit create rns://...` yourself"),
    ),
    notes: &["Needs a node that stays online, so it is not a backup by itself."],
};

#[async_trait]
impl Provider for GitOnly {
    fn descriptor(&self) -> &'static Descriptor {
        self.0
    }

    async fn check(&self, _ctx: &Ctx) -> Result<Vec<String>> {
        for t in self.0.tools {
            gm_core::exec::require(t.name, t.install)?;
        }
        Ok(vec![])
    }
}
