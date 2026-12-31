//! Lets a user interface follow a long operation and stop it. The core itself shows nothing.

use crate::sync::TargetStatus;
use serde::Serialize;
use std::sync::Arc;
use tokio::sync::watch;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    /// Reads the refs of a remote.
    Reading,
    /// Looks for secrets in what will be sent.
    Scanning,
    Sending,
    /// Asks whether the copy exists outside of this computer.
    Confirming,
    Finished(TargetStatus),
}

#[derive(Debug, Clone, Serialize)]
pub struct Progress {
    /// The primary remote or a backup target.
    pub target: String,
    pub phase: Phase,
}

struct Inner {
    tell: Box<dyn Fn(Progress) + Send + Sync>,
    stop: watch::Sender<bool>,
}

/// The default one tells nobody and never stops anything.
#[derive(Clone, Default)]
pub struct Watch(Option<Arc<Inner>>);

impl Watch {
    pub fn new(tell: impl Fn(Progress) + Send + Sync + 'static) -> Self {
        Self(Some(Arc::new(Inner {
            tell: Box::new(tell),
            stop: watch::Sender::new(false),
        })))
    }

    pub fn tell(&self, target: &str, phase: Phase) {
        if let Some(i) = &self.0 {
            (i.tell)(Progress {
                target: target.into(),
                phase,
            });
        }
    }

    /// Asks the operation to end. It still writes down what it did.
    pub fn stop(&self) {
        if let Some(i) = &self.0 {
            i.stop.send_replace(true);
        }
    }

    /// Waits until somebody calls [`Self::stop`].
    pub async fn stopped(&self) {
        match &self.0 {
            Some(i) => {
                let mut r = i.stop.subscribe();
                // The sender lives as long as `self`.
                let _ = r.wait_for(|s| *s).await;
            }
            None => std::future::pending().await,
        }
    }
}
