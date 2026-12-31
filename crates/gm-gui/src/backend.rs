//! Runs the core on other threads, so that the window never waits for Git or a service.

use gm_core::paths::Paths;
use gm_core::provider::Registry;
use gm_core::secretstore::SecretStore;
use gm_core::watch::Watch;
use gm_core::{Ctx, ErrorCode, GmError, Result, session};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::Arc;
use tokio::runtime::Runtime;
use tokio::sync::Semaphore;

pub struct Backend {
    pub paths: Paths,
    pub registry: Registry,
    secrets: Arc<dyn SecretStore>,
    /// Answers Git's questions for a token. See `gm_core::session::prepare`.
    helper: Option<PathBuf>,
    runtime: Runtime,
    slots: Semaphore,
}

/// What happens when somebody presses "cancel".
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Stop {
    /// The operation notices it, ends its programs and writes down what is unfinished.
    Itself,
    /// The operation is dropped together with its programs. The next one tidies up.
    Drop,
}

impl Backend {
    pub fn new(
        paths: Paths,
        secrets: Arc<dyn SecretStore>,
        registry: Registry,
        helper: Option<PathBuf>,
    ) -> Result<Self> {
        if let Err(e) = gm_core::fsutil::WorkDir::sweep(&paths.cache) {
            eprintln!("temporary files of an interrupted run could not be removed: {e}");
        }
        Ok(Self {
            paths,
            registry,
            secrets,
            helper,
            runtime: tokio::runtime::Builder::new_multi_thread().enable_all().build()?,
            slots: Semaphore::new(8),
        })
    }

    /// The settings as they are now. The command line may have changed them in the meantime.
    pub fn ctx(&self) -> Result<Ctx> {
        let mut ctx = Ctx::new(self.paths.clone(), self.secrets.clone())?;
        session::prepare(&mut ctx, &self.registry, self.helper.clone())?;
        Ok(ctx)
    }

    /// Runs `f` on a thread of its own and hands its result to `done` there.
    pub fn spawn<T, F>(
        &'static self,
        watch: Watch,
        stop: Stop,
        f: impl FnOnce(Ctx, &'static Registry) -> F + Send + 'static,
        done: impl FnOnce(Result<T>) + Send + 'static,
    ) where
        F: Future<Output = Result<T>>,
    {
        std::thread::spawn(move || {
            let work = async {
                let _slot = self.slots.acquire().await;
                let mut ctx = self.ctx()?;
                ctx.watch = watch.clone();
                let work = f(ctx, &self.registry);
                match stop {
                    Stop::Itself => work.await,
                    Stop::Drop => tokio::select! {
                        r = work => r,
                        () = watch.stopped() => Err(GmError::new(ErrorCode::Cancelled, "stopped before it was finished")),
                    },
                }
            };
            let result = catch_unwind(AssertUnwindSafe(|| self.runtime.block_on(work)));
            done(result.unwrap_or_else(|_| Err(GmError::new(ErrorCode::Internal, "the operation ended unexpectedly"))));
        });
    }
}
