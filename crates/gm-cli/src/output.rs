//! Results: one JSON document, or text for people.

use gm_core::redact::{redact, redact_json};
use gm_core::{ErrorCode, GmError};
use serde::Serialize;
use serde_json::{Value, json};
use std::io::Write;

/// What a command produced. `error` together with `data` means a partial result.
#[derive(Debug, Default)]
pub struct Reply {
    pub data: Value,
    pub text: String,
    pub warnings: Vec<String>,
    pub error: Option<GmError>,
    /// Exit code of a delegated program, when it is the result.
    pub exit: Option<u8>,
}

impl Reply {
    pub fn new(data: impl Serialize, text: impl Into<String>) -> Self {
        Self {
            data: serde_json::to_value(data).unwrap_or(Value::Null),
            text: text.into(),
            ..Default::default()
        }
    }
    pub fn warn(mut self, w: impl IntoIterator<Item = String>) -> Self {
        self.warnings.extend(w);
        self
    }
    /// The result of a dry run that only describes the change.
    pub fn planned(what: impl Into<String>) -> Self {
        let what = what.into();
        Self::new(json!({ "dry_run": true, "would": what }), format!("Would {what}."))
    }
}

/// The name this program was started with. `gm` is only a short name that the user may choose.
pub fn program() -> &'static str {
    let first = std::env::args_os().next().unwrap_or_default();
    let stem = std::path::Path::new(&first).file_stem().unwrap_or_default();
    if stem == "gm" { "gm" } else { "gmulti" }
}

/// Commands in messages must work when they are copied.
pub fn named(text: &str) -> String {
    if program() == "gm" {
        return text.to_owned();
    }
    text.replace("`gm ", "`gmulti ")
        .replace("\n  gm ", "\n  gmulti ")
        .replace("\" | gm ", "\" | gmulti ")
}

fn rename(v: &mut Value) {
    match v {
        Value::String(s) => *s = named(s),
        Value::Array(a) => a.iter_mut().for_each(rename),
        Value::Object(o) => o.values_mut().for_each(rename),
        _ => {}
    }
}

/// Texts of gm itself inside of results. Names of files, commit messages and the like stay as
/// they are.
fn rename_own(v: &mut Value) {
    const OWN: &[&str] = &[
        "hint",
        "cause",
        "note",
        "notes",
        "detail",
        "warnings",
        "checks",
        "setup",
        "steps",
        "required_actions",
    ];
    match v {
        Value::Array(a) => a.iter_mut().for_each(rename_own),
        Value::Object(o) => {
            let error = o.contains_key("code") && o.contains_key("message");
            // The reason of a user, such as for an accepted finding, has no such neighbour.
            let feature = o.contains_key("support");
            for (k, x) in o {
                if OWN.contains(&k.as_str()) || (error && k == "message") || (feature && k == "reason") {
                    rename(x);
                } else {
                    rename_own(x);
                }
            }
        }
        _ => {}
    }
}

pub fn finish(command: &str, json_mode: bool, result: Result<Reply, GmError>) -> u8 {
    let reply = result.unwrap_or_else(|e| Reply {
        error: Some(e),
        ..Default::default()
    });
    let code = match (&reply.error, reply.exit) {
        (Some(e), _) => e.code.exit_code(),
        (None, Some(c)) => c,
        _ => 0,
    };
    let mut reply = reply;
    for w in &mut reply.warnings {
        *w = named(w);
    }
    if let Some(e) = &mut reply.error {
        e.message = named(&e.message);
        e.hint = e.hint.as_deref().map(named);
        e.cause = e.cause.as_deref().map(named);
        if let Some(d) = &mut e.details {
            rename_own(d);
        }
    }
    rename_own(&mut reply.data);
    // A closed pipe is not an error worth a panic.
    let mut out = std::io::stdout().lock();
    let mut err = std::io::stderr().lock();
    if json_mode {
        let mut doc = json!({
            "schema": "gm/v1",
            "command": command,
            "ok": code == 0,
            "data": reply.data,
            "warnings": reply.warnings,
            "error": reply.error.as_ref().map(|e| {
                let mut v = serde_json::to_value(e).unwrap_or(Value::Null);
                v["exit_code"] = json!(e.code.exit_code());
                v
            }),
        });
        redact_json(&mut doc);
        let _ = writeln!(out, "{doc}");
        return code;
    }
    if !reply.text.is_empty() {
        let _ = writeln!(out, "{}", redact(named(reply.text.trim_end_matches('\n')).as_str()));
    }
    for w in &reply.warnings {
        let _ = writeln!(err, "warning: {}", redact(w));
    }
    if let Some(e) = &reply.error {
        let _ = write!(err, "{}", describe(e));
    }
    code
}

pub fn describe(e: &GmError) -> String {
    let mut s = format!("error[{}]: {}\n", e.code.as_str(), e.message);
    let mut add = |label: &str, v: &str| {
        for (i, l) in v.trim().lines().enumerate() {
            s.push_str(&if i == 0 {
                format!("  {label}: {l}\n")
            } else {
                format!("  {:w$}  {l}\n", "", w = label.len())
            });
        }
    };
    if let Some(t) = &e.target {
        add("target", t);
    }
    if let Some(c) = &e.cause {
        add("cause", c);
    }
    if e.code == ErrorCode::SecretsDetected
        && let Some(list) = e.details.as_ref().and_then(|d| d["findings"].as_array())
    {
        for f in list {
            add(
                "finding",
                &format!(
                    "{} {}:{} ({} {}) fingerprint {}",
                    f["rules"]
                        .as_array()
                        .map(|r| r.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(","))
                        .unwrap_or_default(),
                    f["path"].as_str().filter(|p| !p.is_empty()).unwrap_or("(message)"),
                    f["line"],
                    f["object_type"].as_str().unwrap_or(""),
                    f["object"].as_str().map_or("", |o| &o[..12.min(o.len())]),
                    f["fingerprint"].as_str().unwrap_or("")
                ),
            );
        }
    }
    if let Some(p) = e.details.as_ref().and_then(|d| d.get("plan")) {
        add("plan", &plan_text(p));
    }
    if let Some(h) = &e.hint {
        add("hint", h);
    }
    redact(&s)
}

pub fn short(oid: Option<&str>) -> &str {
    oid.map_or("(none)", |o| &o[..12.min(o.len())])
}

pub fn plan_text(p: &Value) -> String {
    let mut s = format!(
        "{} -> {} ({}, {})\n",
        p["id"].as_str().unwrap_or(""),
        p["url"].as_str().unwrap_or(""),
        p["provider"].as_str().unwrap_or(""),
        p["visibility"].as_str().unwrap_or("")
    );
    for c in p["changes"].as_array().into_iter().flatten() {
        let kind = match (c["old"].as_str(), c["new"].as_str(), c["destructive"] == true) {
            (_, None, _) => "DELETE",
            (None, ..) => "create",
            (_, _, true) => "REPLACE",
            _ => "update",
        };
        s.push_str(&format!(
            "{kind} {} {} -> {}\n",
            c["name"].as_str().unwrap_or(""),
            short(c["old"].as_str()),
            short(c["new"].as_str())
        ));
    }
    s.push_str(match p["rescue"].as_str() {
        Some("remote") => "the old commits will be saved on the remote and in this clone",
        Some("local") => "the old commits will be saved only in this clone",
        Some("encrypted_backup") => "the old commits will be saved only in an encrypted local backup",
        _ => "",
    });
    s
}

/// Aligned columns.
pub fn table(rows: &[Vec<String>]) -> String {
    let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
    let width: Vec<usize> = (0..columns)
        .map(|i| {
            rows.iter()
                .filter_map(|r| r.get(i))
                .map(|c| c.chars().count())
                .max()
                .unwrap_or(0)
        })
        .collect();
    rows.iter()
        .map(|r| {
            let line: Vec<String> = r
                .iter()
                .enumerate()
                .map(|(i, c)| format!("{c}{}", " ".repeat(width[i] - c.chars().count())))
                .collect();
            line.join("  ").trim_end().to_owned() + "\n"
        })
        .collect()
}

pub fn row<const N: usize>(cells: [&str; N]) -> Vec<String> {
    cells.iter().map(|c| (*c).to_owned()).collect()
}
