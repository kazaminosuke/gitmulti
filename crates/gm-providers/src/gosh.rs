use crate::*;
use async_trait::async_trait;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

pub struct Gosh;

const NETWORK: &str = "network.gosh.sh";
/// The system contract of GOSH 6.2.0, as the official web application names it.
const ROOT: &str = "0:80edc82896a1317b75a38952745e1746ca2dc9385bc7727ddddf05ec4d05045c";

static D: Descriptor = Descriptor {
    id: "gosh",
    name: "GOSH",
    kind: Kind::Decentralized,
    maturity: Maturity::Experimental,
    evidence: Evidence::SourceRead,
    default_enabled: false,
    public_only: true,
    permanent: true,
    hosts: &[],
    schemes: &["gosh"],
    homepage: "https://gosh.sh",
    tools: &[
        Tool::new("git-remote-gosh", "https://github.com/gosh-sh/gosh").version(&["--version"], "6.1.0", ""),
        Tool::new(
            "ever-cli",
            "https://github.com/everx-labs/ever-cli/releases (creates and lists repositories)",
        )
        .version(&["--version"], "0.40.0", "0.44.0"),
    ],
    token: None,
    limits: limits("unknown"),
    features: |c| {
        match c {
        Capability::AuthStatus
        | Capability::Identities
        | Capability::IdentityExport
        | Capability::IdentityImport => Feature::MOCK,
        Capability::IdentityCreate => Feature::impossible(
            "an account is a contract on the chain that GOSH's own onboarding service at app.gosh.sh deploys and pays for; its tools cannot do that",
        ),
        Capability::Login => Feature::impossible(
            "there is no session: the key in ~/.gosh/config.json is the account; use `gm account import gosh`",
        ),
        Capability::Logout => KEY_IS_ACCOUNT,
        Capability::RepoCreate => Feature::MOCK.note(
            "calls the contract with `ever-cli`; works in an organisation of which you are the only member, otherwise its members have to vote on the website",
        ),
        Capability::PrivateRepos => Feature::impossible("the data is stored on a public blockchain"),
        Capability::Lfs => NO_LFS,
        _ => Feature::MOCK,
    }
    },
    notes: &[
        "On 2026-12-31 the servers of the network (network.gosh.sh and its three nodes) refused every connection, and the source repository had no push since August 2024.",
        "URL: gosh://<system contract>/<organisation>/<repository>.",
        "Pushes cost tokens of the organisation's wallet.",
    ],
};

const HEADER: &str =
    r#""ABI version":2,"version":"2.3","header":["pubkey","time","expire"],"data":[],"events":[],"fields":[]"#;

/// Only the functions that gm calls. The number of a function follows from its signature.
fn abi(functions: &str) -> String {
    format!("{{{HEADER},\"functions\":[{functions}]}}")
}
const GET_DAO: &str = r#"{"name":"getAddrDao","inputs":[{"name":"name","type":"string"}],"outputs":[{"name":"value0","type":"address"}]}"#;
const GET_REPO: &str = r#"{"name":"getAddrRepository","inputs":[{"name":"name","type":"string"},{"name":"dao","type":"string"}],"outputs":[{"name":"value0","type":"address"}]}"#;
const GET_CODE: &str = r#"{"name":"getRepoDaoCode","inputs":[{"name":"dao","type":"address"}],"outputs":[{"name":"value0","type":"cell"}]}"#;
const GET_WALLET: &str = r#"{"name":"getAddrWallet","inputs":[{"name":"pubaddr","type":"address"},{"name":"dao","type":"address"},{"name":"index","type":"uint128"}],"outputs":[{"name":"value0","type":"address"}]}"#;
const DETAILS: &str = r#"{"name":"getDetails","inputs":[],"outputs":[{"name":"description","type":"string"},{"name":"name","type":"string"},{"components":[{"name":"branchname","type":"string"},{"name":"commitaddr","type":"address"},{"name":"commitversion","type":"string"}],"name":"alladress","type":"tuple[]"},{"name":"head","type":"string"},{"name":"hashtag","type":"map(uint256,string)"},{"name":"ready","type":"bool"}]}"#;
const DEPLOY: &str = r#"{"name":"AloneDeployRepository","inputs":[{"name":"nameRepo","type":"string"},{"name":"descr","type":"string"},{"name":"previous","type":"optional(tuple)","components":[{"name":"addr","type":"address"},{"name":"version","type":"string"}]}],"outputs":[]}"#;

fn config_path() -> Result<PathBuf> {
    match std::env::var_os("GOSH_CONFIG_PATH").filter(|v| !v.is_empty()) {
        Some(p) => Ok(p.into()),
        None => Ok(home()?.join(".gosh").join("config.json")),
    }
}

fn load() -> Result<Value> {
    match std::fs::read(config_path()?) {
        // The parser's message could repeat a part of the file, which holds a key.
        Ok(b) => serde_json::from_slice(&b)
            .map_err(|_| GmError::new(ErrorCode::InvalidConfig, "GOSH's config.json is not valid JSON")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(json!({})),
        Err(e) => Err(e.into()),
    }
}

fn network(config: &Value) -> String {
    config["primary-network"].as_str().unwrap_or(NETWORK).to_owned()
}

fn wallet(config: &Value) -> Option<Value> {
    let w = &config["networks"][network(config)]["user-wallet"];
    ["pubkey", "secret", "profile"]
        .iter()
        .all(|k| w[k].as_str().is_some_and(|s| !s.is_empty()))
        .then(|| w.clone())
}

fn node(ctx: &Ctx) -> Result<String> {
    let config = load()?;
    let name = network(&config);
    let own = config["networks"][&name]["endpoints"][0].as_str();
    Ok(ctx.endpoint(D.id, own.unwrap_or(&format!("https://{name}"))))
}

fn chain(ctx: &Ctx) -> Result<Cmd> {
    Ok(program(ctx, &D, "ever-cli")?.args(["--json", "--url", &node(ctx)?]))
}

/// Runs a function of a contract that changes nothing.
async fn get(ctx: &Ctx, address: &str, function: &str, name: &str, args: Value) -> Result<Value> {
    let cmd = chain(ctx)?
        .args(["runx", "--addr", address, "--abi", &abi(function), "-m", name])
        .arg(args.to_string());
    tool_json(&D, &done(&D, "read a contract", cmd).await?)
}

fn value(v: &Value) -> Result<String> {
    v["value0"].as_str().map(Into::into).ok_or_else(|| unknown_format(&D))
}

/// The parts of a name: system contract, organisation, repository.
fn split(name: &str) -> Result<(String, String, String)> {
    let path = name.trim_start_matches("gosh://");
    let (root, rest) = match path.split_once('/') {
        Some((r, rest)) if r.starts_with("0:") => (r, rest),
        _ => (ROOT, path),
    };
    check_repo_name(rest)?;
    let hash = root.strip_prefix("0:").unwrap_or("");
    match rest.split_once('/') {
        Some((dao, short))
            if !short.contains('/') && hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()) =>
        {
            Ok((root.into(), dao.into(), short.into()))
        }
        _ => Err(GmError::new(ErrorCode::Usage, "use ORGANISATION/NAME").target(name)),
    }
}

async fn details(ctx: &Ctx, address: &str, root: &str, dao: &str) -> Result<Option<RepoInfo>> {
    let v = match get(ctx, address, DETAILS, "getDetails", json!({})).await {
        Ok(v) => v,
        Err(e) if e.code == ErrorCode::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let name = v["name"].as_str().ok_or_else(|| unknown_format(&D))?;
    let mut info = repo(
        format!("{dao}/{name}"),
        Some(format!("gosh://{root}/{dao}/{name}")),
        Visibility::Public,
    );
    info.default_branch = v["head"].as_str().filter(|h| !h.is_empty()).map(Into::into);
    Ok(Some(info))
}

/// The hash by which the chain finds all contracts with the same code.
/// Format: https://docs.ton.org/develop/data-formats/cell-boc
fn code_hash(boc: &[u8]) -> Option<String> {
    let number = |at: usize, len: usize| -> Option<usize> {
        boc.get(at..at.checked_add(len)?)?
            .iter()
            .try_fold(0usize, |n, b| n.checked_mul(256)?.checked_add(usize::from(*b)))
    };
    if number(0, 4)? != 0xb5ee_9c72 {
        return None;
    }
    let flags = number(4, 1)?;
    let (indexed, size, offset) = (flags & 0x80 != 0, flags & 7, number(5, 1)?);
    if size == 0 || size > 4 || offset == 0 || offset > 8 {
        return None;
    }
    let cells = number(6, size)?;
    let roots = number(6 + size, size)?;
    let mut at = 6 + 3 * size + offset;
    let root = number(at, size)?;
    at += roots.checked_mul(size)?;
    if indexed {
        at += cells.checked_mul(offset)?;
    }
    let mut list = vec![];
    for _ in 0..cells {
        let (d1, d2) = (number(at, 1)?, number(at + 1, 1)?);
        // Library and pruned cells do not occur in the code of a contract.
        if d1 & 0xf8 != 0 || d1 > 4 {
            return None;
        }
        let data = boc.get(at + 2..at + 2 + (d2 >> 1) + (d2 & 1))?;
        at += 2 + data.len();
        let refs = (0..d1)
            .map(|i| number(at + i * size, size))
            .collect::<Option<Vec<_>>>()?;
        at += d1 * size;
        list.push((d1 as u8, d2 as u8, data, refs));
    }
    // References always point forward.
    let mut known: Vec<Option<(u16, [u8; 32])>> = vec![None; cells];
    for (i, (d1, d2, data, refs)) in list.iter().enumerate().rev() {
        let below = refs
            .iter()
            .map(|r| if *r > i { known.get(*r).copied().flatten() } else { None })
            .collect::<Option<Vec<_>>>()?;
        let mut hash = Sha256::new();
        hash.update([*d1, *d2]);
        hash.update(data);
        for (depth, _) in &below {
            hash.update(depth.to_be_bytes());
        }
        for (_, h) in &below {
            hash.update(h);
        }
        let depth = below.iter().map(|(d, _)| d + 1).max().unwrap_or(0);
        known[i] = Some((depth, hash.finalize().into()));
    }
    known.get(root)?.map(|(_, h)| hex::encode(h))
}

fn from_base64(text: &str) -> Option<Vec<u8>> {
    let mut out = vec![];
    let (mut bits, mut n) = (0u32, 0);
    for c in text.trim_end_matches('=').bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        bits = bits << 6 | u32::from(v);
        n += 6;
        if n >= 8 {
            n -= 8;
            out.push((bits >> n) as u8);
            bits &= (1 << n) - 1;
        }
    }
    Some(out)
}

#[async_trait]
impl Provider for Gosh {
    fn descriptor(&self) -> &'static Descriptor {
        &D
    }

    async fn auth_status(&self, ctx: &Ctx) -> Result<AuthStatus> {
        let mut s = key_status(&D, &self.identities(ctx).await?);
        if !s.authenticated {
            s.detail = Some("no key in GOSH's config.json; create the account at https://app.gosh.sh, then `gm account import gosh`".into());
        }
        Ok(s)
    }

    async fn identities(&self, _ctx: &Ctx) -> Result<Vec<Identity>> {
        let config = load()?;
        Ok(wallet(&config)
            .and_then(|w| Some(identity(w["profile"].as_str()?, Some(network(&config)), true)))
            .into_iter()
            .collect())
    }

    async fn export_identity(&self, _ctx: &Ctx, to: &Path, _phrase: Option<&Secret>) -> Result<()> {
        let w =
            wallet(&load()?).ok_or_else(|| GmError::new(ErrorCode::AuthRequired, "GOSH's config.json has no key"))?;
        write_secret(to, format!("{w:#}\n").as_bytes())
    }

    async fn import_identity(&self, ctx: &Ctx, from: &Path, _new: &NewIdentity) -> Result<LoginOutcome> {
        refuse_second(&D, &self.identities(ctx).await?)?;
        let bad = || {
            GmError::new(
                ErrorCode::Usage,
                "the file needs `pubkey`, `secret` and `profile`, or a whole GOSH config.json",
            )
            .target(from.display().to_string())
        };
        let given: Value = serde_json::from_slice(&std::fs::read(from)?).map_err(|_| bad())?;
        let own = json!({ "networks": { NETWORK: { "user-wallet": given } } });
        let new = wallet(&given).or_else(|| wallet(&own)).ok_or_else(bad)?;
        let mut config = load()?;
        let net = network(&config);
        // Everything else in the file stays.
        config["networks"][&net]["user-wallet"] = new;
        gm_core::fsutil::write_atomic(&config_path()?, format!("{config:#}\n").as_bytes())?;
        Ok(LoginOutcome::Done(self.auth_status(ctx).await?))
    }

    async fn create_repo(&self, ctx: &Ctx, r: &CreateRepo) -> Result<RepoInfo> {
        need_public(&D, r)?;
        let (root, dao, name) = split(&r.name)?;
        let key = wallet(&load()?).ok_or_else(|| {
            GmError::new(ErrorCode::AuthRequired, "GOSH's config.json has no key").hint("run `gm account import gosh`")
        })?;
        let address = value(
            &get(
                ctx,
                &root,
                GET_REPO,
                "getAddrRepository",
                json!({ "name": name, "dao": dao }),
            )
            .await?,
        )?;
        if details(ctx, &address, &root, &dao).await?.is_some() {
            return Err(GmError::new(ErrorCode::Rejected, "the repository already exists").target(&r.name));
        }
        let org = value(&get(ctx, &root, GET_DAO, "getAddrDao", json!({ "name": dao })).await?)?;
        let args = json!({ "pubaddr": key["profile"], "dao": org, "index": "0" });
        let from = value(&get(ctx, &root, GET_WALLET, "getAddrWallet", args).await?)?;

        let work = gm_core::fsutil::WorkDir::new(&ctx.paths.cache)?;
        let pair = work.path().join("keys.json");
        write_secret(
            &pair,
            json!({ "public": key["pubkey"], "secret": key["secret"] })
                .to_string()
                .as_bytes(),
        )?;
        let text = r.description.as_deref().unwrap_or("");
        let cmd = chain(ctx)?
            .args([
                "callx",
                "--addr",
                &from,
                "--abi",
                &abi(DEPLOY),
                "-m",
                "AloneDeployRepository",
                "--keys",
            ])
            .arg(&pair)
            .arg(json!({ "nameRepo": name, "descr": text, "previous": null }).to_string());
        done(&D, "create the repository", cmd).await?;
        // The contracts call each other, which takes several blocks.
        for _ in 0..20 {
            if let Some(info) = details(ctx, &address, &root, &dao).await? {
                return Ok(info);
            }
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        }
        Err(GmError::new(
            ErrorCode::Rejected,
            "the network accepted the request, but the repository did not appear",
        )
        .target(&r.name)
        .hint("this works only in an organisation of which you are the only member; otherwise start a vote at https://app.gosh.sh"))
    }

    async fn list_repos(&self, ctx: &Ctx, limit: usize) -> Result<Vec<RepoInfo>> {
        let dao = match ctx.account(D.id).as_str() {
            "default" => {
                return Err(
                    GmError::new(ErrorCode::Usage, "GOSH lists the repositories of one organisation")
                        .hint("set it with `gm config set --global providers.gosh.account <organisation>`"),
                );
            }
            a => a.to_owned(),
        };
        check_repo_name(&dao)?;
        let org = value(&get(ctx, ROOT, GET_DAO, "getAddrDao", json!({ "name": dao })).await?)?;
        let code = value(&get(ctx, ROOT, GET_CODE, "getRepoDaoCode", json!({ "dao": org })).await?)?;
        let hash = from_base64(&code)
            .and_then(|b| code_hash(&b))
            .ok_or_else(|| unknown_format(&D))?;
        let filter = json!({ "code_hash": { "eq": hash } }).to_string();
        let cmd = chain(ctx)?.args(["query-raw", "accounts", "id", "--filter", &filter]);
        let found = tool_json(&D, &done(&D, "list the repositories", cmd).await?)?;
        let mut out = vec![];
        for a in found.as_array().ok_or_else(|| unknown_format(&D))?.iter().take(limit) {
            let address = a["id"].as_str().ok_or_else(|| unknown_format(&D))?;
            out.extend(details(ctx, address, ROOT, &dao).await?);
        }
        out.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(out)
    }

    async fn repo_info(&self, ctx: &Ctx, name: &str) -> Result<RepoInfo> {
        let (root, dao, short) = split(name)?;
        let address = value(
            &get(
                ctx,
                &root,
                GET_REPO,
                "getAddrRepository",
                json!({ "name": short, "dao": dao }),
            )
            .await?,
        )?;
        details(ctx, &address, &root, &dao)
            .await?
            .ok_or_else(|| no_such_repo(&D, name))
    }

    async fn visibility(&self, _ctx: &Ctx, _url: &RemoteUrl) -> Result<Visibility> {
        Ok(Visibility::Public)
    }

    fn repo_name(&self, url: &RemoteUrl) -> String {
        url.as_str().to_owned()
    }

    async fn diagnose(&self, ctx: &Ctx, online: bool) -> Result<Vec<Step>> {
        if !online {
            return Ok(vec![]);
        }
        let at = node(ctx)?;
        let api = gm_core::http::Api::new(&at, gm_core::http::Auth::None)?;
        Ok(vec![
            match api.post("/graphql", json!({ "query": "{info{version}}" })).await {
                Ok(_) => Step::ok("network", at),
                Err(e) => Step::todo(
                    "network",
                    format!("{at} does not answer: {e}"),
                    "set providers.gosh.endpoint if you know a working node; without one GOSH cannot be used",
                ),
            },
        ])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_cell_gets_the_hash_of_the_chain() {
        // Cells with references, full and partial bytes. `ever-cli 0.44.0 decode stateinit` printed
        // the code and its hash.
        let code = "te6ccgEBBAEAXAACCP8A9KQCAQGMeHh4eHh4eHh4eHh4eHh4eHh4eHh4eHh4eHh4eHh4eHh4eHh4eHh4eHh4eHh4eHh4eHh4eHh4eHh4eHh4eHh4eHh4eHh4eAMBC2hlbGxvsAMAAA==";
        let code = from_base64(code).unwrap();
        assert_eq!(
            code_hash(&code).unwrap(),
            "692d86b7ca9a54b126e4518a8c4b0686c9abe6415b199e1af1e580c34026bc49"
        );
        for damaged in [&code[..code.len() - 1], b"no cells", &[]] {
            assert!(code_hash(damaged).is_none());
        }
        // The hash of the empty cell is a constant of the network.
        let empty = [0xb5, 0xee, 0x9c, 0x72, 1, 1, 1, 1, 0, 2, 0, 0, 0];
        assert_eq!(
            code_hash(&empty).unwrap(),
            "96a296d224f285c67bee93c30f8a309157f0daa35dc5b87e410b78630a09cfc7"
        );
    }

    #[test]
    fn names_are_split() {
        assert_eq!(split("org/x").unwrap(), (ROOT.into(), "org".into(), "x".into()));
        let r = format!("0:{}", "a".repeat(64));
        assert_eq!(
            split(&format!("gosh://{r}/org/x")).unwrap(),
            (r, "org".into(), "x".into())
        );
        for bad in ["x", "a/b/c", "0:12/a/b", "a/-b"] {
            assert!(split(bad).is_err(), "{bad}");
        }
    }
}
