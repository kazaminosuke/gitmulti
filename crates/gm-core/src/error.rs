//! Machine-readable errors. Codes and exit codes are part of the CLI contract.

use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    Internal,
    Usage,
    InvalidConfig,
    InvalidUrl,
    NotARepository,
    NotFound,
    GitFailed,
    AuthRequired,
    AuthFailed,
    ConfirmationRequired,
    /// Reserved. An outdated confirmation is reported as `confirmation_required` with
    /// `details.stale_confirmation`.
    ConfirmationMismatch,
    SecretsDetected,
    ScanFailed,
    ScannerMissing,
    /// Data that nobody can look into, such as an encrypted archive.
    Uninspectable,
    Locked,
    RemoteChanged,
    Rejected,
    Network,
    Timeout,
    RateLimited,
    ProviderDisabled,
    Unsupported,
    DependencyMissing,
    LimitExceeded,
    PartialFailure,
    VisibilityPolicy,
    TaintedHistory,
    RescueFailed,
    BackupFailed,
    KeyringUnavailable,
    ExternalToolFailed,
    /// Somebody stopped the operation.
    Cancelled,
}

impl ErrorCode {
    pub const ALL: &'static [ErrorCode] = &[
        Self::Internal,
        Self::Usage,
        Self::InvalidConfig,
        Self::InvalidUrl,
        Self::NotARepository,
        Self::NotFound,
        Self::GitFailed,
        Self::AuthRequired,
        Self::AuthFailed,
        Self::ConfirmationRequired,
        Self::ConfirmationMismatch,
        Self::SecretsDetected,
        Self::ScanFailed,
        Self::ScannerMissing,
        Self::Uninspectable,
        Self::Locked,
        Self::RemoteChanged,
        Self::Rejected,
        Self::Network,
        Self::Timeout,
        Self::RateLimited,
        Self::ProviderDisabled,
        Self::Unsupported,
        Self::DependencyMissing,
        Self::LimitExceeded,
        Self::PartialFailure,
        Self::VisibilityPolicy,
        Self::TaintedHistory,
        Self::RescueFailed,
        Self::BackupFailed,
        Self::KeyringUnavailable,
        Self::ExternalToolFailed,
        Self::Cancelled,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Internal => "internal",
            Self::Usage => "usage",
            Self::InvalidConfig => "invalid_config",
            Self::InvalidUrl => "invalid_url",
            Self::NotARepository => "not_a_repository",
            Self::NotFound => "not_found",
            Self::GitFailed => "git_failed",
            Self::AuthRequired => "auth_required",
            Self::AuthFailed => "auth_failed",
            Self::ConfirmationRequired => "confirmation_required",
            Self::ConfirmationMismatch => "confirmation_mismatch",
            Self::SecretsDetected => "secrets_detected",
            Self::ScanFailed => "scan_failed",
            Self::ScannerMissing => "scanner_missing",
            Self::Uninspectable => "uninspectable",
            Self::Locked => "locked",
            Self::RemoteChanged => "remote_changed",
            Self::Rejected => "rejected",
            Self::Network => "network",
            Self::Timeout => "timeout",
            Self::RateLimited => "rate_limited",
            Self::ProviderDisabled => "provider_disabled",
            Self::Unsupported => "unsupported",
            Self::DependencyMissing => "dependency_missing",
            Self::LimitExceeded => "limit_exceeded",
            Self::PartialFailure => "partial_failure",
            Self::VisibilityPolicy => "visibility_policy",
            Self::TaintedHistory => "tainted_history",
            Self::RescueFailed => "rescue_failed",
            Self::BackupFailed => "backup_failed",
            Self::KeyringUnavailable => "keyring_unavailable",
            Self::ExternalToolFailed => "external_tool_failed",
            Self::Cancelled => "cancelled",
        }
    }

    pub fn exit_code(self) -> u8 {
        match self {
            Self::Internal
            | Self::GitFailed
            | Self::ExternalToolFailed
            | Self::Cancelled
            | Self::Rejected
            | Self::BackupFailed
            | Self::RescueFailed => 1,
            Self::Usage | Self::InvalidConfig | Self::InvalidUrl => 2,
            Self::AuthRequired | Self::AuthFailed | Self::KeyringUnavailable => 3,
            Self::ConfirmationRequired | Self::ConfirmationMismatch => 4,
            Self::SecretsDetected | Self::TaintedHistory => 5,
            Self::ScanFailed | Self::ScannerMissing | Self::Uninspectable => 6,
            Self::Locked | Self::RemoteChanged => 7,
            Self::Network | Self::Timeout | Self::RateLimited => 8,
            Self::ProviderDisabled | Self::Unsupported => 9,
            Self::LimitExceeded => 10,
            Self::PartialFailure => 11,
            Self::VisibilityPolicy => 12,
            Self::DependencyMissing => 13,
            Self::NotFound | Self::NotARepository => 14,
        }
    }

    /// Whether repeating the same call later can succeed without a change by the user.
    pub fn retryable(self) -> bool {
        matches!(
            self,
            Self::Network | Self::Timeout | Self::RateLimited | Self::Locked | Self::Cancelled
        )
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct GmError {
    pub code: ErrorCode,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cause: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<serde_json::Value>,
    pub retryable: bool,
}

pub type Result<T> = std::result::Result<T, GmError>;

impl GmError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: crate::redact::redact(&message.into()),
            cause: None,
            hint: None,
            target: None,
            details: None,
            retryable: code.retryable(),
        }
    }
    pub fn cause(mut self, cause: impl ToString) -> Self {
        let text = crate::redact::redact(cause.to_string().trim());
        if !text.is_empty() {
            self.cause = Some(text);
        }
        self
    }
    pub fn hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = Some(hint.into());
        self
    }
    pub fn target(mut self, target: impl Into<String>) -> Self {
        self.target = Some(crate::redact::redact(&target.into()));
        self
    }
    pub fn details(mut self, details: impl Serialize) -> Self {
        self.details = serde_json::to_value(details).ok();
        self
    }
}

impl std::fmt::Display for GmError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code.as_str(), self.message)?;
        if let Some(cause) = &self.cause {
            write!(f, " ({cause})")?;
        }
        Ok(())
    }
}
impl std::error::Error for GmError {}

impl From<std::io::Error> for GmError {
    fn from(e: std::io::Error) -> Self {
        GmError::new(ErrorCode::Internal, "input/output error").cause(e)
    }
}
impl From<serde_json::Error> for GmError {
    fn from(e: serde_json::Error) -> Self {
        // serde_json messages can quote input; keep only the position.
        GmError::new(ErrorCode::Internal, "invalid JSON").cause(format!("line {} column {}", e.line(), e.column()))
    }
}

/// Shorthand used throughout the crate.
pub fn err<T>(code: ErrorCode, message: impl Into<String>) -> Result<T> {
    Err(GmError::new(code, message))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_match_their_serialized_names() {
        for code in ErrorCode::ALL {
            assert_eq!(serde_json::to_value(code).unwrap(), serde_json::json!(code.as_str()));
            assert_ne!(code.exit_code(), 0);
        }
    }
}
