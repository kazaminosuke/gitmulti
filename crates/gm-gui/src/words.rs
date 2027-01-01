//! Words for the values of the core. Explanations of the core itself stay in English, because
//! they are the same texts that the command line prints and that logs contain.

use crate::app::App;
use crate::ja;
use gm_core::ErrorCode;
use gm_core::config::Visibility;
use gm_core::copies::CopyState;
use gm_core::journal::Status;
use gm_core::provider::{Capability, Kind, Verification};
use gm_core::sync::TargetStatus;
use gm_core::watch::Phase;

/// Commands in messages must work when they are copied.
fn named(text: &str) -> String {
    text.replace("`gm ", "`gmulti ")
}

/// `2026-12-31 12:42` in local time.
pub fn time(stamp: &str) -> String {
    match stamp.parse::<jiff::Timestamp>() {
        Ok(t) => t
            .to_zoned_datetime(jiff::tz::TimeZone::system())
            .strftime("%Y-%m-%d %H:%M")
            .to_string(),
        Err(_) => stamp.to_owned(),
    }
}

pub fn size(bytes: u64) -> String {
    let mut n = bytes as f64;
    for unit in ["B", "KiB", "MiB", "GiB"] {
        if n < 1024.0 {
            return if unit == "B" {
                format!("{n} B")
            } else {
                format!("{n:.1} {unit}")
            };
        }
        n /= 1024.0;
    }
    format!("{n:.1} TiB")
}

impl App {
    /// An explanation of the core in the language of the window, as far as there is one.
    pub fn core(self, text: &str) -> String {
        if !self.japanese() {
            return named(text);
        }
        named(&text.split('\n').map(ja::sentence).collect::<Vec<_>>().join("\n"))
    }

    pub fn kind(self, k: Kind) -> &'static str {
        match k {
            Kind::Hosted => self.t("ホスティング", "Hosted"),
            Kind::Decentralized => self.t("分散型", "Decentralised"),
            Kind::Helper => self.t("Gitリモート", "Git remote"),
            Kind::Storage => self.t("ストレージ", "Storage"),
        }
    }

    pub fn visibility(self, v: Visibility) -> &'static str {
        match v {
            Visibility::Public => self.t("公開", "Public"),
            Visibility::Unlisted => self.t("限定公開", "Unlisted"),
            Visibility::Private => self.t("非公開", "Private"),
            Visibility::Unknown => self.t("公開範囲は不明", "Visibility unknown"),
        }
    }

    pub fn target_status(self, s: TargetStatus) -> &'static str {
        match s {
            TargetStatus::Synced => self.t("同期済み", "Synchronised"),
            TargetStatus::UpToDate => self.t("最新", "Up to date"),
            TargetStatus::Planned => self.t("予定", "Planned"),
            TargetStatus::Failed => self.t("失敗", "Failed"),
            TargetStatus::Running => self.t("中断", "Interrupted"),
            TargetStatus::Deferred => self.t("保留", "Deferred"),
            TargetStatus::Waiting => self.t("外部での確認待ち", "Waiting for others"),
            TargetStatus::Never => self.t("未同期", "Never synchronised"),
        }
    }

    pub fn copy_state(self, s: CopyState) -> &'static str {
        match s {
            CopyState::LocalOnly => self.t("このコンピューターだけにある", "Only on this computer"),
            CopyState::Waiting => self.t("外部の複製は未確認", "Not confirmed outside"),
            CopyState::Sent => self.t("外部に届いた", "Arrived outside"),
            CopyState::Confirmed => self.t("外部から読み戻して確認済み", "Read back from outside"),
            CopyState::Failed => self.t("確認に失敗", "The check failed"),
            CopyState::Unknown => self.t("外部にあるかは不明", "Unknown whether it is outside"),
        }
    }

    pub fn live(self, s: &str) -> &'static str {
        match s {
            "in_sync" => self.t("一致", "In sync"),
            "behind" => self.t("遅れている", "Behind"),
            "unreachable" => self.t("接続できない", "Unreachable"),
            _ => self.t("未確認", "Not checked"),
        }
    }

    pub fn phase(self, p: Phase) -> &'static str {
        match p {
            Phase::Reading => self.t("読み取り中", "Reading"),
            Phase::Scanning => self.t("機密情報を検査中", "Looking for secrets"),
            Phase::Sending => self.t("送信中", "Sending"),
            Phase::Confirming => self.t("外部の複製を確認中", "Asking about the copy"),
            Phase::Finished(s) => self.target_status(s),
        }
    }

    pub fn operation(self, s: Status) -> &'static str {
        match s {
            Status::Running => self.t("実行中", "Running"),
            Status::Succeeded => self.t("成功", "Succeeded"),
            Status::Partial => self.t("一部成功", "Partly done"),
            Status::Failed => self.t("失敗", "Failed"),
            Status::Interrupted => self.t("中断", "Interrupted"),
            Status::Unknown => self.t("結果不明", "Unknown"),
        }
    }

    pub fn verification(self, v: Verification) -> &'static str {
        match v {
            Verification::Service => self.t("実サービスで確認", "tested with the service"),
            Verification::Tool => self.t("公式ツールで確認", "tested with the official tool"),
            Verification::Mock => self.t("模擬環境で確認", "tested with a substitute"),
            Verification::None => self.t("未検証", "not tested"),
        }
    }

    pub fn capability(self, c: Capability) -> &'static str {
        use Capability as C;
        match c {
            C::AuthStatus => self.t("認証状態", "Login state"),
            C::Login => self.t("ログイン", "Login"),
            C::Logout => self.t("ログアウト", "Logout"),
            C::Identities => self.t("アカウント一覧", "List of accounts"),
            C::IdentityCreate => self.t("アカウントの作成", "New account"),
            C::IdentityExport => self.t("アカウントの書き出し", "Export of the account"),
            C::IdentityImport => self.t("アカウントの取り込み", "Import of an account"),
            C::RepoCreate => self.t("リポジトリの作成", "New repository"),
            C::RepoList => self.t("リポジトリ一覧", "List of repositories"),
            C::RepoInfo => self.t("リポジトリの情報", "Repository details"),
            C::Visibility => self.t("公開範囲", "Visibility"),
            C::Clone => self.t("クローン", "Clone"),
            C::Fetch => self.t("フェッチ", "Fetch"),
            C::Push => self.t("プッシュ", "Push"),
            C::ForcePush => self.t("強制プッシュ", "Force push"),
            C::BranchCreate => self.t("ブランチの作成", "New branches"),
            C::BranchDelete => self.t("ブランチの削除", "Deletion of branches"),
            C::Tags => self.t("タグ", "Tags"),
            C::PrivateRepos => self.t("非公開リポジトリ", "Private repositories"),
            C::Lfs => self.t("Git LFS", "Git LFS"),
            C::Restore => self.t("復元", "Restore"),
        }
    }

    /// The name of one step of a diagnosis. Names of programs stay.
    pub fn step(self, name: &str) -> String {
        let known = match name {
            "enabled" => self.t("利用", "Enabled"),
            "account" => self.t("アカウント", "Account"),
            "connection" => self.t("接続", "Connection"),
            "key" => self.t("秘密鍵", "Private key"),
            "node" => self.t("ノード", "Node"),
            "secret scanner" => self.t("機密検査ツール", "Secret scanner"),
            "credential store" => self.t("資格情報ストア", "Credential store"),
            "local backup key" => self.t("バックアップ用の鍵", "Local backup key"),
            "configuration" => self.t("設定ファイル", "Configuration"),
            "permissions" => self.t("権限", "Permissions"),
            "command name" => self.t("コマンド名", "Command name"),
            "plain-text secret" => self.t("平文の秘密情報", "Plain-text secret"),
            "primary" => self.t("プライマリ", "Primary"),
            "backups" => self.t("バックアップ先", "Backups"),
            "history" => self.t("履歴", "History"),
            "crypt remote" => self.t("暗号化リモート", "Crypt remote"),
            "key copy" => self.t("暗号化鍵の控え", "Copy of the keys"),
            "storage login" => self.t("ストレージへのログイン", "Login to the storage"),
            "client ID" => self.t("クライアントID", "Client ID"),
            "settings" => self.t("設定", "Settings"),
            "repository settings" => self.t("リポジトリの設定", "Repository settings"),
            "old settings" => self.t("古い設定", "Old settings"),
            _ => return name.to_owned(),
        };
        known.to_owned()
    }

    /// What usually helps when the failure itself says nothing about that.
    pub fn advice(self, c: ErrorCode) -> &'static str {
        use ErrorCode as E;
        match c {
            E::Internal => self.t(
                "GitMultiの不具合です。「詳細をコピー」の内容を添えて報告してください。",
                "This is a mistake in GitMulti. Please report it with the copied details.",
            ),
            E::Network => self.t(
                "ネットワーク接続とサービスの稼働状況を確認し、少し待ってからやり直してください。",
                "Check the connection and the state of the service, then try again a little later.",
            ),
            E::Timeout => self.t(
                "通信が遅いか、サービスが応答していません。しばらく待ってからやり直してください。",
                "The connection is slow or the service does not answer. Try again later.",
            ),
            E::RateLimited => self.t(
                "サービスの制限が解けるまで待ってからやり直してください。",
                "Wait until the service allows more, then try again.",
            ),
            E::AuthRequired => self.t(
                "アカウント画面でログインしてください。",
                "Log in on the page of the account.",
            ),
            E::AuthFailed => self.t(
                "資格情報の有効期限と権限を確認し、もう一度ログインしてください。",
                "Check whether the credential is still valid and has the needed rights, then log in again.",
            ),
            E::Locked => self.t(
                "実行中の処理が終わってからやり直してください。",
                "Try again when the other operation has ended.",
            ),
            E::RemoteChanged => self.t(
                "最新の内容を取得し、変更を確認してからやり直してください。",
                "Fetch the present state, look at the changes and try again.",
            ),
            E::GitFailed => self.t(
                "下の出力でGitが伝えた原因を確認してください。",
                "The output below says what Git complained about.",
            ),
            E::ExternalToolFailed => self.t(
                "下の出力で公式クライアントが伝えた原因を確認してください。",
                "The output below says what the official program complained about.",
            ),
            E::PartialFailure => self.t(
                "失敗したバックアップ先の理由を確認し、「失敗分を再試行」を押してください。",
                "Look at why each target failed, then press \"Retry failed\".",
            ),
            _ => "",
        }
    }

    pub fn error(self, c: ErrorCode) -> &'static str {
        use ErrorCode as E;
        match c {
            E::Internal => self.t("内部エラー", "Internal error"),
            E::Usage => self.t("入力を確認してください", "Please check the input"),
            E::InvalidConfig => self.t("設定に問題があります", "The settings have a problem"),
            E::InvalidUrl => self.t("アドレスが正しくありません", "The address is not valid"),
            E::NotARepository => self.t("Gitリポジトリではありません", "This is no Git repository"),
            E::NotFound => self.t("見つかりません", "Not found"),
            E::GitFailed => self.t("Gitの処理に失敗しました", "Git reported a failure"),
            E::AuthRequired => self.t("認証が必要です", "A login is needed"),
            E::AuthFailed => self.t("認証に失敗しました", "The login failed"),
            E::ConfirmationRequired | E::ConfirmationMismatch => self.t("確認が必要です", "A confirmation is needed"),
            E::SecretsDetected => self.t("機密情報の疑いを検出しました", "Possible secrets were found"),
            E::ScanFailed | E::ScannerMissing => self.t("機密検査を実行できません", "The scan for secrets cannot run"),
            E::Uninspectable => self.t("検査できないファイルがあります", "Some files cannot be inspected"),
            E::Locked => self.t("別の処理が使用中です", "Another operation is running"),
            E::RemoteChanged => self.t("リモートが変更されていました", "The remote has changed"),
            E::Rejected => self.t("実行できません", "This was refused"),
            E::Network => self.t("接続できません", "No connection"),
            E::Timeout => self.t("時間切れになりました", "It took too long"),
            E::RateLimited => self.t("サービスの回数制限に達しました", "The service asks for a break"),
            E::ProviderDisabled => self.t("このプロバイダーは無効です", "This provider is switched off"),
            E::Unsupported => self.t("対応していない操作です", "This is not supported"),
            E::DependencyMissing => self.t("必要なプログラムがありません", "A program is missing"),
            E::LimitExceeded => self.t("サービスの上限を超えています", "A limit of the service is exceeded"),
            E::PartialFailure => self.t("一部が失敗しました", "A part of it failed"),
            E::VisibilityPolicy => self.t("公開範囲の条件に合いません", "The visibility does not allow this"),
            E::TaintedHistory => self.t("削除済みの履歴が含まれています", "It contains purged history"),
            E::RescueFailed => self.t("救済用の保存に失敗しました", "The rescue copy failed"),
            E::BackupFailed => self.t("バックアップに失敗しました", "The backup failed"),
            E::KeyringUnavailable => self.t(
                "資格情報ストアを利用できません",
                "The credential store is not available",
            ),
            E::ExternalToolFailed => self.t("外部プログラムが失敗しました", "An external program failed"),
            E::Cancelled => self.t("中止しました", "Stopped"),
        }
    }
}
