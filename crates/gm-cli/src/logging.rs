//! Diagnostics on standard error and a private log file. Both pass through redaction.

use gm_core::fsutil::private_dir;
use gm_core::paths::Paths;
use gm_core::redact::redact;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::sync::Arc;
use tracing_subscriber::fmt::MakeWriter;
use tracing_subscriber::prelude::*;
use tracing_subscriber::{EnvFilter, fmt};

const MAX_LOG: u64 = 5 << 20;

#[derive(Clone)]
struct Redacting(Option<Arc<File>>);

/// The formatter writes one complete event at a time, so a secret is never split.
impl Write for Redacting {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let text = redact(&String::from_utf8_lossy(buf));
        match &self.0 {
            Some(f) => (&**f).write_all(text.as_bytes())?,
            None => std::io::stderr().write_all(text.as_bytes())?,
        }
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
impl<'a> MakeWriter<'a> for Redacting {
    type Writer = Self;
    fn make_writer(&'a self) -> Self {
        self.clone()
    }
}

/// Without a writable log directory gm still works.
fn open(paths: &Paths) -> Option<File> {
    private_dir(&paths.logs()).ok()?;
    let path = paths.logs().join("gm.log");
    if path.metadata().is_ok_and(|m| m.len() > MAX_LOG) {
        let _ = std::fs::rename(&path, paths.logs().join("gm.log.1"));
    }
    let mut o = OpenOptions::new();
    o.create(true).append(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    o.open(path).ok()
}

pub fn init(paths: &Paths, verbose: u8) {
    let level = match verbose {
        0 => "gm_core=error,gm_cli=error",
        1 => "gm_core=info,gm_cli=info",
        _ => "gm_core=debug,gm_cli=debug",
    };
    let screen = fmt::layer()
        .with_writer(Redacting(None))
        .without_time()
        .with_target(false)
        .with_filter(EnvFilter::new(level));
    let file = open(paths).map(|f| {
        fmt::layer()
            .json()
            .with_writer(Redacting(Some(Arc::new(f))))
            .with_filter(EnvFilter::new("gm_core=debug,gm_cli=info,gm_providers=info"))
    });
    let _ = tracing_subscriber::registry().with(screen).with(file).try_init();
}
