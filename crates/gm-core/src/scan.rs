//! Secret detection over every object that a push would transfer.
//!
//! An established scanner (gitleaks or betterleaks) does most of the work. GM's own rules run
//! in addition, because neither scanner knows Nostr keys and some provider tokens.

use crate::config::{RequireExternal, ScannerChoice};
use crate::ctx::Ctx;
use crate::error::{ErrorCode, GmError, Result};
use crate::exec::{Cmd, which};
use crate::fsutil;
use crate::git::{Git, Repo};
use regex::bytes::Regex;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::LazyLock;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

/// Changes whenever the built-in rules change, so cached results are discarded.
const RULES_VERSION: &str = "2";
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

#[derive(Debug, Clone, Serialize, Default)]
pub struct ScanReport {
    pub engine: String,
    pub objects: usize,
    pub objects_cached: usize,
    pub bytes: u64,
    pub findings: Vec<Finding>,
    pub allowed: Vec<Finding>,
    /// Git LFS pointers. Their contents are not part of the Git objects and were not scanned.
    pub lfs_pointers: usize,
    /// Archives and other compressed files, whose contents were not scanned.
    pub compressed_files: usize,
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

/// Adds or removes an accepted finding. Every change is appended to an audit log.
pub fn set_allowed(repo: &Repo, fingerprint: &str, entry: Option<Allowed>) -> Result<bool> {
    let path = allow_path(repo);
    let _lock = fsutil::Lock::acquire(&path.with_extension("lock"), "the accepted findings")?;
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

    async fn detect(ctx: &Ctx, exposes: bool) -> Result<Self> {
        let choice = ctx.config.security.scanner;
        let install = "install gitleaks (`pacman -S gitleaks`) or betterleaks 2 or later";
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
            if !out.ok() || found < minimum {
                problems.push(format!("{tool} {version:?} is older than {}.{}", minimum.0, minimum.1));
                continue;
            }
            return Ok(if tool == "gitleaks" {
                Self::Gitleaks(path, version)
            } else {
                Self::Betterleaks(path, version)
            });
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
            .hint(install));
        }
        Ok(Self::Builtin)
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

/// Scans everything reachable from `include` that is not reachable from `exclude`, the names of
/// the files, and `ref_names`.
pub async fn scan(
    ctx: &Ctx,
    repo: &Repo,
    include: &[String],
    exclude: &[String],
    ref_names: &[String],
    exposes: bool,
) -> Result<ScanReport> {
    let engine = Engine::detect(ctx, exposes).await?;
    let mut report = ScanReport {
        engine: engine.name(),
        ..Default::default()
    };
    if matches!(engine, Engine::Builtin) {
        report.warnings.push(
            "no external secret scanner is installed, so only gm's own rules were applied; install gitleaks for full coverage".into(),
        );
    }
    if include.is_empty() {
        return Ok(report);
    }
    let objects = repo.git.new_objects(include, exclude).await?;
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
    for n in ref_names.iter().map(|n| Name::new(n.as_bytes(), None)) {
        names.insert(n.id.clone(), n);
    }
    tree_names(&repo.git, &trees, &mut names).await?;
    let names: Vec<Name> = names.into_values().filter(|n| !cache.clean.contains(&n.id)).collect();

    let mut found: BTreeMap<(String, u64), Finding> = BTreeMap::new();
    let mut clean = vec![];
    let mut start = 0;
    let mut names_done = names.is_empty();
    while start < info.len() || !names_done {
        let mut end = start;
        let mut size = 0;
        while end < info.len() && end - start < BATCH_FILES && (end == start || size + info[end].2 <= BATCH_BYTES) {
            size += info[end].2;
            end += 1;
        }
        let batch = &info[start..end];
        let work = crate::fsutil::WorkDir::new(&ctx.paths.cache)?;
        let data = work.path().join("data");
        let mut files = FileNames::default();
        let mut hits = extract(&repo.git, batch, &paths, &data, &mut files, &mut report).await?;
        if !names_done {
            // The names follow the objects as one more file.
            let text = names.iter().map(|n| n.text.as_slice()).collect::<Vec<_>>().join(&b'\n');
            hits.extend(builtin(&text).into_iter().map(|(r, l)| (batch.len(), r.to_owned(), l)));
            write_scan_file(&data, batch.len(), files.neutral(""), &text)?;
        }
        if !matches!(engine, Engine::Builtin) {
            let entries = batch.len() + usize::from(!names_done);
            hits.extend(run_engine(&engine, &data, work.path(), &files, entries).await?);
        }
        let dirty: HashSet<usize> = hits.iter().map(|(i, _, _)| *i).collect();
        clean.extend(
            (0..batch.len())
                .filter(|i| !dirty.contains(i))
                .map(|i| batch[i].0.clone()),
        );
        let mut dirty_names = HashSet::new();
        for (index, rule, line) in hits {
            let (id, line, finding) = if index == batch.len() {
                let i = usize::try_from(line).unwrap_or(1).clamp(1, names.len()) - 1;
                let n = &names[i];
                dirty_names.insert(i);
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
                let (oid, kind, _) = &batch[index];
                let finding = Finding {
                    fingerprint: fingerprint(oid, line),
                    rules: vec![],
                    object: oid.clone(),
                    object_type: kind.clone(),
                    path: paths.get(oid).cloned().unwrap_or_default(),
                    line,
                };
                (oid.clone(), line, finding)
            };
            let entry = found.entry((id, line)).or_insert(finding);
            if !entry.rules.contains(&rule) {
                entry.rules.push(rule);
            }
        }
        if !names_done {
            clean.extend(
                (0..names.len())
                    .filter(|i| !dirty_names.contains(i))
                    .map(|i| names[i].id.clone()),
            );
            names_done = true;
        }
        start = end;
    }
    // A tree is clean only when every name in it is.
    if !found.values().any(|f| f.object_type == "file_name") {
        clean.extend(trees.into_iter().map(|(o, _, _)| o));
    }
    cache.add(&clean);
    if report.compressed_files > 0 {
        report.warnings.push(format!(
            "{} compressed file(s) were not unpacked, so secrets inside them would not be found",
            report.compressed_files
        ));
    }
    let allowed = load_allowed(repo)?;
    (report.allowed, report.findings) = found.into_values().partition(|f| allowed.contains_key(&f.fingerprint));
    Ok(report)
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

pub fn secrets_error(report: &ScanReport) -> GmError {
    GmError::new(
        ErrorCode::SecretsDetected,
        format!("{} possible secret(s) found in the data to send; nothing was sent", report.findings.len()),
    )
    .hint("revoke any real credential first, then remove it from the history. For a false positive, run `gm scan allow <fingerprint> --reason <text>`")
    .details(serde_json::json!({ "engine": report.engine, "findings": report.findings }))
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

fn is_compressed(content: &[u8]) -> bool {
    [
        b"PK\x03\x04".as_slice(),
        b"\x1f\x8b",
        b"\xfd7zXZ\0",
        b"\x28\xb5\x2f\xfd",
        b"BZh",
        b"7z\xbc\xaf\x27\x1c",
        b"Rar!\x1a\x07",
    ]
    .iter()
    .any(|m| content.starts_with(m))
}

/// Reads objects in one Git process and hands each to `each`.
async fn read_objects(
    git: &Git,
    batch: &[(String, String, u64)],
    mut each: impl FnMut(usize, Vec<u8>) -> Result<()>,
) -> Result<()> {
    if batch.is_empty() {
        return Ok(());
    }
    let bad = |m: &str| GmError::new(ErrorCode::ScanFailed, "cannot read objects for the scan").cause(m);
    let mut child = git
        .cmd(["cat-file", "--batch"])
        .command()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let mut stdin = child.stdin.take().expect("piped");
    let request: String = batch.iter().map(|(o, _, _)| format!("{o}\n")).collect();
    let writer = tokio::spawn(async move {
        let _ = stdin.write_all(request.as_bytes()).await;
    });
    let mut out = BufReader::new(child.stdout.take().expect("piped"));
    for (index, (oid, _, size)) in batch.iter().enumerate() {
        let mut header = String::new();
        out.read_line(&mut header).await?;
        if !header.starts_with(oid.as_str()) || !header.trim_end().ends_with(&format!(" {size}")) {
            return Err(bad("unexpected reply from git cat-file"));
        }
        let mut content = vec![0u8; usize::try_from(*size).map_err(|_| bad("object too large"))? + 1];
        out.read_exact(&mut content).await?;
        content.pop();
        each(index, content)?;
    }
    writer.await.ok();
    if !child.wait().await?.success() {
        return Err(bad("git cat-file failed"));
    }
    Ok(())
}

/// Writes objects as `<index>/<neutral name>` and applies the built-in rules on the way.
async fn extract(
    git: &Git,
    batch: &[(String, String, u64)],
    paths: &BTreeMap<String, String>,
    dir: &Path,
    files: &mut FileNames,
    report: &mut ScanReport,
) -> Result<Vec<(usize, String, u64)>> {
    let mut hits = vec![];
    read_objects(git, batch, |index, content| {
        let (oid, kind, _) = &batch[index];
        if content.len() < 1024 && content.starts_with(b"version https://git-lfs.github.com/spec/") {
            report.lfs_pointers += 1;
        }
        if kind == "blob" && is_compressed(&content) {
            report.compressed_files += 1;
        }
        let content = decode_utf16(&content).map_or(content, String::into_bytes);
        hits.extend(builtin(&content).into_iter().map(|(r, l)| (index, r.to_owned(), l)));
        let name = files.neutral(paths.get(oid).map_or("", String::as_str));
        write_scan_file(dir, index, name, &content)
    })
    .await?;
    Ok(hits)
}

/// Collects the names in tree objects, each one once.
async fn tree_names(git: &Git, trees: &[(String, String, u64)], names: &mut BTreeMap<String, Name>) -> Result<()> {
    let mut seen: HashSet<Vec<u8>> = HashSet::new();
    read_objects(git, trees, |index, content| {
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
        Ok(())
    })
    .await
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
