//! Secret detection over every object that a push would transfer.
//!
//! An established scanner (gitleaks or betterleaks) does most of the work. GM's own rules run
//! in addition, because neither scanner knows Nostr keys and some provider tokens.

use crate::config::{RequireExternal, ScannerChoice, Uninspectable};
use crate::ctx::Ctx;
use crate::error::{ErrorCode, GmError, Result};
use crate::exec::{Cmd, which};
use crate::fsutil;
use crate::git::{Git, Repo};
use crate::lfs::{self, LfsFile};
use crate::remote_url::RemoteUrl;
use crate::stage;
use crate::unpack::{self, Reason};
use regex::bytes::Regex;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::LazyLock;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

/// Changes whenever the built-in rules or the way of reading files change, so cached results are discarded.
const RULES_VERSION: &str = "3";
const BATCH_BYTES: u64 = 256 << 20;
const BATCH_FILES: usize = 4000;
/// Exit code requested from the scanner. By default gitleaks uses 1 both for
/// "found something" and "could not run".
const FOUND: i32 = 42;

struct Rule {
    id: &'static str,
    pattern: Regex,
    /// Requires a varied value, to skip placeholders.
    entropy: bool,
}

static RULES: LazyLock<Vec<Rule>> = LazyLock::new(|| {
    let rule = |id, pattern: &str, entropy| Rule {
        id,
        pattern: Regex::new(pattern).expect("static pattern"),
        entropy,
    };
    vec![
        rule("nostr-nsec", r"\b(nsec1[02-9ac-hj-np-z]{58})\b", false),
        rule("nostr-ncryptsec", r"\b(ncryptsec1[02-9ac-hj-np-z]{80,})", false),
        rule("nostr-nbunksec", r"\b(nbunksec1[02-9ac-hj-np-z]{40,})", false),
        rule(
            "nostr-bunker-secret",
            r"(bunker://[0-9a-f]{64}\?\S*secret=[^&\s\x22']+)",
            false,
        ),
        rule("age-secret-key", r"\b(AGE-SECRET-KEY-(?:PQ-)?1[0-9A-Z]{40,})", false),
        rule(
            "private-key",
            r"(-----BEGIN [A-Z0-9 ]{0,30}PRIVATE KEY(?: BLOCK)?-----\s*[0-9A-Za-z+/=:,\- \r\n]{16})",
            false,
        ),
        rule(
            "github-token",
            r"\b(gh[pousr]_[0-9A-Za-z]{36,}|github_pat_[0-9A-Za-z_]{60,})",
            true,
        ),
        rule(
            "gitlab-token",
            r"\b(gl(?:pat|dt|rt|cbt|ptt|ft|soat)-[0-9A-Za-z_-]{20,})",
            true,
        ),
        rule("rebasely-token", r"\b(dg[pa]_[0-9A-Za-z_-]{20,})", true),
        rule("gitmoap-token", r"\b(gm[ps]_[0-9A-Za-z_-]{20,})", true),
        rule("smolforge-token", r"\b(forge_pat_[0-9A-Za-z_-]{16,})", true),
        rule("aws-access-key", r"\b((?:AKIA|ASIA)[0-9A-Z]{16})\b", true),
        rule("google-api-key", r"\b(AIza[0-9A-Za-z_-]{35})\b", true),
        rule("slack-token", r"\b(xox[abeoprs]-[0-9A-Za-z-]{20,})", true),
        rule("stripe-key", r"\b([rs]k_live_[0-9A-Za-z]{20,})", true),
        rule("ai-api-key", r"\b(sk-(?:ant-|proj-)?[0-9A-Za-z_-]{32,})", true),
        rule("npm-token", r"\b(npm_[0-9A-Za-z]{36})\b", true),
        rule("pypi-token", r"\b(pypi-[0-9A-Za-z_-]{50,})", true),
        rule(
            "url-credentials",
            r"\b[a-z][a-z0-9+.-]{1,15}://[^/\s:@'\x22<>${}]{1,64}:([^/\s:@'\x22<>${}]{6,})@[0-9A-Za-z]",
            true,
        ),
        rule(
            "assigned-secret",
            r#"(?i)\b(?:password|passwd|secret|api_?key|access_?token|auth_?token|private_?key)["']?\s*[:=]\s*["']([^"'\s]{12,})["']"#,
            true,
        ),
    ]
});

fn varied(value: &[u8]) -> bool {
    if value.windows(7).any(|w| w.eq_ignore_ascii_case(b"example")) {
        return false;
    }
    let mut counts = [0u32; 256];
    value.iter().for_each(|b| counts[*b as usize] += 1);
    let n = value.len() as f64;
    let entropy: f64 = counts
        .iter()
        .filter(|c| **c > 0)
        .map(|c| f64::from(*c) / n)
        .map(|p| -p * p.log2())
        .sum();
    let digits = value.iter().any(u8::is_ascii_digit);
    let letters = value.iter().any(u8::is_ascii_alphabetic);
    entropy > 3.0 && digits && letters
}

/// `(rule, line)` for each match. The value itself never leaves this function.
fn builtin(content: &[u8]) -> Vec<(&'static str, u64)> {
    let mut found = vec![];
    for rule in RULES.iter() {
        for m in rule.pattern.captures_iter(content).filter_map(|c| c.get(1)) {
            if !rule.entropy || varied(m.as_bytes()) {
                let line = 1 + content[..m.start()].iter().filter(|b| **b == b'\n').count() as u64;
                found.push((rule.id, line));
            }
        }
    }
    found
}

/// Whether arbitrary text contains something that the built-in rules recognise.
pub fn contains_secret(text: &str) -> bool {
    !builtin(text.as_bytes()).is_empty()
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Finding {
    /// Accepts this finding in `gm scan allow`. Covers one line of one immutable object.
    pub fingerprint: String,
    pub rules: Vec<String>,
    pub object: String,
    /// `blob`, `commit`, `tag`, `file_name` or `ref_name`. For a file name, `object` is a tree.
    pub object_type: String,
    pub path: String,
    pub line: u64,
}

/// Something that is sent, but that nobody could look into.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Uninspected {
    /// Accepts this file in `gm scan allow`.
    pub fingerprint: String,
    pub object: String,
    /// `blob` or `lfs_file`.
    pub object_type: String,
    pub path: String,
    pub reason: Reason,
    /// What it is and what is wrong with it, for each place.
    pub details: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct ScanReport {
    pub engine: String,
    pub objects: usize,
    pub objects_cached: usize,
    pub bytes: u64,
    pub findings: Vec<Finding>,
    pub allowed: Vec<Finding>,
    /// Encrypted, damaged and unknown formats. They stop a push unless a setting allows them.
    pub uninspectable: Vec<Uninspected>,
    pub uninspectable_allowed: Vec<Uninspected>,
    /// Git LFS pointers. The files behind them were scanned too, unless they are not sent.
    pub lfs_pointers: usize,
    /// The files behind the pointers that were inspected and can be sent.
    pub lfs_files: Vec<LfsFile>,
    /// Archives, compressed files and documents with compressed parts.
    pub compressed_files: usize,
    /// Parts that were found inside of them and scanned.
    pub unpacked_files: usize,
    /// Size of the largest scanned object.
    pub largest_object: u64,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Allowed {
    pub fingerprint: String,
    pub reason: String,
    pub added_at: String,
    pub rules: Vec<String>,
    pub path: String,
}

pub fn allow_path(repo: &Repo) -> PathBuf {
    repo.common_dir.join("gm").join("allowed-findings.json")
}
pub fn load_allowed(repo: &Repo) -> Result<BTreeMap<String, Allowed>> {
    Ok(fsutil::read_json(&allow_path(repo))?.unwrap_or_default())
}

/// The commits that `revisions` name. Without any: those of all local branches and tags.
pub async fn tips(repo: &Repo, revisions: &[String]) -> Result<Vec<String>> {
    if revisions.is_empty() {
        let mut all = repo.git.local_refs("refs/heads/").await?;
        all.extend(repo.git.local_refs("refs/tags/").await?);
        return Ok(all.into_values().collect());
    }
    let mut out = vec![];
    for r in revisions {
        out.push(
            repo.git
                .rev_parse(r)
                .await?
                .ok_or_else(|| GmError::new(ErrorCode::NotFound, format!("no such commit: {r}")))?,
        );
    }
    Ok(out)
}

/// Accepts one finding of the user as a false positive, and returns it with its place. Only
/// something that a scan reports can be accepted.
pub async fn allow(
    ctx: &Ctx,
    repo: &Repo,
    fingerprint: &str,
    reason: &str,
    dry_run: bool,
) -> Result<(Allowed, String)> {
    if reason.trim().len() < 5 || contains_secret(reason) {
        return Err(GmError::new(
            ErrorCode::Usage,
            "give a short reason that explains the false positive and does not contain the value",
        ));
    }
    let mut all = tips(repo, &[]).await?;
    // `gm sync` also scans refs that exist only on the primary.
    let primary = repo.git.local_refs("refs/gm/primary/").await?;
    all.extend(primary.values().cloned());
    let mut names: Vec<String> = vec![];
    for prefix in ["refs/heads/", "refs/tags/"] {
        names.extend(repo.git.local_refs(prefix).await?.into_keys());
    }
    names.extend(primary.keys().map(|n| n.replacen("refs/gm/primary/", "refs/", 1)));
    let request = ScanRequest {
        include: &all,
        ref_names: &names,
        lfs: LfsMode::Files { fetch_from: None },
        ..Default::default()
    };
    let report = scan(ctx, repo, &request).await?;
    let finding = report
        .findings
        .iter()
        .chain(&report.allowed)
        .find(|f| f.fingerprint == fingerprint)
        .map(|f| (f.rules.clone(), f.path.clone(), format!("{}:{}", f.path, f.line)));
    let closed = report
        .uninspectable
        .iter()
        .chain(&report.uninspectable_allowed)
        .find(|u| u.fingerprint == fingerprint)
        .map(|u| {
            let why = serde_json::to_value(u.reason).ok();
            let why = why.as_ref().and_then(|v| v.as_str()).unwrap_or_default();
            (vec![format!("uninspectable:{why}")], u.path.clone(), u.path.clone())
        });
    let Some((rules, path, place)) = finding.or(closed) else {
        return Err(GmError::new(ErrorCode::NotFound, "no finding has this fingerprint")
            .hint("run `gm scan` and copy the fingerprint"));
    };
    let entry = Allowed {
        fingerprint: fingerprint.into(),
        reason: reason.into(),
        added_at: crate::journal::now(),
        rules,
        path,
    };
    if !dry_run {
        set_allowed(repo, fingerprint, Some(entry.clone()))?;
    }
    Ok((entry, place))
}

/// Adds or removes an accepted finding. Every change is appended to an audit log.
pub fn set_allowed(repo: &Repo, fingerprint: &str, entry: Option<Allowed>) -> Result<bool> {
    let path = allow_path(repo);
    let _lock = fsutil::Lock::wait(&path.with_extension("lock"), "the accepted findings")?;
    let mut all = load_allowed(repo)?;
    let line = serde_json::json!({
        "at": crate::journal::now(),
        "action": if entry.is_some() { "allow" } else { "disallow" },
        "fingerprint": fingerprint,
        "entry": entry,
    });
    let existed = match entry {
        Some(e) => all.insert(fingerprint.into(), e).is_some(),
        None => all.remove(fingerprint).is_some(),
    };
    let mut log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path.with_file_name("allowed-findings.log"))?;
    std::io::Write::write_all(
        &mut log,
        format!("{}\n", crate::redact::redact(&line.to_string())).as_bytes(),
    )?;
    fsutil::write_json(&path, &all)?;
    Ok(existed)
}

#[derive(Debug, Clone)]
enum Engine {
    Gitleaks(PathBuf, String),
    Betterleaks(PathBuf, String),
    Builtin,
}

impl Engine {
    fn name(&self) -> String {
        match self {
            Self::Gitleaks(_, v) => format!("gitleaks {v} + gm rules"),
            Self::Betterleaks(_, v) => format!("betterleaks {v} + gm rules"),
            Self::Builtin => "gm rules only".into(),
        }
    }

    /// The scanner to use, and what is wrong with the others.
    async fn find(ctx: &Ctx) -> Result<(Self, Vec<String>)> {
        let choice = ctx.config.security.scanner;
        let mut problems = vec![];
        for (tool, wanted, minimum) in [
            ("gitleaks", ScannerChoice::Gitleaks, (8, 19)),
            ("betterleaks", ScannerChoice::Betterleaks, (2, 0)),
        ] {
            if choice != wanted && choice != ScannerChoice::Auto {
                continue;
            }
            let Some(path) = which(tool) else {
                problems.push(format!("{tool} is not installed"));
                continue;
            };
            let out = Cmd::new(&path)
                .arg("version")
                .timeout(Duration::from_secs(20))
                .output()
                .await?;
            let version = out.text().trim().trim_start_matches('v').to_owned();
            let mut n = version.split(['.', '-']).map(|p| p.parse::<u32>().unwrap_or(0));
            let found = (n.next().unwrap_or(0), n.next().unwrap_or(0));
            // Some distributions build gitleaks without its version number.
            if tool == "gitleaks" && out.ok() && !version.starts_with(|c: char| c.is_ascii_digit()) {
                if let Some(build) = Self::unnumbered(&path).await? {
                    return Ok((Self::Gitleaks(path, build), problems));
                }
                problems.push(format!(
                    "{tool} does not tell its version ({version:?}) and has no command `dir`"
                ));
                continue;
            }
            if !out.ok() || found < minimum {
                problems.push(format!("{tool} {version:?} is older than {}.{}", minimum.0, minimum.1));
                continue;
            }
            let engine = if tool == "gitleaks" {
                Self::Gitleaks(path, version)
            } else {
                Self::Betterleaks(path, version)
            };
            return Ok((engine, problems));
        }
        Ok((Self::Builtin, problems))
    }

    /// Accepts a gitleaks without a version number if it has the command that came with 8.19. The
    /// checksum of the program takes the place of the version, so that an update discards the
    /// cached results.
    async fn unnumbered(path: &Path) -> Result<Option<String>> {
        let out = Cmd::new(path)
            .args(["dir", "--help"])
            .timeout(Duration::from_secs(20))
            .output()
            .await?;
        if !out.ok() || !out.text().contains("gitleaks dir ") {
            return Ok(None);
        }
        let sum = hex::encode(Sha256::digest(std::fs::read(path)?));
        Ok(Some(format!("build {}", &sum[..12])))
    }

    async fn detect(ctx: &Ctx, exposes: bool) -> Result<(Self, Vec<String>)> {
        let choice = ctx.config.security.scanner;
        let (engine, problems) = Self::find(ctx).await?;
        if !matches!(engine, Self::Builtin) {
            return Ok((engine, problems));
        }
        let required = match ctx.config.security.require_external_scanner {
            RequireExternal::Always => true,
            RequireExternal::Public => exposes,
            RequireExternal::Never => false,
        };
        if required || matches!(choice, ScannerChoice::Gitleaks | ScannerChoice::Betterleaks) {
            return Err(GmError::new(
                ErrorCode::ScannerMissing,
                "an external secret scanner is required before sending data to a target that is not private",
            )
            .cause(problems.join("; "))
            .hint("install gitleaks (`pacman -S gitleaks`) or betterleaks 2 or later"));
        }
        Ok((engine, problems))
    }

    /// Scans a directory and returns `(file, rule, line)`.
    async fn run(&self, dir: &Path, work: &Path) -> Result<Vec<(PathBuf, String, u64)>> {
        let report = work.join("report.json");
        let empty = work.join("empty");
        std::fs::create_dir_all(&empty)?;
        let _ = std::fs::remove_file(&report);
        let failed = |why: &str| {
            GmError::new(
                ErrorCode::ScanFailed,
                format!("{} did not complete the scan", self.name()),
            )
            .cause(why)
            .hint("nothing was sent; run the scanner by hand to see the problem")
        };
        let (cmd, better) = match self {
            Self::Builtin => return Ok(vec![]),
            Self::Gitleaks(p, _) => (
                Cmd::new(p)
                    .args([
                        "dir",
                        "--no-banner",
                        "--redact=100",
                        "--report-format=json",
                        "--ignore-gitleaks-allow",
                    ])
                    .args(["--log-level=error", &format!("--exit-code={FOUND}")])
                    .arg("--report-path")
                    .arg(&report)
                    .arg("--gitleaks-ignore-path")
                    .arg(&empty)
                    .arg(dir),
                false,
            ),
            Self::Betterleaks(p, _) => (
                Cmd::new(p)
                    // Validation would send found credentials to third parties.
                    .args([
                        "fs",
                        "--no-banner",
                        "--silent",
                        "--redact",
                        "--validate=false",
                        "--analyze=false",
                    ])
                    .args([
                        "--no-allow-signatures",
                        "--log-level=error",
                        &format!("--exit-code={FOUND}"),
                    ])
                    .arg("--output")
                    .arg(&report)
                    .arg(dir),
                true,
            ),
        };
        let out = cmd
            .cwd(&empty)
            .env_remove("GITLEAKS_CONFIG")
            .env_remove("GITLEAKS_CONFIG_TOML")
            .env_remove("BETTERLEAKS_CONFIG")
            .env_remove("BETTERLEAKS_CONFIG_TOML")
            .env_remove("BETTERLEAKS_VALIDATE")
            .env_remove("BETTERLEAKS_ANALYZE")
            .env_remove("BETTERLEAKS_IGNORE_FILE")
            .timeout(Duration::from_secs(1800))
            .output()
            .await
            .map_err(|e| failed(&e.to_string()))?;
        if !matches!(out.code, Some(0 | FOUND)) {
            return Err(failed(&format!("exit code {:?}: {}", out.code, out.stderr)));
        }
        let text = std::fs::read(&report).map_err(|_| failed("no report was written"))?;
        let json: serde_json::Value =
            serde_json::from_slice(&text).map_err(|_| failed("the report is not valid JSON"))?;
        let items = if better {
            if json["scan"]["state"] != "complete" {
                return Err(failed("the report is marked incomplete"));
            }
            json["findings"].as_array()
        } else {
            json.as_array()
        }
        .ok_or_else(|| failed("the report has an unknown format"))?;
        items
            .iter()
            .map(|f| {
                let (path, rule, line) = if better {
                    (&f["location"]["path"], &f["rule_id"], &f["location"]["start_line"])
                } else {
                    (&f["File"], &f["RuleID"], &f["StartLine"])
                };
                Some((
                    PathBuf::from(path.as_str()?),
                    rule.as_str()?.to_owned(),
                    line.as_u64().unwrap_or(1),
                ))
            })
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| failed("a finding has an unknown format"))
    }
}

/// Something to scan besides the contents of files: a file name or a ref name.
struct Name {
    /// Stands for the name in the cache and in fingerprints.
    id: String,
    text: Vec<u8>,
    /// The first tree that has the name, or nothing for a ref.
    tree: Option<String>,
}

impl Name {
    fn new(text: &[u8], tree: Option<&str>) -> Self {
        let mut h = Sha256::new();
        h.update(b"gm-name\0");
        h.update(text);
        Self {
            id: hex::encode(h.finalize()),
            // One name per line in the scanned file.
            text: text.iter().map(|b| if *b == b'\n' { b' ' } else { *b }).collect(),
            tree: tree.map(str::to_owned),
        }
    }
}

/// What to do with the files behind Git LFS pointers.
#[derive(Debug, Clone, Default)]
pub enum LfsMode {
    /// Only the pointers are sent.
    #[default]
    Pointers,
    /// The files are sent too, so they are scanned. Missing ones are fetched from this remote.
    Files { fetch_from: Option<String> },
    /// Scans what is here and does not complain about the rest.
    Local,
}

#[derive(Debug, Clone, Default)]
pub struct ScanRequest<'a> {
    pub include: &'a [String],
    pub exclude: &'a [String],
    pub ref_names: &'a [String],
    /// Whether people outside could read the destination.
    pub exposes: bool,
    pub lfs: LfsMode,
}

/// One object, LFS file or list of names.
struct Entry {
    /// Stands for the entry in the cache and in fingerprints.
    id: String,
    object: String,
    kind: String,
    path: String,
}

/// Files that the scanner has not seen yet.
struct Sheet {
    work: fsutil::WorkDir,
    data: PathBuf,
    names: FileNames,
    /// Entry and place inside of it, by the number of the file.
    leaves: Vec<(usize, String)>,
    bytes: u64,
}

struct Hit {
    entry: usize,
    member: String,
    rule: String,
    line: u64,
}

struct Inspection<'a> {
    ctx: &'a Ctx,
    engine: &'a Engine,
    entries: Vec<Entry>,
    sheet: Option<Sheet>,
    hits: Vec<Hit>,
    problems: Vec<(usize, unpack::Problem)>,
    compressed: usize,
    unpacked: usize,
    opaque: Vec<String>,
}

impl Inspection<'_> {
    /// Applies the built-in rules to everything in `content` and lays it out for the scanner.
    async fn add(&mut self, entry: Entry, content: &[u8]) -> Result<()> {
        if self.sheet.is_none() {
            let work = fsutil::WorkDir::new(&self.ctx.paths.cache)?;
            self.sheet = Some(Sheet {
                data: work.path().join("data"),
                work,
                names: FileNames::default(),
                leaves: vec![],
                bytes: 0,
            });
        }
        let Some(sheet) = &mut self.sheet else { return Ok(()) };
        let index = self.entries.len();
        let external = !matches!(self.engine, Engine::Builtin);
        let (path, hits) = (&entry.path, &mut self.hits);
        let mut parts = 0;
        let mut leaf = |member: &str, content: &[u8]| {
            parts += 1;
            let decoded = decode_utf16(content);
            let content = decoded.as_ref().map_or(content, String::as_bytes);
            hits.extend(builtin(content).into_iter().map(|(rule, line)| Hit {
                entry: index,
                member: member.to_owned(),
                rule: rule.to_owned(),
                line,
            }));
            if external {
                let name = sheet.names.neutral(if member.is_empty() { path } else { member });
                write_scan_file(&sheet.data, sheet.leaves.len(), name, content)?;
                sheet.bytes += content.len() as u64;
            }
            sheet.leaves.push((index, member.to_owned()));
            Ok(())
        };
        if matches!(entry.kind.as_str(), "blob" | "lfs_file") {
            let problems = unpack::unpack(content, self.ctx.config.security.unpack_limits(), &mut leaf)?;
            if parts > 1 || !problems.is_empty() {
                self.compressed += 1;
                self.unpacked += parts - 1;
            } else if unpack::looks_opaque(content) {
                self.opaque.push(safe_path(path, ""));
            }
            self.problems.extend(problems.into_iter().map(|p| (index, p)));
        } else {
            leaf("", content)?;
        }
        let full = sheet.bytes > BATCH_BYTES || sheet.leaves.len() > BATCH_FILES;
        self.entries.push(entry);
        if full {
            self.flush().await?;
        }
        Ok(())
    }

    async fn flush(&mut self) -> Result<()> {
        let Some(sheet) = self.sheet.take() else { return Ok(()) };
        if matches!(self.engine, Engine::Builtin) {
            return Ok(());
        }
        let found = run_engine(
            self.engine,
            &sheet.data,
            sheet.work.path(),
            &sheet.names,
            sheet.leaves.len(),
        )
        .await?;
        self.hits.extend(found.into_iter().map(|(leaf, rule, line)| {
            let (entry, member) = sheet.leaves[leaf].clone();
            Hit {
                entry,
                member,
                rule,
                line,
            }
        }));
        Ok(())
    }
}

/// A path for messages. The name of a file can be the secret itself.
fn safe_path(path: &str, member: &str) -> String {
    let show = |s: &str, other: &str| {
        if contains_secret(s) || crate::redact::redact(s) != s {
            other.to_owned()
        } else {
            s.to_owned()
        }
    };
    show(path, "(a name that looks like a secret)") + &show(member, "!(a name that looks like a secret)")
}

/// `*` stands for any text, including slashes.
fn matches_pattern(pattern: &str, path: &str) -> bool {
    let mut parts = pattern.split('*');
    let Some(mut rest) = parts.next().and_then(|first| path.strip_prefix(first)) else {
        return false;
    };
    let mut parts: Vec<&str> = parts.collect();
    let Some(last) = parts.pop() else {
        return rest.is_empty();
    };
    for p in parts {
        match rest.find(p) {
            Some(i) => rest = &rest[i + p.len()..],
            None => return false,
        }
    }
    rest.ends_with(last)
}

/// The external scanner that gm would use, or why there is none.
pub async fn external_scanner(ctx: &Ctx) -> Result<std::result::Result<String, String>> {
    let (engine, problems) = Engine::find(ctx).await?;
    Ok(match engine {
        Engine::Gitleaks(_, v) => Ok(format!("gitleaks {v}")),
        Engine::Betterleaks(_, v) => Ok(format!("betterleaks {v}")),
        Engine::Builtin if problems.is_empty() => Err("switched off in security.scanner".into()),
        Engine::Builtin => Err(problems.join("; ")),
    })
}

/// Scans everything reachable from `include` that is not reachable from `exclude`, the names of
/// the files, `ref_names`, the insides of compressed files and the files of Git LFS.
pub async fn scan(ctx: &Ctx, repo: &Repo, r: &ScanRequest<'_>) -> Result<ScanReport> {
    let (engine, problems) = Engine::detect(ctx, r.exposes).await?;
    let mut report = ScanReport {
        engine: engine.name(),
        ..Default::default()
    };
    if matches!(engine, Engine::Builtin) {
        let why = if problems.is_empty() {
            "the settings switch the external secret scanner off".into()
        } else {
            format!("no external secret scanner can be used ({})", problems.join("; "))
        };
        report.warnings.push(format!(
            "{why}, so only gm's own rules were applied; install gitleaks for full coverage"
        ));
    }
    if r.include.is_empty() {
        return Ok(report);
    }
    let objects = repo.git.new_objects(r.include, r.exclude).await?;
    let cache = Cache::open(ctx, &engine);
    let (todo, cached): (Vec<_>, Vec<_>) = objects.into_iter().partition(|(o, _)| !cache.clean.contains(o));
    report.objects_cached = cached.len();
    let oids: Vec<String> = todo.iter().map(|(o, _)| o.clone()).collect();
    let paths: BTreeMap<String, String> = todo.into_iter().collect();
    let (trees, info): (Vec<_>, Vec<_>) = if oids.is_empty() {
        Default::default()
    } else {
        repo.git
            .object_info(&oids)
            .await?
            .into_iter()
            .partition(|(_, t, _)| t == "tree")
    };
    report.objects = info.len();
    report.bytes = info.iter().map(|(_, _, s)| s).sum();
    report.largest_object = info.iter().map(|(_, _, s)| *s).max().unwrap_or(0);

    let mut names: BTreeMap<String, Name> = BTreeMap::new();
    for n in r.ref_names.iter().map(|n| Name::new(n.as_bytes(), None)) {
        names.insert(n.id.clone(), n);
    }
    tree_names(&repo.git, &trees, &mut names).await?;
    let names: Vec<Name> = names.into_values().filter(|n| !cache.clean.contains(&n.id)).collect();

    let mut work = Inspection {
        ctx,
        engine: &engine,
        entries: vec![],
        sheet: None,
        hits: vec![],
        problems: vec![],
        compressed: 0,
        unpacked: 0,
        opaque: vec![],
    };
    let mut pointers: BTreeMap<String, (LfsFile, String)> = BTreeMap::new();
    let mut reader = ObjectReader::open(&repo.git, &info)?;
    while let Some((index, content)) = reader.next().await? {
        let (oid, kind, _) = &info[index];
        let path = paths.get(oid).cloned().unwrap_or_default();
        if kind == "blob"
            && let Some((file, size)) = lfs::parse_pointer(&content)
        {
            report.lfs_pointers += 1;
            let lfs = LfsFile {
                oid: file.clone(),
                size,
                path: safe_path(&path, ""),
            };
            pointers.entry(file).or_insert((lfs, oid.clone()));
        }
        let entry = Entry {
            id: oid.clone(),
            object: oid.clone(),
            kind: kind.clone(),
            path,
        };
        work.add(entry, &content).await?;
    }
    // Never cached as clean: the next scan must find the files behind the pointers again.
    let mut open: HashSet<String> = pointers.values().map(|(_, blob)| blob.clone()).collect();
    lfs_files(repo, r, &cache, pointers, &mut work, &mut report).await?;

    let list = work.entries.len();
    if !names.is_empty() {
        let text = names.iter().map(|n| n.text.as_slice()).collect::<Vec<_>>().join(&b'\n');
        let entry = Entry {
            id: String::new(),
            object: String::new(),
            kind: "names".into(),
            path: String::new(),
        };
        work.add(entry, &text).await?;
    }
    work.flush().await?;

    let mut found: BTreeMap<(String, String, u64), Finding> = BTreeMap::new();
    for hit in &work.hits {
        let (id, line, finding) = if hit.entry == list {
            let i = usize::try_from(hit.line).unwrap_or(1).clamp(1, names.len()) - 1;
            let n = &names[i];
            let finding = Finding {
                fingerprint: fingerprint(&n.id, 1),
                rules: vec![],
                object: n.tree.clone().unwrap_or_default(),
                object_type: if n.tree.is_some() { "file_name" } else { "ref_name" }.into(),
                // The name itself is the secret.
                path: if n.tree.is_some() {
                    "(the name of an entry in this tree)"
                } else {
                    "(the name of a branch or tag)"
                }
                .into(),
                line: 1,
            };
            (n.id.clone(), 1, finding)
        } else {
            let e = &work.entries[hit.entry];
            let inside = if hit.member.is_empty() {
                e.id.clone()
            } else {
                format!("{}\0{}", e.id, hit.member)
            };
            let finding = Finding {
                fingerprint: fingerprint(&inside, hit.line),
                rules: vec![],
                object: e.object.clone(),
                object_type: e.kind.clone(),
                path: safe_path(&e.path, &hit.member),
                line: hit.line,
            };
            (e.id.clone(), hit.line, finding)
        };
        open.insert(id.clone());
        let entry = found.entry((id, hit.member.clone(), line)).or_insert(finding);
        if !entry.rules.contains(&hit.rule) {
            entry.rules.push(hit.rule.clone());
        }
    }
    let mut closed: BTreeMap<usize, Uninspected> = BTreeMap::new();
    for (index, p) in &work.problems {
        let e = &work.entries[*index];
        open.insert(e.id.clone());
        let entry = closed.entry(*index).or_insert_with(|| Uninspected {
            fingerprint: hex::encode(&Sha256::digest(format!("gm-uninspectable\0{}", e.id))[..12]),
            object: e.object.clone(),
            object_type: e.kind.clone(),
            path: safe_path(&e.path, ""),
            reason: p.reason,
            details: vec![],
        });
        if entry.details.len() < 5 {
            entry.details.push(format!(
                "{} {}{}",
                p.format,
                p.reason.text(),
                match safe_path("", &p.member).trim_start_matches('!') {
                    "" => String::new(),
                    place => format!(" (inside: {place})"),
                }
            ));
        }
    }

    let mut clean: Vec<String> = work.entries[..list]
        .iter()
        .map(|e| &e.id)
        .chain(names.iter().map(|n| &n.id))
        .filter(|id| !open.contains(*id))
        .cloned()
        .collect();
    // A tree is clean only when every name in it is.
    if !found.values().any(|f| f.object_type == "file_name") {
        clean.extend(trees.into_iter().map(|(o, _, _)| o));
    }
    cache.add(&clean);

    report.compressed_files = work.compressed;
    report.unpacked_files = work.unpacked;
    if !work.opaque.is_empty() {
        report.warnings.push(format!(
            "{} file(s) look compressed or encrypted, but their format is unknown, so only the raw bytes were scanned: {}",
            work.opaque.len(),
            work.opaque.iter().take(5).cloned().collect::<Vec<_>>().join(", ")
        ));
    }
    let allowed = load_allowed(repo)?;
    (report.allowed, report.findings) = found.into_values().partition(|f| allowed.contains_key(&f.fingerprint));
    let patterns = repo.config()?.uninspectable_paths;
    (report.uninspectable_allowed, report.uninspectable) = closed
        .into_values()
        .partition(|u| allowed.contains_key(&u.fingerprint) || patterns.iter().any(|p| matches_pattern(p, &u.path)));
    let sent = if ctx.config.security.uninspectable == Uninspectable::Warn {
        report
            .uninspectable
            .iter()
            .chain(&report.uninspectable_allowed)
            .collect()
    } else {
        report.uninspectable_allowed.iter().collect::<Vec<_>>()
    };
    if !sent.is_empty() {
        report.warnings.push(format!(
            "{} accepted file(s) could not be checked for secrets: {}",
            sent.len(),
            sent.iter()
                .take(5)
                .map(|u| u.path.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    Ok(report)
}

/// Reads the files behind the pointers and scans them like any other file.
async fn lfs_files(
    repo: &Repo,
    r: &ScanRequest<'_>,
    cache: &Cache,
    pointers: BTreeMap<String, (LfsFile, String)>,
    work: &mut Inspection<'_>,
    report: &mut ScanReport,
) -> Result<()> {
    if pointers.is_empty() || matches!(r.lfs, LfsMode::Pointers) {
        return Ok(());
    }
    let store = lfs::store(repo).await?;
    if let LfsMode::Files {
        fetch_from: Some(remote),
    } = &r.lfs
    {
        let missing: Vec<LfsFile> = pointers.values().map(|(f, _)| f.clone()).collect();
        // git-lfs cannot read a primary that is storage or stands behind a Git helper.
        let url = repo.remote_url(remote).await.ok();
        let url = url
            .and_then(|u| RemoteUrl::parse(&u, &work.ctx.config.security.allowed_schemes).ok())
            .filter(stage::is_stored);
        let got = match &url {
            Some(u) => match stage::Storage::new(work.ctx, u).await {
                Ok(s) => s.download_lfs(&repo.git, &store, &missing).await.map(drop),
                Err(e) => Err(e),
            },
            None => lfs::fetch(&repo.git, &store, lfs::Server::Remote(remote), &missing).await,
        };
        if let Err(e) = got {
            report
                .warnings
                .push(format!("Git LFS files could not be fetched from {remote}: {e}"));
        }
    }
    let max = work.ctx.config.security.max_lfs_file_bytes;
    let mut absent = 0;
    for (oid, (file, blob)) in pointers {
        let entry = Entry {
            id: oid.clone(),
            object: blob,
            kind: "lfs_file".into(),
            path: file.path.clone(),
        };
        let here = lfs::object_path(&store, &oid).exists();
        if here && cache.clean.contains(&oid) {
            report.lfs_files.push(file);
            continue;
        }
        let reason = match lfs::read(&store, &oid, max)? {
            Some(lfs::Contents::Data(data)) => {
                work.add(entry, &data).await?;
                report.bytes += data.len() as u64;
                report.lfs_files.push(file);
                continue;
            }
            Some(lfs::Contents::TooLarge) => {
                // It exists, so it can be sent after somebody accepted it.
                report.lfs_files.push(file);
                Reason::TooLarge
            }
            Some(lfs::Contents::Damaged) => Reason::Damaged,
            None if matches!(r.lfs, LfsMode::Local) => {
                absent += 1;
                continue;
            }
            None => Reason::Missing,
        };
        let index = work.entries.len();
        work.entries.push(entry);
        work.problems.push((
            index,
            unpack::Problem {
                reason,
                format: "Git LFS file",
                member: String::new(),
            },
        ));
    }
    if absent > 0 {
        report.warnings.push(format!(
            "{absent} Git LFS file(s) are not on this computer and were not scanned; `git lfs fetch --all` gets them"
        ));
    }
    Ok(())
}

/// Runs the external scanner over the extracted files and returns `(index, rule, line)`.
async fn run_engine(
    engine: &Engine,
    data: &Path,
    work: &Path,
    files: &FileNames,
    entries: usize,
) -> Result<Vec<(usize, String, u64)>> {
    let unknown = || GmError::new(ErrorCode::ScanFailed, "the scanner reported an unknown file");
    // Planted secrets prove that the scanner really looked at this batch with working rules, and
    // that it does not skip any kind of file name in it.
    let canary = data.join("canary");
    let mut missing = HashSet::new();
    for (i, name) in files.0.iter().enumerate() {
        let dir = canary.join(i.to_string());
        std::fs::create_dir_all(&dir)?;
        std::fs::write(dir.join(name), format!("\ntoken = \"ghp_{}\"\n", canary_value()?))?;
        missing.insert(i);
    }
    let mut hits = vec![];
    for (file, rule, line) in engine.run(data, work).await? {
        let relative = file.strip_prefix(data).unwrap_or(&file);
        let mut parts = relative
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned());
        let first = parts.next().ok_or_else(unknown)?;
        if first == "canary" {
            // A rule for the file name alone does not prove that the content was read.
            if line > 1 {
                missing.remove(&parts.next().and_then(|n| n.parse().ok()).ok_or_else(unknown)?);
            }
        } else {
            let index: usize = first.parse().ok().filter(|i| *i < entries).ok_or_else(unknown)?;
            // Every file starts with one extra line; see `write_scan_file`.
            hits.push((index, rule, line.saturating_sub(1).max(1)));
        }
    }
    if !missing.is_empty() {
        return Err(
            GmError::new(ErrorCode::ScanFailed, "the scanner missed a planted test secret")
                .cause("its rules may be replaced or disabled")
                .hint("reinstall the scanner, or choose another with `gm config set --global security.scanner`"),
        );
    }
    Ok(hits)
}

pub fn fingerprint(oid: &str, line: u64) -> String {
    hex::encode(&Sha256::digest(format!("{oid}\0{line}"))[..12])
}

/// For official tools that publish the commits of a local repository by themselves, while they
/// create a remote one. Later pushes would find the commits there already and not scan them.
pub async fn before_publication(ctx: &Ctx, repo: &Repo, rev: &str) -> Result<ScanReport> {
    let tip = repo
        .git
        .ok([
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{rev}^{{commit}}"),
        ])
        .await?;
    let refs = crate::git::Refs::from([(rev.to_owned(), tip.clone())]);
    crate::policy::Taint::load(ctx, repo)?
        .refuse(repo, &refs, "the new repository")
        .await?;
    let request = ScanRequest {
        include: &[tip],
        ref_names: &[rev.to_owned()],
        exposes: true,
        ..Default::default()
    };
    let report = scan(ctx, repo, &request).await?;
    verdict(ctx, &report)?;
    Ok(report)
}

pub fn secrets_error(report: &ScanReport) -> GmError {
    GmError::new(
        ErrorCode::SecretsDetected,
        format!("{} possible secret(s) found in the data to send; nothing was sent", report.findings.len()),
    )
    .hint("revoke any real credential first, then remove it from the history. For a false positive, run `gm scan allow <fingerprint> --reason <text>`")
    .details(serde_json::json!({
        "engine": report.engine,
        "findings": report.findings,
        "uninspectable": report.uninspectable,
    }))
}

pub fn uninspectable_error(report: &ScanReport) -> GmError {
    let first = report
        .uninspectable
        .first()
        .map(|u| format!("{}: {}", u.path, u.details.join("; ")))
        .unwrap_or_default();
    GmError::new(
        ErrorCode::Uninspectable,
        format!(
            "{} file(s) could not be checked for secrets; nothing was sent",
            report.uninspectable.len()
        ),
    )
    .cause(first)
    .hint("look at each file. If it may be sent, run `gm scan allow <fingerprint> --reason <text>`, or name its place with `gm config set uninspectable_paths <pattern>...`. `security.uninspectable` changes the rule for all repositories")
    .details(serde_json::json!({ "engine": report.engine, "uninspectable": report.uninspectable }))
}

/// The error for a report that must stop a transfer. Every caller that sends data uses this.
pub fn verdict(ctx: &Ctx, report: &ScanReport) -> Result<()> {
    if !report.findings.is_empty() {
        Err(secrets_error(report))
    } else if !report.uninspectable.is_empty() && ctx.config.security.uninspectable == Uninspectable::Refuse {
        Err(uninspectable_error(report))
    } else {
        Ok(())
    }
}

fn canary_value() -> Result<String> {
    // 36 characters with high entropy; never a real token.
    const SET: &[u8] = b"abcdefghijkmnopqrstuvwxyzABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    let mut raw = [0u8; 36];
    getrandom::fill(&mut raw).map_err(|e| GmError::new(ErrorCode::Internal, "no system randomness").cause(e))?;
    Ok(raw
        .iter()
        .enumerate()
        .map(|(i, b)| SET[(*b as usize + i * 7) % SET.len()] as char)
        .collect())
}

/// Names under which the scanner sees files.
#[derive(Default)]
struct FileNames(BTreeSet<&'static str>);

impl FileNames {
    /// Scanners skip whole files because of their name, for example lock files and images, and a
    /// secret in them would leave unseen. So they get a neutral name, except where a rule looks
    /// for the name itself.
    fn neutral(&mut self, path: &str) -> &'static str {
        const KNOWN: &[(&str, &str)] = &[
            ("/nuget.config", "nuget.config"),
            ("/.coveralls.yml", ".coveralls.yml"),
            ("/nx.json", "nx.json"),
            (".php", "object.php"),
            (".tf", "object.tf"),
            (".hcl", "object.hcl"),
            (".yaml", "object.yaml"),
            (".yml", "object.yml"),
            (".p12", "object.p12"),
            (".pfx", "object.pfx"),
        ];
        let path = format!("/{}", path.to_ascii_lowercase());
        let name = KNOWN
            .iter()
            .find(|(end, _)| path.ends_with(end))
            .map_or("object", |(_, n)| n);
        self.0.insert(name);
        name
    }
}

/// Files start with an empty line. Without it the scanner would recognise binary formats such as
/// PDF by their first bytes and skip them.
fn write_scan_file(dir: &Path, index: usize, name: &str, content: &[u8]) -> Result<()> {
    use std::io::Write;
    let parent = dir.join(index.to_string());
    std::fs::create_dir_all(&parent)?;
    let mut f = std::fs::File::create(parent.join(name))?;
    f.write_all(b"\n")?;
    f.write_all(content)?;
    Ok(())
}

/// Text in UTF-16, which some Windows programs write. Scanners see only bytes.
fn decode_utf16(content: &[u8]) -> Option<String> {
    let sample = &content[..content.len().min(4096)];
    let zeros = |odd: usize| sample.iter().skip(odd).step_by(2).filter(|b| **b == 0).count() * 2;
    let little = match content {
        [0xff, 0xfe, ..] => true,
        [0xfe, 0xff, ..] => false,
        // Mostly Latin text without a mark at the start.
        _ if sample.len() >= 16 && zeros(1) > sample.len() * 7 / 10 && zeros(0) < sample.len() / 10 => true,
        _ if sample.len() >= 16 && zeros(0) > sample.len() * 7 / 10 && zeros(1) < sample.len() / 10 => false,
        _ => return None,
    };
    let units: Vec<u16> = content
        .as_chunks::<2>()
        .0
        .iter()
        .map(|p| {
            if little {
                u16::from_le_bytes([p[0], p[1]])
            } else {
                u16::from_be_bytes([p[0], p[1]])
            }
        })
        .collect();
    Some(String::from_utf16_lossy(&units))
}

/// Reads objects with one Git process.
pub(crate) struct ObjectReader<'a> {
    list: &'a [(String, String, u64)],
    at: usize,
    child: Option<(tokio::process::Child, BufReader<tokio::process::ChildStdout>)>,
}

impl<'a> ObjectReader<'a> {
    pub(crate) fn open(git: &Git, list: &'a [(String, String, u64)]) -> Result<Self> {
        if list.is_empty() {
            return Ok(Self {
                list,
                at: 0,
                child: None,
            });
        }
        let mut child = git
            .cmd(["cat-file", "--batch"])
            .command()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let mut stdin = child.stdin.take().expect("piped");
        let request: String = list.iter().map(|(o, _, _)| format!("{o}\n")).collect();
        tokio::spawn(async move {
            let _ = stdin.write_all(request.as_bytes()).await;
        });
        let out = BufReader::new(child.stdout.take().expect("piped"));
        Ok(Self {
            list,
            at: 0,
            child: Some((child, out)),
        })
    }

    /// The position in the list and the content, or nothing after the last object.
    pub(crate) async fn next(&mut self) -> Result<Option<(usize, Vec<u8>)>> {
        let bad = |m: &str| GmError::new(ErrorCode::ScanFailed, "cannot read objects for the scan").cause(m);
        let Some((child, out)) = &mut self.child else {
            return Ok(None);
        };
        let Some((oid, _, size)) = self.list.get(self.at) else {
            let status = child.wait().await?;
            self.child = None;
            return if status.success() {
                Ok(None)
            } else {
                Err(bad("git cat-file failed"))
            };
        };
        let mut header = String::new();
        out.read_line(&mut header).await?;
        if !header.starts_with(oid.as_str()) || !header.trim_end().ends_with(&format!(" {size}")) {
            return Err(bad("unexpected reply from git cat-file"));
        }
        let mut content = vec![0u8; usize::try_from(*size).map_err(|_| bad("object too large"))? + 1];
        out.read_exact(&mut content).await?;
        content.pop();
        self.at += 1;
        Ok(Some((self.at - 1, content)))
    }
}

/// Collects the names in tree objects, each one once.
async fn tree_names(git: &Git, trees: &[(String, String, u64)], names: &mut BTreeMap<String, Name>) -> Result<()> {
    let mut seen: HashSet<Vec<u8>> = HashSet::new();
    let mut reader = ObjectReader::open(git, trees)?;
    while let Some((index, content)) = reader.next().await? {
        let oid = &trees[index].0;
        let mut rest = content.as_slice();
        // `<mode> <name>\0<binary object ID>`
        while !rest.is_empty() {
            let damaged = || GmError::new(ErrorCode::ScanFailed, format!("cannot read the tree {oid}"));
            let end = rest.iter().position(|b| *b == 0).ok_or_else(damaged)?;
            let space = rest[..end].iter().position(|b| *b == b' ').ok_or_else(damaged)?;
            let name = &rest[space + 1..end];
            if !seen.contains(name) {
                seen.insert(name.to_vec());
                let n = Name::new(name, Some(oid));
                names.entry(n.id.clone()).or_insert(n);
            }
            rest = rest.get(end + 1 + oid.len() / 2..).ok_or_else(damaged)?;
        }
    }
    Ok(())
}

struct Cache {
    path: PathBuf,
    clean: HashSet<String>,
}
impl Cache {
    fn open(ctx: &Ctx, engine: &Engine) -> Self {
        let key = hex::encode(&Sha256::digest(format!("{}|{RULES_VERSION}", engine.name()))[..8]);
        let path = ctx.paths.cache.join("clean-objects").join(key);
        let clean = std::fs::read_to_string(&path)
            .map(|t| t.lines().filter(|l| crate::git::is_oid(l)).map(str::to_owned).collect())
            .unwrap_or_default();
        Self { path, clean }
    }
    /// Best effort: a lost cache only costs time.
    fn add(&self, oids: &[String]) {
        use std::io::Write;
        let Some(dir) = self.path.parent() else { return };
        if oids.is_empty() || fsutil::private_dir(dir).is_err() {
            return;
        }
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&self.path) {
            let _ = f.write_all((oids.join("\n") + "\n").as_bytes());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules(text: &str) -> Vec<&'static str> {
        builtin(text.as_bytes()).into_iter().map(|(r, _)| r).collect()
    }

    #[test]
    fn builtin_rules_find_keys_and_skip_placeholders() {
        assert_eq!(rules(&format!("k=nsec1{}", "q9x4z".repeat(11) + "q9x")), ["nostr-nsec"]);
        assert_eq!(
            rules(&format!("npub1{}", "q9x4z".repeat(11) + "q9x")),
            Vec::<&str>::new()
        );
        assert_eq!(
            rules(&format!("-----BEGIN {}-----\nMIIEvQIBADANBgkqhkiG", "PRIVATE KEY")),
            ["private-key"]
        );
        assert_eq!(
            rules(&format!("t = ghp_{}", "aB3dE5fG7hI9jK1mN3pQ5rS7tU9vW1xY3zA5")),
            ["github-token"]
        );
        assert_eq!(rules("password = \"xxxxxxxxxxxxxxxx\""), Vec::<&str>::new());
        assert_eq!(rules(concat!("AKIAIOSFODNN7", "EXAMPLE")), Vec::<&str>::new());
        assert_eq!(rules("https://user:${PASSWORD}@example.com"), Vec::<&str>::new());
    }

    #[test]
    fn line_numbers_are_one_based() {
        let text = format!("a\nb\nghp_{}\n", "aB3dE5fG7hI9jK1mN3pQ5rS7tU9vW1xY3zA5");
        assert_eq!(builtin(text.as_bytes()), [("github-token", 3)]);
    }

    #[test]
    fn scanners_see_only_neutral_names() {
        let mut files = FileNames::default();
        for p in [
            "../../etc/passwd/..",
            "a/package-lock.json",
            "x/$(id).png",
            "a\0b",
            "",
            "my-nx.json",
        ] {
            assert_eq!(files.neutral(p), "object");
        }
        assert_eq!(files.neutral("dir/Key.P12"), "object.p12");
        assert_eq!(files.neutral("pnpm-lock.yaml"), "object.yaml");
        assert_eq!(files.neutral("NuGet.Config"), "nuget.config");
        assert_eq!(files.0.len(), 4);
    }

    #[test]
    fn utf16_text_is_decoded() {
        let bytes = |text: &str, little: bool| -> Vec<u8> {
            text.encode_utf16()
                .flat_map(|u| if little { u.to_le_bytes() } else { u.to_be_bytes() })
                .collect()
        };
        let text = "\u{feff}first line\nsecond line";
        assert!(decode_utf16(&bytes(text, true)).unwrap().ends_with("\nsecond line"));
        assert!(decode_utf16(&bytes(text, false)).unwrap().ends_with("\nsecond line"));
        assert_eq!(
            decode_utf16(&bytes("no mark at the start", true)).unwrap(),
            "no mark at the start"
        );
        assert_eq!(decode_utf16(b"plain text that is long enough"), None);
        assert_eq!(decode_utf16(&[0; 64]), None);
    }
}
