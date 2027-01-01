//! Japanese for what the core and the providers explain in English. The English text is the key,
//! so the core needs to know nothing about languages. `{}` stands for a part that changes.
//! A text that is not here is shown in English, which is better than a wrong or missing one.

/// The Japanese text, or nothing if there is none.
pub fn translate(text: &str) -> Option<String> {
    if let Some((_, ja)) = TEXTS.iter().find(|(en, _)| *en == text) {
        return Some((*ja).into());
    }
    // Of several patterns that fit, the one that says most.
    let (_, ja, parts) = TEXTS
        .iter()
        .filter(|(en, _)| en.contains("{}"))
        .filter_map(|(en, ja)| Some((en.len() - 2 * en.matches("{}").count(), ja, captures(en, text)?)))
        .max_by_key(|(fixed, ..)| *fixed)?;
    let mut out = String::new();
    let mut pieces = ja.split("{}");
    out.push_str(pieces.next().unwrap_or_default());
    for (piece, part) in pieces.zip(parts) {
        out.push_str(&sentence(part));
        out.push_str(piece);
    }
    Some(out)
}

/// A whole explanation. The core joins several of them with `; `, and some contain one themselves.
/// What has no Japanese text stays as it is.
pub fn sentence(text: &str) -> String {
    let known = |t: &str| TEXTS.iter().any(|(en, _)| *en == t);
    let parts: Vec<&str> = text.split("; ").collect();
    let mut out: Vec<String> = vec![];
    let mut at = 0;
    while at < parts.len() {
        let joined = |n: usize| parts[at..n].join("; ");
        // The longest text that is known word for word, then the longest that fits a pattern.
        let ends = || (at + 1..=parts.len()).rev();
        let end = ends().find(|n| known(&joined(*n)));
        let end = end.or_else(|| ends().find(|n| translate(&joined(*n)).is_some()));
        let end = end.unwrap_or(at + 1);
        let part = joined(end);
        out.push(translate(&part).unwrap_or(part));
        at = end;
    }
    out.join("。")
}

/// The parts of `text` that stand where `pattern` has `{}`.
fn captures<'a>(pattern: &str, text: &'a str) -> Option<Vec<&'a str>> {
    let mut pieces = pattern.split("{}");
    let mut rest = text.strip_prefix(pieces.next()?)?;
    let mut found = vec![];
    let mut pieces = pieces.peekable();
    while let Some(piece) = pieces.next() {
        let at = match (pieces.peek(), piece) {
            (None, "") => rest.len(),
            (None, end) => rest.len().checked_sub(end.len()).filter(|_| rest.ends_with(end))?,
            (Some(_), p) => rest.find(p)?,
        };
        if at == 0 {
            return None;
        }
        found.push(&rest[..at]);
        rest = &rest[at + piece.len()..];
    }
    rest.is_empty().then_some(found)
}

const TEXTS: &[(&str, &str)] = &[
    // Remarks about the services.
    (
        "A backup repository on GitHub runs the workflows that it receives. Turn Actions off in its settings.",
        "バックアップ先のGitHubリポジトリは、受け取ったワークフローを実行します。設定でActionsを無効にしてください。",
    ),
    (
        "A node on this computer does not count as a backup.",
        "このコンピューター上のノードはバックアップとして数えません。",
    ),
    (
        "A public repository needs a public group; gm does not change the group.",
        "公開リポジトリには公開グループが必要です。GitMultiはグループの設定を変更しません。",
    ),
    (
        "A push URL needs your node ID: rad://<repository>/<node>. `gm repo create` prints it.",
        "プッシュ用URLには自分のノードIDが必要です: rad://<リポジトリ>/<ノード>。`gm repo create` が表示します。",
    ),
    (
        "A push alone stays on this computer. gm then seeds the repository, announces it and counts the other nodes that report the present state.",
        "プッシュだけではこのコンピューターに留まります。GitMultiは続けてリポジトリを配布・通知し、最新状態を報告した他のノードを数えます。",
    ),
    (
        "Addresses must end in `.git`: `sf` gives no credential for others.",
        "URLは `.git` で終わる必要があります。それ以外には `sf` が資格情報を渡しません。",
    ),
    (
        "Addresses with gitlawb:// need the old program git-remote-gitlawb; twigpine:// with the same path names the same repository.",
        "gitlawb:// のURLには旧プログラム git-remote-gitlawb が必要です。同じパスの twigpine:// は同じリポジトリを指します。",
    ),
    (
        "After a push gm asks the Git servers of a public repository which of them have the commits.",
        "プッシュ後、公開リポジトリの各Gitサーバーにコミットの有無を確認します。",
    ),
    (
        "Any https, ssh or local Git repository. Other helper schemes need security.allowed_schemes.",
        "https、ssh、ローカルの任意のGitリポジトリを使えます。他の方式には security.allowed_schemes の設定が必要です。",
    ),
    (
        "Back up rclone.conf separately with `gm account export rclone --to <file> --confirm-secret-export`: its passwords are the only way to read the data.",
        "rclone.conf は別途控えを保管してください(この画面の「書き出し」)。中のパスワードがないとデータを読めません。",
    ),
    (
        "Beta: the service warns that data may be erased.",
        "ベータ版です。データが消去される可能性があるとサービスが警告しています。",
    ),
    (
        "Commits removed by a force push stay reachable by their ID and through pull requests until GitHub support removes them.",
        "Force Pushで消したコミットは、GitHubサポートが削除するまで、IDやプルリクエストから閲覧できます。",
    ),
    (
        "Configure an rclone S3 remote for the service and a crypt remote on top of it, then use the crypt remote.",
        "rcloneでサービスのS3リモートを作り、その上にcryptリモートを作って、cryptリモートを使ってください。",
    ),
    (
        "Encrypted data of a #private repository stays on public servers. Whoever gets your key later can read all of it.",
        "#private リポジトリの暗号化データは公開サーバーに残ります。後から鍵を入手した人は、すべて読めます。",
    ),
    (
        "Events cannot be withdrawn: relays may keep and forward them.",
        "送信したイベントは取り消せません。リレーが保存・転送する可能性があります。",
    ),
    (
        "Git LFS needs an HTTPS, SSH or file server next to the repository, and this network carries only Git objects",
        "Git LFSにはHTTPS・SSH・ファイルサーバーが必要ですが、このネットワークはGitオブジェクトしか運びません",
    ),
    (
        "Git gets its credential for Tangled's own knots from `tangled`, only while gm runs Git. For another knot, run `tangled auth setup-git` in the checkout.",
        "Tangled公式のknotの資格情報は、GitMultiがGitを実行する間だけ `tangled` から渡します。別のknotでは、作業フォルダーで `tangled auth setup-git` を実行してください。",
    ),
    (
        "Git gets its credential from `sf`, for this one service and only while gm runs Git. `sf` makes one for each repository when it is needed; it is valid for 7 days.",
        "Gitの資格情報は、このサービスに対してのみ、GitMultiがGitを実行する間だけ `sf` から渡します。`sf` がリポジトリごとに必要なときに作成し、7日間有効です。",
    ),
    (
        "Git has no operation for accounts; your SSH agent or Git's credential helper takes care of the login",
        "Gitにアカウント操作はありません。ログインはSSHエージェントかGitの資格情報ヘルパーが担当します",
    ),
    (
        "Git has no operation that lists the repositories of a server",
        "Gitにはサーバーのリポジトリを一覧する操作がありません",
    ),
    (
        "Git over HTTPS needs a credential helper; `gh auth setup-git` configures one.",
        "HTTPSでのGitには資格情報ヘルパーが必要です。`gh auth setup-git` で設定できます。",
    ),
    (
        "GitGud > Preferences > Access tokens; scopes: api, write_repository",
        "GitGud > Preferences > Access tokens、スコープ: api, write_repository",
    ),
    (
        "GitGud's terms forbid spam and automated posting. gm sends `ci.skip` with each synchronisation, never repeats an unchanged one and waits when the server asks for it.",
        "GitGudの規約はスパムと自動投稿を禁止しています。GitMultiは同期のたびに `ci.skip` を送り、変更のない同期は繰り返さず、サーバーの待機要求に従います。",
    ),
    (
        "GitLab protects the default branch by default; allow force pushes in the project's settings",
        "GitLabは既定ブランチを標準で保護します。Force Pushはプロジェクト設定で許可してください",
    ),
    (
        "Gitly > Settings > API tokens; scopes: read_api, read_repository, write_repository. Also pass --account <user name>",
        "Gitly > Settings > API tokens、スコープ: read_api, read_repository, write_repository。アカウント名も入力してください",
    ),
    (
        "Gitmoap > Settings > Access tokens; scopes: git:read, git:write and repository access",
        "Gitmoap > Settings > Access tokens、スコープ: git:read, git:write とリポジトリへのアクセス",
    ),
    (
        "Identities are Nostr keys: the npub is public, the nsec is secret.",
        "アカウントはNostrの鍵です。npubは公開、nsecは秘密です。",
    ),
    (
        "It refuses push options. It runs only pipelines in `.gitmoap/pipelines`, so a copy starts none of the original's jobs.",
        "プッシュオプションは使えません。実行されるのは `.gitmoap/pipelines` のパイプラインだけなので、複製先で元のCIは動きません。",
    ),
    (
        "It runs the workflows in `.github/workflows` of a copy too, and a push to the default branch cannot switch that off. When a repository has a directory `.forge/workflows`, SmolForge reads only that one.",
        "複製先でも `.github/workflows` のワークフローを実行し、既定ブランチへのプッシュでは無効にできません。`.forge/workflows` フォルダーがあれば、SmolForgeはそちらだけを読みます。",
    ),
    (
        "Keybase has only private and team repositories; its tools cannot create public ones.",
        "Keybaseには非公開とチームのリポジトリしかなく、公開リポジトリは作成できません。",
    ),
    (
        "Losing every device and paper key makes the repositories unreadable.",
        "すべてのデバイスとペーパーキーを失うと、リポジトリを読めなくなります。",
    ),
    ("Needs a local Freenet node.", "ローカルのFreenetノードが必要です。"),
    (
        "New repositories are always private; publishing needs an owner's approval on the website.",
        "新しいリポジトリは常に非公開です。公開にはWebサイトで所有者の承認が必要です。",
    ),
    ("No SSH access.", "SSHは使えません。"),
    (
        "Nobody can tell whether other nodes have the data: the local node answers for the network.",
        "他のノードがデータを持っているかは確認できません。ネットワークの代わりにローカルノードが応答するためです。",
    ),
    (
        "Not a safe only backup: unused data is evicted from the network. A restore that works today says nothing about later; `freenet-git rescue` offers the data again from a computer that has it.",
        "唯一のバックアップにはできません。使われないデータはネットワークから消えます。今日復元できても、将来の保証にはなりません。データを持つコンピューターから `freenet-git rescue` で再提供できます。",
    ),
    (
        "On hold until the way of the backups through rclone is decided; docs/BACKUP_COMPARISON.md compares the ways.",
        "rclone経由のバックアップ方式が決まるまで保留中です。比較は docs/BACKUP_COMPARISON.md にあります。",
    ),
    (
        "On hold: gitly.org answered with Cloudflare's error 502 on 2026-12-30 and 2026-12-31, and later on the second day it answered again. That is a problem of the connection or the server, not the end of the service. For your own server, set providers.gitly.endpoint.",
        "保留中: gitly.org は2026-12-30と31にCloudflareの502エラーを返し、2日目の後半に復旧しました。接続かサーバーの問題であり、サービス終了ではありません。自分のサーバーを使うには providers.gitly.endpoint を設定してください。",
    ),
    (
        "On hold: on 2026-12-31 the website could not reach its own API while an account was being made, so nobody could get one. That is a problem of the connection or the server, not the end of the service.",
        "保留中: 2026-12-31のアカウント作成時、Webサイトが自身のAPIに接続できず、作成できませんでした。接続かサーバーの問題であり、サービス終了ではありません。",
    ),
    (
        "Only `gm sync --verify` shows that the servers have the data, because the helper also keeps it on this computer.",
        "ヘルパーはこのコンピューターにもデータを保存するため、サーバーにあることは「外部の複製を確認」でのみ確かめられます。",
    ),
    (
        "Only the landing page was available for checking.",
        "確認できたのはトップページだけです。",
    ),
    (
        "Private repositories are refused: an attacker can pose as an allowed node and fetch them. See https://radicle.dev/2026/09/23/disclosure-of-vulnerability-in-network-protocol",
        "非公開リポジトリは拒否します。攻撃者が許可済みノードになりすまして取得できるためです。詳細: https://radicle.dev/2026/09/23/disclosure-of-vulnerability-in-network-protocol",
    ),
    (
        "Radicle's developers advise against private repositories until a vulnerability in the network protocol is fixed; no fixed release exists yet",
        "ネットワークプロトコルの脆弱性が修正されるまで、Radicleの開発者は非公開リポジトリを推奨していません。修正版はまだありません",
    ),
    (
        "Repository metadata is published on the AT Protocol network, also the names of private repositories.",
        "リポジトリのメタデータは、非公開リポジトリの名前も含めてAT Protocolネットワークに公開されます。",
    ),
    (
        "Repository names must include the group: GROUP/NAME.",
        "リポジトリ名にはグループが必要です: グループ/名前。",
    ),
    (
        "S3 keys are settings that rclone sends with every request, not a session that could end; withdraw them on the website of the service",
        "S3キーはrcloneが毎回送る設定であり、終了できるセッションではありません。サービスのWebサイトで無効にしてください",
    ),
    ("SSH uses the host ssh.gitgud.io.", "SSHのホストは ssh.gitgud.io です。"),
    (
        "Tested with a crypt remote on a local directory.",
        "ローカルフォルダー上のcryptリモートで動作を確認しました。",
    ),
    (
        "Tested with ngit 3.3.0 and an ngit-grasp server on this computer, with and without GRASP-08.",
        "ngit 3.3.0とローカルのngit-graspサーバーで、GRASP-08の有無両方の動作を確認しました。",
    ),
    (
        "Tested with rad 1.12.0 and two nodes on one computer, without the public network.",
        "rad 1.12.0と1台のコンピューター上の2ノードで動作を確認しました。公開ネットワークは使っていません。",
    ),
    (
        "Tested with rclone's S3 client against an S3 server on this computer, not with Filebase.",
        "rcloneのS3クライアントとローカルのS3サーバーで動作を確認しました。Filebaseでは未確認です。",
    ),
    (
        "The Git helper reads the passphrase of the key from FREENET_GIT_PASSPHRASE.",
        "Gitヘルパーは鍵のパスフレーズを環境変数 FREENET_GIT_PASSPHRASE から読みます。",
    ),
    (
        "The creation of a repository waits about 30 seconds, while the helper looks for an existing one.",
        "リポジトリの作成には約30秒かかります。ヘルパーが既存のものを探すためです。",
    ),
    (
        "The identity is one unencrypted key file (~/.twigpine/identity.pem). Back it up; it cannot be recovered.",
        "アカウントは暗号化されていない1つの鍵ファイル(~/.twigpine/identity.pem)です。復旧できないため、控えを保管してください。",
    ),
    (
        "The list shows the names of private repositories too, but the service does not say which ones are private.",
        "一覧には非公開リポジトリの名前も含まれますが、どれが非公開かをサービスは示しません。",
    ),
    (
        "The service calls itself a preview; do not keep the only copy there.",
        "サービス自身がプレビュー版としています。唯一の複製を置かないでください。",
    ),
    (
        "URL: rclone-bundle://<rclone remote>/<path>. Only remotes of type crypt count as private.",
        "URL: rclone-bundle://<rcloneリモート>/<パス>。cryptタイプのリモートだけを非公開として扱います。",
    ),
    (
        "Unlisted repositories can be read by anyone who has the URL.",
        "限定公開のリポジトリは、URLを知っている人なら誰でも読めます。",
    ),
    (
        "Without crypt, content pinned to IPFS is public and cannot be withdrawn.",
        "cryptを使わないと、IPFSに固定した内容は公開され、取り消せません。",
    ),
    (
        "Your npub is public. The nsec is the identity itself; whoever has it is you, and nobody can reset it.",
        "npubは公開情報です。nsecはアカウントそのもので、持っている人が本人とみなされ、誰にも再発行できません。",
    ),
    (
        "`gh auth logout` for the active account",
        "使用中のアカウントに `gh auth logout` を実行します",
    ),
    (
        "`git-remote-keybase` ends a push only after the servers took everything, and keeps no copy. `gm sync --verify` also switches off the cache of the local Keybase program and reads everything from the servers.",
        "`git-remote-keybase` は、サーバーがすべて受け取ってからプッシュを終え、複製を残しません。「外部の複製を確認」では、ローカルのKeybaseのキャッシュを使わず、すべてサーバーから読み戻します。",
    ),
    (
        "`rclone config disconnect` for the remote that `gm account use` chose; only some services can do it, and the settings stay",
        "選択中のリモートに `rclone config disconnect` を実行します。対応するサービスは一部だけで、設定は残ります",
    ),
    (
        "`sf auth logout`, which also revokes the Git credentials that `sf` made",
        "`sf auth logout` を実行します。`sf` が作ったGitの資格情報も失効します",
    ),
    (
        "a device key never leaves its device; make a recovery key with `keybase paperkey` and enter it during `gm auth login keybase`",
        "デバイスの鍵は外に出せません。`keybase paperkey` で復旧用の鍵を作り、ログイン時に入力してください",
    ),
    (
        "a repository is private when its announcement says so and its servers refuse strangers",
        "告知が非公開を示し、サーバーが第三者を拒否する場合に、非公開と判断します",
    ),
    (
        "a repository that is not on this computer yet needs a running node (`rad node start`)",
        "このコンピューターにまだないリポジトリには、起動中のノードが必要です(`rad node start`)",
    ),
    (
        "a token (dgp_... or dga_...) with repo:read, repo:write and repo:create",
        "repo:read、repo:write、repo:create を持つトークン(dgp_... か dga_...)",
    ),
    (
        "an HTTPS address that answers without a login is public; everything else is unknown, so declare it",
        "ログインなしで応答するHTTPSのURLは公開と判断します。それ以外は不明なので、自分で指定してください",
    ),
    (
        "an address that ends in #private: everybody can download the encrypted data, and only your key opens it",
        "#private で終わるURL: 暗号化データは誰でもダウンロードできますが、開けるのは自分の鍵だけです",
    ),
    (
        "asks the relays of ngit, or those in the Git settings nostr.relay-default-set and nostr.grasp-default-set",
        "ngitのリレー、またはGit設定 nostr.relay-default-set と nostr.grasp-default-set のリレーに問い合わせます",
    ),
    ("checked with public repositories", "公開リポジトリで確認しました"),
    (
        "copies rclone.conf, without which nobody can read a crypt remote",
        "rclone.conf をコピーします。これがないとcryptリモートを誰も読めません",
    ),
    (
        "every repository is end-to-end encrypted",
        "すべてのリポジトリがエンドツーエンドで暗号化されます",
    ),
    (
        "everything on this network can be read by anyone, and it has no access control",
        "このネットワークの内容は誰でも読め、アクセス制御はありません",
    ),
    (
        "everything sent to this provider is public and may be permanent",
        "このプロバイダーに送った内容はすべて公開され、永久に残る可能性があります",
    ),
    (
        "for a directory on this computer or on a server that you reach with SSH; HTTPS servers have no common way to create one",
        "このコンピューターか、SSHで接続できるサーバーのフォルダーに作成します。HTTPSサーバーには共通の作成方法がありません",
    ),
    (
        "git-remote-freenet 0.1.28 refuses to delete a ref, because the contract that holds the refs has no such operation",
        "git-remote-freenet 0.1.28は参照の削除を拒否します。参照を保持するコントラクトに削除操作がないためです",
    ),
    (
        "gittr and other NIP-34 clients use the same repositories.",
        "gittrなど他のNIP-34クライアントも同じリポジトリを使います。",
    ),
    ("give the URL instead of a name", "名前ではなくURLを指定してください"),
    (
        "gm pushes to it like to any other target. Its own mirror fetches from the original, overwrites refs and deletes branches there, which gm's protection cannot prevent.",
        "他のバックアップ先と同じく通常のプッシュで同期します。公式ミラーは元から取得して参照の上書きとブランチの削除を行い、GitMultiの保護が効かないため使いません。",
    ),
    ("if the server supports it", "サーバーが対応している場合"),
    (
        "if the server supports it; the website does not say",
        "サーバーが対応している場合。Webサイトに記載はありません",
    ),
    (
        "in the own account; `sf` has no command that creates a repository in an organisation",
        "自分のアカウントに作成します。`sf` に組織のリポジトリを作るコマンドはありません",
    ),
    (
        "knots have an LFS server, tangled.org only forwards Git: use the address of the knot or SSH",
        "LFSサーバーはknotにあり、tangled.orgはGitを中継するだけです。knotのURLかSSHを使ってください",
    ),
    (
        "looks into crypt remotes on top of S3 storage",
        "S3ストレージ上のcryptリモートを調べます",
    ),
    ("looks up to four directories deep", "4階層下のフォルダーまで調べます"),
    (
        "needs a server with GRASP-08 in the Git setting nostr.grasp-default-set; whoever runs it can read everything",
        "Git設定 nostr.grasp-default-set にGRASP-08対応サーバーが必要です。サーバーの運営者はすべて読めます",
    ),
    (
        "neither the REST API nor the MCP server has a request that lists repositories; the website shows them",
        "REST APIにもMCPサーバーにもリポジトリの一覧機能がありません。Webサイトで確認してください",
    ),
    (
        "new repositories are private; for a public one gm asks for it, and an owner has to approve that on the website",
        "新しいリポジトリは非公開です。公開を選ぶと申請し、所有者がWebサイトで承認します",
    ),
    (
        "nobody can withdraw what was sent to this provider",
        "このプロバイダーに送った内容は誰にも取り消せません",
    ),
    (
        "older bundles keep the branch until they are replaced",
        "古いバンドルは、置き換えられるまでブランチを保持します",
    ),
    (
        "only a crypt remote counts as private",
        "cryptリモートだけを非公開として扱います",
    ),
    (
        "only when this computer has no rclone.conf yet",
        "このコンピューターにまだrclone.confがない場合のみ",
    ),
    ("protected branches refuse it", "保護されたブランチでは拒否されます"),
    (
        "providers.twigpine.endpoint selects the node for gm, the twigpine CLI and its Git helper; without it gm uses TWIGPINE_NODE or https://node.twigpine.com.",
        "providers.twigpine.endpoint で、GitMulti・twigpine CLI・Gitヘルパーが使うノードを選びます。未設定なら TWIGPINE_NODE か https://node.twigpine.com を使います。",
    ),
    (
        "publishes a repository without branches",
        "ブランチのない空のリポジトリを公開します",
    ),
    (
        "publishes the announcement with `ngit init`, but no commits",
        "`ngit init` で告知だけを公開し、コミットは送りません",
    ),
    ("registers your identity at the node", "アカウントをノードに登録します"),
    (
        "removes the token from this computer; revoke it on the website too",
        "このコンピューターからトークンを削除します。Webサイトでも無効にしてください",
    ),
    (
        "shows the user name that you gave during the login",
        "ログイン時に入力したユーザー名を表示します",
    ),
    (
        "starts `gh auth login`, or gives a token from standard input to `gh`, which keeps the credential",
        "`gh auth login` を開始します。資格情報は `gh` が保管します",
    ),
    (
        "starts `keybase login`; there you can also use a paper key to recover the account on a new computer",
        "`keybase login` を開始します。新しいコンピューターでは、ペーパーキーでアカウントを復旧できます",
    ),
    (
        "starts `keybase signup`, which asks its own questions",
        "`keybase signup` を開始し、必要な質問に答えます",
    ),
    ("starts `ngit account login -i`", "`ngit account login -i` を開始します"),
    (
        "starts `rad auth`, which unlocks the key or creates the first identity",
        "`rad auth` を開始し、鍵のロックを解除するか、最初のアカウントを作成します",
    ),
    (
        "starts `rclone config`, or `rclone config reconnect` for the remote that `gm account use` chose",
        "`rclone config`、または選択中のリモートの `rclone config reconnect` を開始します",
    ),
    (
        "starts `rclone config`, where you create the storage and a crypt remote on top of it",
        "`rclone config` を開始します。ストレージと、その上のcryptリモートを作成してください",
    ),
    (
        "starts `rclone config`, where you enter the S3 keys",
        "`rclone config` を開始します。S3キーを入力してください",
    ),
    (
        "starts `sf auth login`; `sf` keeps the session, and gm stores nothing",
        "`sf auth login` を開始します。セッションは `sf` が保管し、GitMultiは何も保存しません",
    ),
    (
        "starts `tangled auth login`, which opens your browser",
        "`tangled auth login` を開始し、ブラウザーを開きます",
    ),
    ("the configured rclone remotes", "設定済みのrcloneリモート"),
    (
        "the identity is an account at your PDS (AT Protocol); create, move and recover it there",
        "アカウントはPDS(AT Protocol)にあります。作成・移行・復旧はPDSで行ってください",
    ),
    (
        "the operator of the node can read the data",
        "ノードの運営者はデータを読めます",
    ),
    (
        "the password or access token for Git over HTTPS; also pass --account <user name>",
        "HTTPSでのGit用のパスワードかアクセストークン。アカウント名も入力してください",
    ),
    (
        "the service documents only Git itself: no API, CLI or documentation page answered on 2026-12-31 (/docs, /api, /api/v1/version and the sitemap return 404); use the website",
        "サービスが公開しているのはGitだけです。2026-12-31時点でAPI・CLI・文書のページはありませんでした。Webサイトを使ってください",
    ),
    (
        "the service has no way to check a token, so the first fetch or push shows whether it works",
        "サービスにトークンの確認方法がないため、有効かどうかは最初の取得かプッシュで分かります",
    ),
    (
        "the service keeps the account; it has no private key that could be created, moved or exported",
        "アカウントはサービスが管理します。作成・移行・書き出しできる秘密鍵はありません",
    ),
    (
        "the service's documentation says that Git LFS is not supported",
        "サービスの文書に、Git LFSは非対応と記載されています",
    ),
    (
        "the source code has only a web form that needs a browser session; the API that accepts tokens has no such route, and a push does not create a repository",
        "作成方法はブラウザーでのWebフォームだけです。トークンを使えるAPIに作成機能はなく、プッシュしてもリポジトリは作られません",
    ),
    (
        "their address names the knot, because tangled.org does not show them even to their owner; the guarantee depends on the knot",
        "tangled.orgは所有者にも表示しないため、URLはknotを指します。非公開の保証はknotに依存します",
    ),
    (
        "there is no session to end: the key is the identity, and removing it would destroy the account",
        "終了するセッションはありません。鍵がアカウントそのもので、削除するとアカウントを失います",
    ),
    (
        "there is no session: a key is the account; use `gm account create freenet` or `gm account import freenet`",
        "セッションはありません。鍵がアカウントです。下の「新規作成」か「取り込み」を使ってください",
    ),
    (
        "there is no session: a key is the account; use `gm account create iris` or `gm account import iris`",
        "セッションはありません。鍵がアカウントです。下の「新規作成」か「取り込み」を使ってください",
    ),
    // Steps of the setup, checks and their remedies.
    ("yes", "はい"),
    ("not installed", "導入されていません"),
    ("installed", "導入済み"),
    ("{}: not installed", "{}: 導入されていません"),
    (
        "{}: version {} is older than {}, which gm needs",
        "{}: バージョン {} は、必要な {} より古いです",
    ),
    ("installed together with {}", "{} と一緒に導入されます"),
    ("run `gm backup key init`", "設定画面で「鍵を作成」を押してください"),
    ("install it: {}", "導入方法: {}"),
    ("update it: {}", "更新方法: {}"),
    (
        "version {} is older than {}, which gm needs",
        "バージョン {} は、必要な {} より古いです",
    ),
    (
        "version {}; gm was tested with {}",
        "バージョン {}(動作を確認した版は {})",
    ),
    (
        "if something fails, compare with that version",
        "問題が起きたら、確認済みの版と比べてください",
    ),
    ("version {}", "バージョン {}"),
    (
        "no, because nobody can withdraw what was sent there",
        "無効です。送った内容を誰も取り消せないためです",
    ),
    (
        "no, because it is experimental or was not tested with the service",
        "無効です。実験的か、サービスで未検証のためです",
    ),
    (
        "run `gm provider enable {}`",
        "上のスイッチで有効にしてください(`gm provider enable {}`)",
    ),
    (
        "run `gm provider setup {} --online`",
        "「接続を確認」を押してください(`gm provider setup {} --online`)",
    ),
    (
        "run `gm auth login {} --account <user name>` and paste the token, or add --token-stdin. Token: {}",
        "「トークンでログイン」を使ってください(`gm auth login {}`)。トークン: {}",
    ),
    (
        "run `gm auth login {}` and paste the token, or add --token-stdin. Token: {}",
        "「トークンでログイン」を使ってください(`gm auth login {}`)。トークン: {}",
    ),
    (
        "run `gm auth login radicle` in a terminal where `ssh-agent` runs, or add --passphrase-stdin",
        "「鍵のロックを解除」を使うか、`ssh-agent` が動くターミナルで `gm auth login radicle` を実行してください",
    ),
    ("run `gm auth login {}`", "ログインしてください(`gm auth login {}`)"),
    ("see `gm provider info {}`", "`gm provider info {}` を参照してください"),
    ("not logged in", "ログインしていません"),
    ("not logged in; {}", "ログインしていません({})"),
    ("the session has ended; {}", "セッションが終了しています({})"),
    ("sf has no valid session", "`sf` に有効なセッションがありません"),
    ("no token is stored", "トークンが保存されていません"),
    ("the service refused the token", "サービスがトークンを拒否しました"),
    (
        "stored without a check, which the service does not offer",
        "確認せずに保存しました(サービスに確認方法がありません)",
    ),
    (
        "not checked, because that asks the service",
        "未確認です(サービスへの問い合わせが必要です)",
    ),
    ("solve this problem first", "先にこの問題を解決してください"),
    ("a local node answers", "ローカルノードが応答しています"),
    (
        "no local Freenet node answers on port 7509",
        "ポート7509でローカルのFreenetノードが応答しません",
    ),
    ("{} does not answer", "{} が応答しません"),
    ("{} is registered at {}", "{} は {} に登録済みです"),
    ("registered at {}", "{} に登録済み"),
    (
        "the identity is not registered at {}",
        "アカウントが {} に登録されていません",
    ),
    (
        "the Git settings hold a private key in plain text ({})",
        "Gitの設定に秘密鍵が平文で入っています({})",
    ),
    ("no passphrase protects it", "パスフレーズで保護されていません"),
    (
        "RAD_PASSPHRASE holds a passphrase for it",
        "環境変数 RAD_PASSPHRASE にパスフレーズがあります",
    ),
    ("unlocked in the SSH agent", "SSHエージェントでロック解除済みです"),
    (
        "a passphrase protects it, and {}, so nothing can be pushed or signed",
        "パスフレーズで保護されていて、まだ使えません({})。プッシュと署名ができません",
    ),
    (
        "gm cannot tell whether it is locked: {}",
        "ロック状態を確認できません: {}",
    ),
    ("running", "起動中"),
    (
        "stopped, so changes stay on this computer",
        "停止中のため、変更はこのコンピューターに留まります",
    ),
    (
        "no encrypted remote is configured",
        "暗号化リモートが設定されていません",
    ),
    (
        "run `rclone config`: create the storage, then a remote of type crypt on top of it",
        "`rclone config` でストレージを作り、その上にcryptタイプのリモートを作ってください",
    ),
    ("{} configured remote(s)", "設定済みのリモート: {}個"),
    ("run `{}`", "`{}` を実行してください"),
    ("check {}", "{} を確認してください"),
    ("update Git", "Gitを更新してください"),
    ("{} is older than {}", "{} は {} より古いです"),
    (
        "{}; pushes to targets that are not private are refused",
        "{}。非公開でない宛先へのプッシュは拒否します",
    ),
    ("reachable", "利用できます"),
    (
        "not configured; --purge-sensitive will refuse to run",
        "未設定です。`--purge-sensitive` は実行を拒否します",
    ),
    ("{} recipient(s)", "受取人: {}件"),
    (
        "the {} directory is open to other users",
        "{} フォルダーが他のユーザーから見えます",
    ),
    (
        "`gm` on PATH is another program ({})",
        "PATH上の `gm` は別のプログラムです({})",
    ),
    (
        "GraphicsMagick also installs `gm`; use the command `gmulti`",
        "GraphicsMagickも `gm` を導入します。`gmulti` コマンドを使ってください",
    ),
    (
        "the shell setup in {} may define `gm` as an alias of `git merge`",
        "{} のシェル設定が、`gm` を `git merge` の別名にしている可能性があります",
    ),
    (
        "`gm push` would then run `git merge push`; use the command `gmulti`",
        "その場合 `gm push` は `git merge push` になります。`gmulti` コマンドを使ってください",
    ),
    (
        "the Git configuration has the key {}",
        "Gitの設定に平文の秘密情報らしい項目があります: {}",
    ),
    (
        "docs/AUTH.md explains how to move the key into the credential store with `ngit account login`, without showing it",
        "鍵を表示せずに `ngit account login` で資格情報ストアへ移す方法は docs/AUTH.md にあります",
    ),
    (
        "move the value into a credential store with the tool that owns it; gm does not change it",
        "その値を管理するツールで資格情報ストアへ移してください。GitMultiは変更しません",
    ),
    ("ready", "準備完了"),
    ("no backup target is configured", "バックアップ先が設定されていません"),
    ("never synchronised", "まだ同期していません"),
    (
        "last success {}; whether it left this computer is unknown: {}",
        "最後の成功 {}。外部に届いたかは不明です: {}",
    ),
    ("last success {}", "最後の成功 {}"),
    (
        "not synchronised since the push of {}",
        "{} のプッシュ以降、同期していません",
    ),
    (
        "saved on this computer, but not confirmed outside: {}",
        "このコンピューターに保存しましたが、外部では未確認です: {}",
    ),
    ("last attempt {} did not succeed: {}", "{} の同期は失敗しました: {}"),
    ("{} operation(s) did not finish", "完了していない操作: {}件"),
    ("account: {}", "アカウント: {}"),
    ("enabled: {}", "有効化: {}"),
    ("connection: {}", "接続: {}"),
    ("node: {}", "ノード: {}"),
    ("key: {}", "鍵: {}"),
    // What is known about the copies.
    (
        "the helper of Hashtree reported success. It also keeps the data here, so only a read from outside shows what the servers have",
        "Hashtreeのヘルパーは成功と報告しました。データはこのコンピューターにも残るため、サーバーにあるかは外部から読み戻して初めて分かります",
    ),
    (
        "the official helper ends a push only after the servers of Keybase took everything, and it keeps no copy here",
        "公式ヘルパーは、Keybaseのサーバーがすべて受け取ってからプッシュを終えます。ローカルに複製は残しません",
    ),
    (
        "the relays do not show the repository yet",
        "リレーにまだリポジトリが表示されていません",
    ),
    (
        "the helper reported success; the servers of a private repository do not answer strangers",
        "ヘルパーは成功と報告しました。非公開リポジトリのサーバーは第三者に応答しません",
    ),
    (
        "the relays show the repository, but none of its Git servers can be asked over HTTPS",
        "リレーにリポジトリはありますが、HTTPSで確認できるGitサーバーがありません",
    ),
    (
        "{} of {} Git server(s) show all branches and tags",
        "全ブランチとタグがあるGitサーバー: {} / {}",
    ),
    (
        "{} of {} other node(s) report the present state",
        "最新状態を報告した他のノード: {} / {}",
    ),
    (
        "the knot of the repository shows the commits",
        "リポジトリのknotでコミットを確認しました",
    ),
    (
        "the node on this computer accepted the data. Freenet does not say which other nodes keep it, or for how long",
        "このコンピューターのノードがデータを受け取りました。どのノードがいつまで保持するかをFreenetは示しません",
    ),
    (
        "a directory of this computer; gm cannot tell whether it lies on another device",
        "このコンピューターのフォルダーです。別の装置にあるかは判断できません",
    ),
    (
        "the network does not say who has a copy",
        "誰が複製を持つかをネットワークは示しません",
    ),
    (
        "rclone read it from its storage; gm does not know on which computer that is",
        "rcloneがストレージから読みました。どのコンピューターかは分かりません",
    ),
    ("the server shows the commits", "サーバー上のコミットを確認しました"),
    ("there is nothing to compare", "比較する対象がありません"),
    (
        "{} ref(s) came back from outside with all of their commits",
        "{}個の参照を、全コミットとともに外部から読み戻しました",
    ),
    (
        "the copy outside is older or incomplete: {}",
        "外部の複製が古いか不完全です: {}",
    ),
    ("{}. gm could not read it back: {}", "{}。読み戻せませんでした: {}"),
    (
        "the Radicle node is stopped; `rad node start` lets others fetch the commits",
        "Radicleノードが停止中です。`rad node start` で他のノードが取得できるようになります",
    ),
    (
        "the node does not offer this repository to others; `gm sync` starts that",
        "ノードがこのリポジトリを配布していません。同期すると配布を始めます",
    ),
    (
        "announced, but no other node has the repository yet. Each node decides itself what it keeps",
        "通知しましたが、まだ他のノードにありません。何を保持するかは各ノードが決めます",
    ),
    (
        "the node {} runs on this computer",
        "ノード {} はこのコンピューターで動いています",
    ),
    (
        "{} has the commits; nobody says whether other nodes do",
        "{} にコミットがあります。他のノードにあるかは不明です",
    ),
    (
        "a token is stored; the service has no way to check it",
        "トークンを保存済みです。サービスに確認方法がありません",
    ),
    (
        "{} runs the workflows in `{}` of a copy too; {}",
        "{} は複製先でも `{}` のワークフローを実行します。{}",
    ),
    (
        "the settings of the repository at {} can switch that off",
        "{} のリポジトリ設定で無効にできます",
    ),
    (
        "a directory `{}` with only a README stops that",
        "READMEだけの `{}` フォルダーを置くと止められます",
    ),
    // Failures.
    (
        "the connection or the server has a problem, not your account; try again later or from another network",
        "アカウントではなく、接続かサーバーの問題です。後で、または別のネットワークから試してください",
    ),
    ("the service could not be reached", "サービスに接続できませんでした"),
    ("the service did not answer", "サービスが応答しませんでした"),
    (
        "the service did not answer with JSON",
        "サービスの応答がJSONではありません",
    ),
    (
        "the service may show a login or bot-check page, or its API has changed",
        "ログイン画面やボット確認が表示されたか、APIが変更された可能性があります",
    ),
    ("the service answered {}", "サービスの応答コード: {}"),
    ("there is no directory {}", "フォルダーがありません: {}"),
    ("{} was not found", "{} が見つかりません"),
    (
        "run `gm doctor` to see what is installed and how to install it",
        "導入状況と導入方法は「診断」で確認できます",
    ),
    (
        "{} possible secret(s) found in the data to send; nothing was sent",
        "送信するデータに機密情報の疑いを{}件検出したため、何も送りませんでした",
    ),
    (
        "revoke any real credential first, then remove it from the history. For a false positive, run `gmulti scan allow <fingerprint> --reason <text>`",
        "本物の資格情報なら、先に失効させてから履歴から削除してください。誤検出なら「機密検査」で許可できます",
    ),
    (
        "revoke any real credential first, then remove it from the history. For a false positive, run `gm scan allow <fingerprint> --reason <text>`",
        "本物の資格情報なら、先に失効させてから履歴から削除してください。誤検出なら「機密検査」で許可できます",
    ),
    ("`{}` failed", "`{}` が失敗しました"),
    (
        "this directory is not in a Git repository",
        "このフォルダーはGitリポジトリではありません",
    ),
    (
        "change to a repository, or run `gm init` or `gm clone`",
        "Gitリポジトリのフォルダーを選んでください",
    ),
    (
        "a passphrase protects the key, and nothing on this computer has unlocked it: start `ssh-agent` in your terminal, unlock the key there (for Radicle with `gm auth login radicle`), and run the command again in the same terminal",
        "鍵がパスフレーズで保護され、ロックが解除されていません。SSHエージェントを起動し、鍵のロックを解除してからやり直してください(Radicleはアカウント画面で解除できます)",
    ),
    ("another gm process is changing {}", "別のGitMultiが変更中です: {}"),
    (
        "wait for it to finish, then run the command again",
        "終わるのを待ってから、やり直してください",
    ),
    (
        "`gm sync --retry-failed` goes on; nothing on the target was lost",
        "「失敗分を再試行」で続けられます。バックアップ先のデータは失われていません",
    ),
    ("stopped before it was finished", "完了前に中止しました"),
    ("no such backup target: {}", "バックアップ先がありません: {}"),
    (
        "the backup target {} already exists",
        "バックアップ先 {} は既にあります",
    ),
    (
        "the backup target {} already uses this URL",
        "このURLはバックアップ先 {} で使用中です",
    ),
    (
        "this is a shallow clone, so the backups would be incomplete; nothing was sent",
        "浅いクローンでは不完全なバックアップになるため、何も送りませんでした",
    ),
    (
        "this is a shallow clone, so a backup of it could not be restored",
        "浅いクローンのバックアップは復元できないため、作成しませんでした",
    ),
    (
        "run `git fetch --unshallow`, then retry",
        "`git fetch --unshallow` を実行してから、やり直してください",
    ),
    (
        "the primary remote {} has no branches or tags",
        "プライマリ {} にブランチもタグもありません",
    ),
    (
        "the repository may have been deleted or recreated. Nothing was changed on the backups; restore from one with `gm restore`",
        "リポジトリが削除か再作成された可能性があります。バックアップ先は変更していません。「復元」から戻せます",
    ),
    (
        "the system credential store is not available",
        "OSの資格情報ストアを利用できません",
    ),
    (
        "on Linux, start and unlock a Secret Service provider such as gnome-keyring or KWallet; for automation, pass tokens through the documented GM_<PROVIDER>_TOKEN variable",
        "gnome-keyringやKWalletなどのSecret Serviceを起動し、ロックを解除してください",
    ),
    ("{} already exists", "{} は既にあります"),
    ("{} already exists and is not empty", "{} は既にあり、空ではありません"),
    ("branch {} already exists", "ブランチ {} は既にあります"),
    ("choose another name with --branch", "別のブランチ名を指定してください"),
    (
        "choose a new directory; gm does not write into existing ones",
        "新しいフォルダーを指定してください。既存のフォルダーには書き込みません",
    ),
    (
        "gm never overwrites this kind of file; choose another path",
        "この種類のファイルは上書きしません。別の場所を指定してください",
    ),
    ("{} is disabled because {}", "{} は無効です({})"),
    (
        "read `gm provider info {}`, then run `gm provider enable {}`",
        "注意点を確認してから有効にしてください(`gm provider info {}` / `gm provider enable {}`)",
    ),
    ("{} does not support {} through gm", "{} は {} に対応していません"),
    (
        "`gm provider info {}` lists what is supported",
        "対応機能は `gm provider info {}` で確認できます",
    ),
    ("no terminal program was found", "ターミナルが見つかりません"),
    (
        "run `{}` in a terminal, then check again",
        "ターミナルで `{}` を実行してから、再確認してください",
    ),
    (
        "the official program ended with code {}",
        "公式クライアントがコード {} で終了しました",
    ),
    ("the operation ended unexpectedly", "処理が予期せず終了しました"),
    // Names that say what a thing is.
    ("Generic Git remote", "その他のGitサーバー"),
    ("rclone storage (crypt)", "rcloneストレージ"),
    ("Filebase and other hosted IPFS storage", "FilebaseなどのIPFSストレージ"),
    (
        "run `gm auth login {}{}` and paste the token, or add --token-stdin. Token: {}",
        "下の「ログイン」からトークンを入力してください(`gm auth login {}{}`)。トークン: {}",
    ),
    // Errors and what helps against them.
    (
        "gm does not select accounts for {}",
        "{} のアカウントはGitMultiからは切り替えられません",
    ),
    (
        "use the official tool to switch the account",
        "公式クライアントでアカウントを切り替えてください",
    ),
    ("{} has no account {}", "{} にアカウント {} はありません"),
    (
        "`gm account list {}` shows them",
        "アカウント画面の一覧を確認してください(`gm account list {}`)",
    ),
    ("no token is stored for {}", "{} のトークンは保存されていません"),
    (
        "run `gm auth login {} --account {} --token-stdin`",
        "アカウント画面でトークンを入力してください(`gm auth login {} --account {} --token-stdin`)",
    ),
    ("`ssh-agent` did not start", "`ssh-agent` を起動できませんでした"),
    (
        "Software Heritage archiving is turned off",
        "Software Heritageへの保存は無効になっています",
    ),
    (
        "run `gm archive enable` after reading `gm archive --help`; archived history is public and permanent",
        "`gm archive --help` を読んでから `gm archive enable` を実行してください。保存した履歴は公開され、永久に残ります",
    ),
    (
        "Software Heritage needs a public https:// clone URL",
        "Software Heritageには、公開されたhttps://のURLが必要です",
    ),
    ("pass the public URL with --url", "--url で公開URLを指定してください"),
    (
        "the repository cannot be read without credentials, so it is not public",
        "ログインなしでは読めないため、公開リポジトリではありません",
    ),
    (
        "the service reports this repository as {}",
        "サービスはこのリポジトリを {} と報告しています",
    ),
    (
        "this repository has no successful review",
        "このリポジトリには、合格した事前確認がありません",
    ),
    (
        "run `gm archive review` first and answer its manual checks",
        "先に `gm archive review` を実行し、手動の確認項目に答えてください",
    ),
    ("the review is too old", "事前確認から時間が経ちすぎています"),
    (
        "run `gm archive review` again",
        "`gm archive review` をもう一度実行してください",
    ),
    (
        "the repository changed after the review",
        "事前確認の後にリポジトリが変わりました",
    ),
    (
        "archiving is public and permanent, and needs approval",
        "アーカイブは公開され永久に残るため、承認が必要です",
    ),
    (
        "after checking the repository by hand, repeat the command with --approve {}",
        "リポジトリを自分で確認してから、--approve {} を付けて同じコマンドを実行してください",
    ),
    (
        "expected a snapshot, revision or release SWHID",
        "スナップショット・リビジョン・リリースのSWHIDが必要です",
    ),
    ("example: swh:1:snp:<40 hex digits>", "例: swh:1:snp:<16進数40桁>"),
    (
        "the archive could not prepare the download",
        "アーカイブ側でダウンロードを準備できませんでした",
    ),
    ("no reason given", "理由は示されていません"),
    ("the archive could not be unpacked", "アーカイブを展開できませんでした"),
    (
        "the archive does not contain a Git repository",
        "アーカイブにGitリポジトリが含まれていません",
    ),
    ("invalid age recipient", "ageの受信者が正しくありません"),
    (
        "a recipient is a public value that starts with `age1`; never put an AGE-SECRET-KEY here",
        "受信者は `age1` で始まる公開の値です。AGE-SECRET-KEY は絶対に入力しないでください",
    ),
    (
        "a backup key already exists; it was not replaced",
        "バックアップ用の鍵はすでにあります。置き換えていません",
    ),
    (
        "replacing it would make existing backups unreadable; `gm backup key show` prints the public recipient",
        "置き換えると既存のバックアップを読めなくなります。公開の受信者は設定画面で確認できます",
    ),
    (
        "there is no backup key in the credential store",
        "OSの資格情報ストアにバックアップ用の鍵がありません",
    ),
    ("cannot read the identity file", "鍵のファイルを読み取れません"),
    (
        "no key is available to decrypt the backup",
        "バックアップを復号する鍵がありません",
    ),
    (
        "pass the age identity file with --identity-file, or unlock the system credential store",
        "鍵のファイルを指定するか、OSの資格情報ストアのロックを解除してください",
    ),
    (
        "no encryption recipient is configured, so no backup was made",
        "暗号化に使う鍵が未設定のため、バックアップを作成しませんでした",
    ),
    (
        "run `gm backup key init`, or set backup.recipients to an age public key you control",
        "設定画面で「鍵を作成」を押すか、backup.recipients に自分のageの公開鍵を設定してください",
    ),
    (
        "the encrypted backup could not be written",
        "暗号化バックアップを書き込めませんでした",
    ),
    ("cannot read {}", "{} を読み取れません"),
    ("backup {} is damaged", "バックアップ {} は壊れています"),
    (
        "its size or checksum differs from the record",
        "サイズまたはチェックサムが記録と異なります",
    ),
    ("backup {} cannot be decrypted", "バックアップ {} を復号できません"),
    ("no such local backup: {}", "このローカルバックアップはありません: {}"),
    ("`gm backup local` shows them", "「復元」タブで一覧を確認できます"),
    (
        "backup {} is readable, but it cannot be restored",
        "バックアップ {} は読めますが、復元できません",
    ),
    (
        "it was probably made from a shallow or damaged clone; make a new backup from a complete one",
        "履歴が不完全なクローンから作られた可能性があります。完全なクローンから作り直してください",
    ),
    (
        "the backup does not contain a valid bundle",
        "バックアップに正しいバンドルがありません",
    ),
    (
        "use rclone-bundle://<rclone remote>/<path>",
        "rclone-bundle://<ストレージ名>/<フォルダー> の形で指定してください",
    ),
    ("rclone could not {}", "rcloneの処理に失敗しました: {}"),
    ("rclone printed an unknown format", "rcloneの出力形式を認識できません"),
    ("update rclone to 1.68 or later", "rcloneを1.68以降に更新してください"),
    (
        "rclone has no remote named {}",
        "rcloneに {} というストレージはありません",
    ),
    (
        "create it with `rclone config`",
        "「ストレージ」画面から追加してください",
    ),
    (
        "{} bundle(s) named in the manifest no longer exist on the storage",
        "目録に載っているバンドル {} 件が、ストレージから消えています",
    ),
    (
        "it has no record; the upload may be incomplete",
        "記録がありません。アップロードが途中で終わった可能性があります",
    ),
    (
        "the manifest did not name the bundle {}; gm uses it again",
        "目録に載っていなかったバンドル {} を、再び使います",
    ),
    ("the bundle {} was left out: {}", "バンドル {} を除外しました: {}"),
    (
        "the uploaded bundle is large, so only its size was compared",
        "バンドルが大きいため、サイズだけを比較しました",
    ),
    (
        "the manifest does not name the new bundle yet; the next `gm sync` adds it from the bundle's own record",
        "目録にはまだ新しいバンドルが載っていません。次の同期で、バンドル自身の記録から追加します",
    ),
    (
        "deleted {} older bundle(s), because the new one contains everything in them",
        "古いバンドル {} 件を削除しました。内容はすべて新しいバンドルに含まれています",
    ),
    (
        "{} bundles are stored, more than backup.keep_bundles = {}, because the older ones hold commits that the new one does not have",
        "バンドルが {} 件あります(backup.keep_bundles = {})。新しいバンドルにないコミットを含むため、古いものを残しています",
    ),
    (
        "a stored Git LFS file is damaged",
        "保存されたGit LFSのファイルが壊れています",
    ),
    (
        "the old bundle {} was not deleted",
        "古いバンドル {} は削除されませんでした",
    ),
    (
        "no such bundle in this backup",
        "このバックアップに、そのバンドルはありません",
    ),
    ("the bundle could not be created", "バンドルを作成できませんでした"),
    ("invalid account name", "アカウント名が正しくありません"),
    (
        "network.jobs must be 1-32 and network.timeout_secs positive",
        "network.jobs は1〜32、network.timeout_secs は正の数にしてください",
    ),
    (
        "backup.keep_bundles must be at least 1",
        "backup.keep_bundles は1以上にしてください",
    ),
    (
        "backup {} is configured twice",
        "バックアップ先 {} が2回設定されています",
    ),
    ("{} is not valid", "{} が正しくありません"),
    (
        "fix the file, replace it with `gm config import`, or move it away to start from the defaults",
        "ファイルを修正するか、`gm config import` で置き換えてください。別の場所へ移すと初期設定に戻ります",
    ),
    (
        "{} uses schema version {}, but this gm supports up to {}",
        "{} の設定形式は {} ですが、このGitMultiが対応するのは {} までです",
    ),
    (
        "update gm; the file was not changed",
        "GitMultiを更新してください。ファイルは変更していません",
    ),
    ("cannot serialise configuration", "設定を書き出せません"),
    (
        "the configuration would contain a credential, so it was not saved",
        "設定に資格情報が含まれるため、保存しませんでした",
    ),
    (
        "store credentials with `gm auth login <provider>`",
        "資格情報はアカウント画面のログインで登録してください",
    ),
    ("no such setting: {}", "この設定項目はありません: {}"),
    (
        "`gm config list` shows the settings",
        "`gm config list` で設定項目を確認できます",
    ),
    ("{} takes exactly one value", "{} に指定できる値は1つだけです"),
    ("{} needs a number", "{} には数値が必要です"),
    ("{} was not changed", "{} は変更していません"),
    ("expected true or false", "true か false を指定してください"),
    (
        "the service asked gm to wait; {} second(s) are left",
        "サービスが待つように求めています。残り {} 秒です",
    ),
    (
        "nothing was sent; run the command again after that time",
        "何も送信していません。時間が経ってからやり直してください",
    ),
    ("{} is older than {}.{}", "{} は {}.{} より古い版です"),
    ("chmod 700 {}", "自分だけが読めるようにしてください: chmod 700 {}"),
    (
        "gm no longer supports what these name: {}",
        "対応を終了したサービスの設定が残っています: {}",
    ),
    (
        "`gm config migrate` cleans them up; `--dry-run` shows what it would change",
        "`gm config migrate` で整理できます。`--dry-run` を付けると変更内容だけを表示します",
    ),
    (
        "`gm backup add <name> <url>`",
        "「バックアップ先を追加」から登録してください",
    ),
    ("`gm sync` updates it now", "「同期」を押すと更新します"),
    ("no answer", "応答がありません"),
    ("`gm sync --status` asks again", "「比較」を押して確認し直してください"),
    ("`gm sync --retry-failed`", "「失敗分を再試行」を押してください"),
    ("`gm sync`", "「すべて同期」を押してください"),
    ("`gm history` shows them", "「履歴」タブで確認できます"),
    ("input/output error", "入出力エラー"),
    ("invalid JSON", "JSONの形式が正しくありません"),
    ("line {} column {}", "{} 行 {} 文字目"),
    ("cannot start {}", "{} を起動できません"),
    ("{} produced too much output", "{} の出力が多すぎます"),
    ("{} did not finish in {}s", "{} が {}秒以内に終わりませんでした"),
    (
        "raise network.timeout_secs, or check the service and the connection",
        "サービスと接続を確認するか、network.timeout_secs を増やしてください",
    ),
    ("`{}` is not installed", "`{}` が導入されていません"),
    ("cannot create directory {}", "フォルダー {} を作成できません"),
    ("path has no parent", "親フォルダーのないパスです"),
    ("cannot write {}", "{} に書き込めません"),
    ("state file is damaged: {}", "状態ファイルが壊れています: {}"),
    (
        "restore the file from a backup of your state directory, or move it away and retry: gm then starts without what it recorded there",
        "状態フォルダーの控えから戻すか、ファイルを別の場所へ移してやり直してください。移した場合、そこにあった記録なしで始めます",
    ),
    ("cannot create {}", "{} を作成できません"),
    (
        "Git's url.*.insteadOf settings rewrite this URL more than once",
        "Gitの url.*.insteadOf 設定が、このURLを2回以上書き換えます",
    ),
    (
        "reads and pushes would use different repositories, so gm could not protect the destination",
        "読み取り先とプッシュ先が変わり、送信先を保護できないためです",
    ),
    (
        "change the insteadOf or pushInsteadOf rule so that its result does not match another rule",
        "insteadOf または pushInsteadOf の結果が、ほかの規則に一致しないようにしてください",
    ),
    (
        "an object is missing from the local repository",
        "ローカルリポジトリに足りないオブジェクトがあります",
    ),
    (
        "gm supports only ref names in UTF-8",
        "UTF-8のブランチ名とタグ名だけに対応しています",
    ),
    (
        "rename the branch or tag with Git",
        "Gitでブランチまたはタグの名前を変更してください",
    ),
    (
        "the remote has a ref with an invalid name",
        "リモートに、名前の正しくない参照があります",
    ),
    (
        "Git refuses this repository because another user owns it; see `git help config`, safe.directory",
        "別のユーザーが所有しているため、Gitがこのリポジトリを拒否しました。`git help config` の safe.directory を参照してください",
    ),
    (
        "the directory `gm` inside the Git directory is a symbolic link",
        "Gitフォルダー内の `gm` がシンボリックリンクになっています",
    ),
    (
        "replace the link with a real directory",
        "リンクを通常のフォルダーに置き換えてください",
    ),
    (
        "another gm process has just registered this repository",
        "別のGitMultiがこのリポジトリを登録したところです",
    ),
    ("run the command again", "もう一度実行してください"),
    ("no such remote: {}", "このリモートはありません: {}"),
    (
        "`gm remote -v` lists the remotes; `gm remote add <name> <url>` adds one",
        "`gm remote -v` で一覧を確認し、`gm remote add <名前> <URL>` で追加できます",
    ),
    (
        "remote {} has {} push URLs",
        "リモート {} にはプッシュ用URLが {} 個あります",
    ),
    (
        "gm protects one destination at a time; keep one push URL and add the others with `gm backup add`",
        "一度に保護できる送信先は1つです。プッシュ用URLを1つにし、残りはバックアップ先として追加してください",
    ),
    ("cannot create the HTTP client", "通信を準備できません"),
    ("the download failed", "ダウンロードに失敗しました"),
    ("invalid redirect", "転送先のURLが正しくありません"),
    ("the reply is too large", "応答が大きすぎます"),
    (
        "a program on this computer did not answer",
        "このコンピューターのプログラムが応答しませんでした",
    ),
    ("no such operation: {}", "この操作の記録はありません: {}"),
    ("`gm history` lists the operations", "「履歴」タブで確認できます"),
    ("there is no such directory", "そのフォルダーはありません"),
    (
        "the data contains Git LFS files, but git-lfs is not installed",
        "Git LFSのファイルが含まれていますが、git-lfs が導入されていません",
    ),
    ("no such directory", "そのフォルダーはありません"),
    ("a download stopped", "ダウンロードが止まりました"),
    (
        "the commits were not sent, because their files would be missing. If this service has no LFS storage, run `gm backup edit <name> --lfs false` to copy only the pointers",
        "ファイルが欠けてしまうため、コミットを送信しませんでした。サービスにLFSの保存領域がない場合は、`gm backup edit <名前> --lfs false` でポインターだけを複製できます",
    ),
    ("APPDATA is not set", "APPDATA が設定されていません"),
    ("HOME is not set", "HOME が設定されていません"),
    (
        "set HOME or {} to an absolute path",
        "HOME または {} に絶対パスを設定してください",
    ),
    ("no system randomness", "システムの乱数を取得できません"),
    ("invalid {} name: {}", "{} の名前が正しくありません: {}"),
    (
        "use 1-64 letters, digits, '-', '_' or '.', starting with a letter or digit",
        "英数字で始まる64文字以内で、英数字・「-」「_」「.」だけを使ってください",
    ),
    (
        "{} is declared private, but the service reports {}",
        "{} は非公開の設定ですが、サービスは {} と報告しています",
    ),
    (
        "the visibility of {} could not be checked ({}); using the declared value `{}`",
        "{} の公開範囲を確認できないため({})、設定値 `{}` を使います",
    ),
    (
        "gm does not send private repositories to {}",
        "非公開リポジトリは {} へ送信しません",
    ),
    (
        "use another provider, or wait for a fixed release of the service's software",
        "別のサービスを使うか、修正版の公開を待ってください",
    ),
    (
        "the primary repository is {}, but {} is {}; nothing was sent",
        "プライマリは {} ですが、{} は {} です。何も送信していません",
    ),
    (
        "make the target private, declare visibility with `gm config set primary_visibility public`, or accept publication with --allow-public",
        "送信先を非公開にしてください。公開してよい場合は、設定で primary_visibility を public にするか、--allow-public を付けて `gm` コマンドで送信してください",
    ),
    (
        "the record of purged commits is damaged: {}",
        "消去済みコミットの記録が壊れています: {}",
    ),
    (
        "do not delete it: without it gm would send the purged history again. Restore both purged-commits files from a backup of your state directory; `gm history` still lists the purge operations",
        "記録を削除しないでください。消去した履歴を再び送信してしまいます。状態フォルダーの控えから、消去済みコミットのファイルを2つとも戻してください。消去の操作は「履歴」タブに残っています",
    ),
    ("{} is not unique", "{} に当てはまるものが複数あります"),
    ("write more characters", "もう少し長く入力してください"),
    ("nothing is blocked under {}", "{} で送信を止めているものはありません"),
    (
        "`gm history purged` lists the operations and objects",
        "`gm history purged` で操作とオブジェクトを確認できます",
    ),
    (
        "{} contains commits or files that were purged because they held sensitive data; nothing was sent",
        "{} に、機密情報のため消去したコミットまたはファイルが含まれています。何も送信していません",
    ),
    (
        "rebase the branch onto the cleaned history. To clean this remote, push the cleaned branch to it with --purge-sensitive. For content that is not sensitive, run `gm history release <operation or object> --reason <text>`",
        "消去後の履歴の上にブランチをリベースしてください。この送信先を消去する場合は、消去後のブランチを --purge-sensitive 付きでプッシュします。機密情報でなければ `gm history release <操作またはオブジェクト> --reason <理由>` で解除できます",
    ),
    (
        "{} has no node that gm can start or stop",
        "{} には、GitMultiから起動・停止できるノードがありません",
    ),
    (
        "{} has no key that gm can unlock",
        "{} には、GitMultiからロックを解除できる鍵がありません",
    ),
    ("unknown provider: {}", "このサービスには対応していません: {}"),
    (
        "`gm provider list` shows the known providers",
        "アカウント画面で対応サービスを確認できます",
    ),
    (
        "remote {} is a mirror remote, which deletes refs implicitly",
        "リモート {} はミラー用のため、参照を自動的に削除します",
    ),
    (
        "run `git config unset remote.{}.mirror`, or add it with `gm backup add`",
        "`git config unset remote.{}.mirror` を実行するか、バックアップ先として追加してください",
    ),
    (
        "no such remote or backup target: {}",
        "このリモートまたはバックアップ先はありません: {}",
    ),
    (
        "`gm remote -v` and `gm backup list` show the configured destinations",
        "「バックアップ」タブと `gm remote -v` で設定済みの送信先を確認できます",
    ),
    (
        "not a fast-forward: {}",
        "履歴が分かれているため、そのままではプッシュできません: {}",
    ),
    (
        "the remote has commits that the pushed commits do not contain",
        "プッシュするコミットに含まれないコミットが、リモートにあります",
    ),
    (
        "fetch and integrate them. To replace them on purpose, use --force-with-lease; gm then saves the old commits first",
        "取得して統合してください。意図して置き換える場合は --force-with-lease を使います。古いコミットは先に退避します",
    ),
    (
        "the remote is not in the state that --force-with-lease expects",
        "リモートが --force-with-lease の想定と異なる状態です",
    ),
    (
        "fetch and review the remote commits, then retry",
        "リモートのコミットを取得して確認し、やり直してください",
    ),
    ("cannot resolve {}", "{} を特定できません"),
    (
        "HEAD is detached; name the branch to push",
        "ブランチを選んでいない状態(detached HEAD)です。プッシュするブランチを指定してください",
    ),
    (
        "HEAD is detached; name the target branch",
        "ブランチを選んでいない状態(detached HEAD)です。送信先のブランチを指定してください",
    ),
    ("no such commit or ref: {}", "このコミットまたは参照はありません: {}"),
    (
        "gm does not know whether {} is private; set it with `gm config set primary_visibility` or `gm backup add --visibility`",
        "{} が非公開か判断できません。設定の primary_visibility、またはバックアップ先の公開範囲を指定してください",
    ),
    (
        "operation {} was interrupted earlier; see `gm history show {}`",
        "操作 {} は以前に中断されました。`gm history show {}` で確認できます",
    ),
    (
        "{} creates a review on the service; the ref itself never appears there, so gm cannot read the result back",
        "{} はサービス側にレビューを作成します。参照自体は表示されないため、結果を読み戻せません",
    ),
    (
        "the private backup key is not available here, so nobody can check that the backup made before the purge is readable; make it available, or accept the risk by confirming this plan",
        "バックアップ用の秘密鍵がここにないため、消去前のバックアップを読めるか確認できません。鍵を使えるようにするか、この計画を承認して進めてください",
    ),
    (
        "the confirmation does not match this plan; the remote or the local refs changed",
        "承認した計画と一致しません。リモートまたはローカルの参照が変わりました",
    ),
    (
        "this push replaces or deletes commits on the remote and needs confirmation",
        "リモートのコミットを置き換えるか削除するため、確認が必要です",
    ),
    (
        "review the plan, then repeat the command with --confirm {}",
        "計画を確認し、--confirm {} を付けて同じコマンドを実行してください",
    ),
    (
        "the push contains {} Git LFS pointer(s), but {} cannot store LFS files",
        "Git LFSのポインターが {} 件ありますが、{} はLFSのファイルを保存できません",
    ),
    (
        "clones from this service would miss the file contents; use a service with LFS support",
        "ここからクローンするとファイルの中身が欠けます。LFSに対応したサービスを使ってください",
    ),
    (
        "the prepared state is not the planned one; nothing was uploaded",
        "準備した内容が計画と異なるため、何もアップロードしませんでした",
    ),
    (
        "{} still points to this backup",
        "{} はまだこのバックアップを指しています",
    ),
    (
        "create an empty repository for the new primary, then run `gm remote set-url {} <new URL>`",
        "新しいプライマリ用に空のリポジトリを作り、`gm remote set-url {} <新しいURL>` を実行してください",
    ),
    (
        "the backup has no branches or tags",
        "バックアップにブランチもタグもありません",
    ),
    (
        "the new primary already has other commits for: {}",
        "新しいプライマリに、別のコミットがすでにあります: {}",
    ),
    (
        "this command only adds branches and tags. Use an empty repository, or restore single branches with `gm restore`",
        "この操作はブランチとタグの追加だけを行います。空のリポジトリを使うか、「復元」でブランチを個別に戻してください",
    ),
    (
        "{} Git LFS file(s) stay behind, because {} cannot store them",
        "Git LFSのファイル {} 件が残ります。{} が保存できないためです",
    ),
    (
        "use an address without a fragment for a public repository, or one that ends in #private",
        "公開リポジトリには「#」のないURLを、非公開には #private で終わるURLを使ってください",
    ),
    (
        "remove them from the URL and use `gm auth login <provider>`; if the URL was shared or committed, revoke that credential",
        "URLから資格情報を取り除き、アカウント画面でログインしてください。URLを共有またはコミットした場合は、その資格情報を無効にしてください",
    ),
    (
        "use https://, ssh://, host:path, an absolute path, or a supported remote-helper URL",
        "https://、ssh://、host:path、絶対パス、または対応するリモートヘルパーのURLを使ってください",
    ),
    ("transport `{}` is not allowed", "接続方式 `{}` は許可されていません"),
    (
        "{} of {} Git LFS file(s) are missing{}; get them from a remote that has them with `git lfs fetch --all`",
        "Git LFSのファイルが {} / {} 件足りません{}。持っているリモートから `git lfs fetch --all` で取得してください",
    ),
    ("this source does not have that ref", "復元元にその参照はありません"),
    (
        "this source has several refs; choose one with --ref",
        "復元元に複数の参照があります。1つ選んでください",
    ),
    ("{} is not a commit", "{} はコミットではありません"),
    (
        "this operation did not replace any commit",
        "この操作は、コミットを置き換えていません",
    ),
    (
        "the commit is no longer in this clone and has no rescue ref on the remote",
        "そのコミットはこのクローンになく、リモートにも退避用の参照がありません",
    ),
    (
        "the remote has no branches or tags",
        "リモートにブランチもタグもありません",
    ),
    (
        "the work tree has Git LFS pointers; run `git lfs install` and `git lfs checkout` in it",
        "作業ツリーにGit LFSのポインターがあります。フォルダー内で `git lfs install` と `git lfs checkout` を実行してください",
    ),
    (
        "gm no longer supports {}; your repository and keys there were not touched",
        "{} への対応は終了しました。そこにあるリポジトリと鍵には触れていません",
    ),
    (
        "to read old data: {}. `gm config migrate` takes the provider out of the settings",
        "古いデータを読む方法: {}。`gm config migrate` で設定から取り除けます",
    ),
    ("no such commit: {}", "このコミットはありません: {}"),
    (
        "give a short reason that explains the false positive and does not contain the value",
        "誤検知と判断した理由を短く書いてください。検出された値そのものは書かないでください",
    ),
    ("no finding has this fingerprint", "この識別子の検出結果はありません"),
    (
        "run `gm scan` and copy the fingerprint",
        "「機密検査」を実行し、識別子をコピーしてください",
    ),
    (
        "an external secret scanner is required before sending data to a target that is not private",
        "非公開でない送信先へ送る前に、外部の機密検査ツールが必要です",
    ),
    (
        "install gitleaks (`pacman -S gitleaks`) or betterleaks 2 or later",
        "gitleaks(`pacman -S gitleaks`)またはbetterleaks 2以降を導入してください",
    ),
    ("{} did not complete the scan", "{} が検査を完了できませんでした"),
    (
        "nothing was sent; run the scanner by hand to see the problem",
        "何も送信していません。検査ツールを直接実行して原因を確認してください",
    ),
    (
        "{}, so only gm's own rules were applied; install gitleaks for full coverage",
        "GitMulti内蔵の規則だけで検査しました。理由: {}。すべてを検査するにはgitleaksを導入してください",
    ),
    (
        "{} file(s) look compressed or encrypted, but their format is unknown, so only the raw bytes were scanned: {}",
        "圧縮または暗号化されているらしい未知の形式のファイルが {} 件あり、そのままのバイト列だけを検査しました: {}",
    ),
    (
        "{} accepted file(s) could not be checked for secrets: {}",
        "許可済みのファイル {} 件は、機密情報を検査できませんでした: {}",
    ),
    (
        "{} Git LFS file(s) are not on this computer and were not scanned; `git lfs fetch --all` gets them",
        "Git LFSのファイル {} 件がこのコンピューターになく、検査していません。`git lfs fetch --all` で取得できます",
    ),
    (
        "the scanner reported an unknown file",
        "検査ツールが、対象にないファイルを報告しました",
    ),
    (
        "the scanner missed a planted test secret",
        "検査ツールが、試験用の機密情報を見つけられませんでした",
    ),
    (
        "its rules may be replaced or disabled",
        "検査ツールの規則が置き換えられているか、無効になっている可能性があります",
    ),
    (
        "reinstall the scanner, or choose another with `gm config set --global security.scanner`",
        "検査ツールを導入し直すか、`gm config set --global security.scanner` で別のものを選んでください",
    ),
    (
        "{} file(s) could not be checked for secrets; nothing was sent",
        "機密情報を検査できないファイルが {} 件あります。何も送信していません",
    ),
    (
        "look at each file. If it may be sent, run `gm scan allow <fingerprint> --reason <text>`, or name its place with `gm config set uninspectable_paths <pattern>...`. `security.uninspectable` changes the rule for all repositories",
        "各ファイルを確認してください。送信してよい場合は「機密検査」で許可するか、`gm config set uninspectable_paths <パターン>...` で場所を指定します。`security.uninspectable` は全リポジトリの規則を変えます",
    ),
    (
        "cannot read objects for the scan",
        "検査するオブジェクトを読み取れません",
    ),
    ("cannot read the tree {}", "ツリー {} を読み取れません"),
    (
        "the passphrase for the file is too short",
        "ファイルのパスフレーズが短すぎます",
    ),
    (
        "use at least {} characters, for example some random words",
        "{} 文字以上にしてください。無関係な単語をいくつか並べる方法がおすすめです",
    ),
    ("cannot encrypt the file", "ファイルを暗号化できません"),
    (
        "the file cannot be decrypted with this passphrase",
        "このパスフレーズではファイルを復号できません",
    ),
    (
        "the passphrase is wrong; nothing was changed, so try again",
        "パスフレーズが違います。何も変更していないので、もう一度入力してください",
    ),
    (
        "the Git helper reported success, but the remote did not change",
        "Gitヘルパーは成功と報告しましたが、リモートは変わっていません",
    ),
    (
        "only a part of the changes reached the remote",
        "変更の一部だけがリモートに届きました",
    ),
    (
        "run the same command again; it compares first and sends only what is missing",
        "もう一度実行してください。先に比較し、足りない分だけを送信します",
    ),
    (
        "the stored repository is incomplete",
        "保存されたリポジトリが不完全です",
    ),
    (
        "the storage changed while this operation ran; nothing was uploaded",
        "処理中にストレージの内容が変わったため、何もアップロードしませんでした",
    ),
    (
        "another computer uploaded something; fetch, review and retry",
        "別のコンピューターがアップロードしました。取得して確認し、やり直してください",
    ),
    (
        "a bundle needs at least one branch or tag",
        "バンドルには、ブランチまたはタグが1つ以上必要です",
    ),
    (
        "to remove the whole copy, delete its directory with rclone",
        "複製全体を消すには、rcloneでそのフォルダーを削除してください",
    ),
    (
        "the older bundle {} can contain purged history and also has commits that exist nowhere else here, so gm kept it; look at it with `gm restore --from-remote`, then delete it with rclone",
        "古いバンドル {} には消去した履歴が含まれる可能性がありますが、ほかにないコミットもあるため残しました。「復元」で内容を確認してから、rcloneで削除してください",
    ),
    (
        "the storage does not match its format",
        "ストレージの内容が形式に合っていません",
    ),
    (
        "`gm backup list` shows the targets",
        "「バックアップ」タブで確認できます",
    ),
    ("a synchronisation task stopped", "同期処理が止まりました"),
    ("the result could not be recorded: {}", "結果を記録できませんでした: {}"),
    ("tags were not copied: {}", "タグをコピーしませんでした: {}"),
    (
        "the target does not show the expected commits after the push",
        "プッシュ後も、バックアップ先に予定のコミットがありません",
    ),
    (
        "this backup still holds history that was purged from another remote",
        "このバックアップには、別のリモートで消去した履歴が残っています",
    ),
    (
        "clean it with `gm push {} --purge-sensitive <branch>`; a normal synchronisation would keep the old commits there",
        "`gm push {} --purge-sensitive <ブランチ>` で消去してください。通常の同期では古いコミットが残ります",
    ),
    (
        "the contents of {} Git LFS file(s) are not in this backup: {}",
        "Git LFSのファイル {} 件の中身が、このバックアップにありません: {}",
    ),
    (
        "{} ref(s) are gone from the primary; older bundles keep them",
        "プライマリから消えた参照が {} 件あります。古いバンドルには残っています",
    ),
    (
        "older bundles still contain history that was purged elsewhere ({}); `gm push {} --purge-sensitive <branch>` deletes them",
        "別の場所で消去した履歴が、古いバンドルに残っています({})。`gm push {} --purge-sensitive <ブランチ>` で削除できます",
    ),
    (
        "the service did not report a clone URL",
        "サービスがクローン用URLを返しませんでした",
    ),
    ("add the remote by hand", "リモートを手動で追加してください"),
    ("{} moved while it was being saved", "退避中に {} が変わりました"),
    (
        "someone else pushed; fetch, review and retry",
        "ほかの人がプッシュしました。取得して確認し、やり直してください",
    ),
    (
        "the data needs {} pushes, which cannot be atomic",
        "{} 回に分けてプッシュする必要があり、一括での反映はできません",
    ),
    (
        "nothing was pushed; repeat without --atomic, or push fewer refs",
        "何もプッシュしていません。--atomic を外すか、プッシュする参照を減らしてください",
    ),
    (
        "the push to {} reported an error, but the remote has the new commits: {}",
        "{} へのプッシュはエラーを報告しましたが、新しいコミットは届いています: {}",
    ),
    (
        "{} accepted the push but does not show the expected commit for: {}",
        "{} はプッシュを受け付けましたが、予定のコミットが見えません: {}",
    ),
    (
        "the connection failed during the push and the remote could not be read again; run `gm push` once more: it compares first and sends only what is missing",
        "プッシュ中に接続が切れ、リモートも読み直せませんでした。もう一度プッシュしてください。先に比較し、足りない分だけを送信します",
    ),
    (
        "refs on {} changed during this push although they were not part of the plan, so gm did not scan them for it: {}",
        "このプッシュ中に、計画に含まれない {} の参照が変わりました。そのため検査していません: {}",
    ),
    (
        "{} changed on the remote since the plan was made; nothing was pushed",
        "計画の後に、リモートの {} が変わりました。何もプッシュしていません",
    ),
    ("fetch, review and retry", "取得して確認し、やり直してください"),
    (
        "the current commits could not be saved, so nothing was changed",
        "現在のコミットを退避できなかったため、何も変更していません",
    ),
    (
        "fix the cause and retry. If the service refuses extra branches, `--rescue=local` keeps the commits only in this clone",
        "原因を解消してやり直してください。サービスが追加のブランチを拒否する場合、`--rescue=local` でこのクローンだけに退避できます",
    ),
    ("{} is not visible on the remote", "{} がリモートに見つかりません"),
    (
        "the size of the push could not be determined",
        "プッシュのサイズを計算できませんでした",
    ),
    (
        "nothing was pushed. Use another provider for this repository; gm does not rewrite history to fit a limit",
        "何もプッシュしていません。このリポジトリには別のサービスを使ってください。上限に合わせて履歴を書き換えることはしません",
    ),
    (
        "splitting it would leave the branch at an intermediate commit if a later part failed",
        "分割すると、途中で失敗したときにブランチが中間のコミットで止まります",
    ),
    (
        "the data was split into {} pushes to stay under {} bytes each",
        "データを {} 回のプッシュに分けました(1回あたり {} バイト未満)",
    ),
    (
        "this is not a test repository",
        "これはテスト用のリポジトリではありません",
    ),
    (
        "it has {}, which gm did not make for a test",
        "GitMultiのテストが作ったものではない {} があります",
    ),
    (
        "use an empty repository, or `--create <name>`; gm never tests with a repository that holds something",
        "空のリポジトリか `--create <名前>` を使ってください。中身のあるリポジトリではテストしません",
    ),
    (
        "`gm provider setup {}` shows what to do",
        "アカウント画面で必要な操作を確認できます(`gm provider setup {}`)",
    ),
    ("name the test repository", "テスト用リポジトリを指定してください"),
    (
        "pass --repo <url> for an empty repository, or --create <name>",
        "空のリポジトリのURLを --repo で指定するか、--create <名前> を付けてください",
    ),
    (
        "Freenet writes a name and an email address into the identity",
        "Freenetは、名前とメールアドレスをIDに書き込みます",
    ),
    (
        "pass --name and --email. Everyone can read both, and nobody can withdraw them, so use an address that may be public",
        "名前とメールアドレスを入力してください。どちらも誰でも読め、後から取り消せないため、公開してよいアドレスを使ってください",
    ),
    ("run `freenet network`", "`freenet network` を実行してください"),
    (
        "gm cannot create a repository at this address",
        "この場所にはリポジトリを作成できません",
    ),
    (
        "something already exists at this address",
        "この場所にはすでに何かがあります",
    ),
    (
        "the server did not create the repository",
        "サーバーがリポジトリを作成しませんでした",
    ),
    (
        "this needs an account with a normal shell; otherwise create the repository with the server's own tools",
        "通常のシェルを使えるアカウントが必要です。使えない場合は、サーバー側の方法で作成してください",
    ),
    (
        "Git cannot create a repository over HTTPS",
        "GitはHTTPS経由でリポジトリを作成できません",
    ),
    (
        "create it on the server's website first",
        "先にサーバーのウェブサイトで作成してください",
    ),
    ("a token is required", "トークンが必要です"),
    ("gh is not logged in", "ghがログインしていません"),
    (
        "run `gh auth login`",
        "アカウント画面でログインしてください(`gh auth login`)",
    ),
    (
        "check the name; private repositories look missing without permission",
        "名前を確認してください。権限のない非公開リポジトリは、存在しないように見えます",
    ),
    (
        "gh has no active account on github.com",
        "ghに、github.comで使用中のアカウントがありません",
    ),
    (
        "gh reported success, but did not name the new repository",
        "ghは成功と報告しましたが、新しいリポジトリの名前を返しませんでした",
    ),
    (
        "look at `gh repo list` before you try again",
        "やり直す前に `gh repo list` を確認してください",
    ),
    ("the file has no nsec key", "ファイルにnsecの鍵がありません"),
    ("no Hashtree key was found", "Hashtreeの鍵が見つかりません"),
    ("there is no Hashtree key", "Hashtreeの鍵がありません"),
    (
        "run `gm account create iris`",
        "アカウント画面の「新規作成」で作成してください",
    ),
    ("the repository already exists", "リポジトリはすでにあります"),
    (
        "use NAME or NPUB/NAME",
        "「名前」または「NPUB/名前」の形で指定してください",
    ),
    (
        "Keybase creates only private and team repositories",
        "Keybaseで作成できるのは、非公開とチームのリポジトリだけです",
    ),
    ("pass --private", "「非公開」を選んでください"),
    ("cannot extend PATH", "PATHを拡張できません"),
    ("{} could not {}", "{} の処理に失敗しました: {}"),
    (
        "`gm provider setup {}` shows what is missing",
        "アカウント画面で不足している項目を確認できます(`gm provider setup {}`)",
    ),
    (
        "the network, the service or its local node did not answer, which says nothing about your account; `gm provider setup {}` shows more",
        "ネットワーク、サービス、またはローカルノードが応答しませんでした。アカウントの問題とは限りません。アカウント画面で状態を確認してください(`gm provider setup {}`)",
    ),
    ("{} printed an unknown format", "{} の出力形式を認識できません"),
    (
        "compare the installed version with the tested one in `gm provider setup {}`",
        "アカウント画面で、導入した版と動作を確認した版を比べてください(`gm provider setup {}`)",
    ),
    (
        "Git over HTTPS needs your user name",
        "HTTPSでGitを使うには、ユーザー名が必要です",
    ),
    (
        "pass --account <user name>. Token: {}",
        "ユーザー名を入力してください。トークン: {}",
    ),
    (
        "{} does not use a token through gm",
        "{} は、GitMulti経由ではトークンを使いません",
    ),
    ("this needs a valid name for the identity", "IDには正しい名前が必要です"),
    (
        "pass --name <name>; on public networks everyone can read it",
        "名前を入力してください。公開ネットワークでは誰でも読めます",
    ),
    ("cannot read the file", "ファイルを読み取れません"),
    ("this is not {}", "{} ではありません"),
    (
        "use the file that `gm account export` or the official tool wrote",
        "GitMultiの「書き出し」か、公式クライアントが作ったファイルを使ってください",
    ),
    (
        "{} already has an identity on this computer, and holds only one",
        "{} のIDはこのコンピューターにすでにあり、保持できるのは1つだけです",
    ),
    (
        "it was not changed; `{}` saves it",
        "変更していません。`{}` で控えを作れます",
    ),
    (
        "{} can only hold public repositories",
        "{} に置けるのは公開リポジトリだけです",
    ),
    (
        "pass --public if everything in the repository may be published permanently",
        "内容を永久に公開してよい場合だけ「公開」を選んでください",
    ),
    (
        "{} has no repositories of the kind `{}`",
        "{} に `{}` のリポジトリはありません",
    ),
    ("use --private or --public", "「非公開」か「公開」を選んでください"),
    (
        "{} creates a repository from a local one",
        "{} は、ローカルリポジトリからリポジトリを作成します",
    ),
    (
        "run this inside a Git repository that has a commit",
        "コミットのあるGitリポジトリを選んでから実行してください",
    ),
    ("{} has no such repository", "{} にそのリポジトリはありません"),
    ("invalid repository name", "リポジトリ名が正しくありません"),
    (
        "use NAME or OWNER/NAME with letters, digits, '-', '_' and '.'",
        "「名前」または「所有者/名前」の形で、英数字・「-」「_」「.」を使ってください",
    ),
    (
        "not a Nostr public key (npub1...)",
        "Nostrの公開鍵(npub1...)ではありません",
    ),
    (
        "no server for private Nostr repositories is configured; the usual ones are public",
        "非公開のNostrリポジトリに使うサーバーが未設定です。通常のサーバーはすべて公開です",
    ),
    (
        "not an address of a GRASP server",
        "GRASPサーバーのアドレスではありません",
    ),
    (
        "this server does not say that it keeps repositories private (GRASP-08)",
        "このサーバーは、リポジトリを非公開に保つ機能(GRASP-08)を示していません",
    ),
    ("ngit has no active account", "ngitに使用中のアカウントがありません"),
    (
        "run `gm account create nostr --name <public name>` or `gm auth login nostr`",
        "アカウント画面の「新規作成」またはログインから設定してください",
    ),
    ("a question stopped", "問い合わせが止まりました"),
    ("no Nostr relay answered", "応答したNostrリレーがありません"),
    (
        "choose other relays with `git config --global nostr.relay-default-set <wss://...>`",
        "`git config --global nostr.relay-default-set <wss://...>` で別のリレーを選んでください",
    ),
    (
        "gm cannot read the owner and the name of the repository from this address",
        "このURLからリポジトリの所有者と名前を読み取れません",
    ),
    (
        "use nostr://<npub>/<relay>/<name>, as `gm repo info` prints it",
        "`gm repo info` が表示する nostr://<npub>/<リレー>/<名前> の形で指定してください",
    ),
    (
        "the repository has no commit yet",
        "リポジトリにまだコミットがありません",
    ),
    (
        "Nostr recognises a repository by its first commit; make one and try again",
        "Nostrは最初のコミットでリポジトリを識別します。コミットを作ってからやり直してください",
    ),
    (
        "the repository was created, but its server shows it to everybody; nothing was sent there",
        "リポジトリは作成されましたが、サーバーが誰にでも公開しています。何も送信していません",
    ),
    (
        "use another server; the empty repository stays there, because nobody can withdraw an announcement",
        "別のサーバーを使ってください。告知は取り消せないため、空のリポジトリは残ります",
    ),
    (
        "docs/AUTH.md explains how to move it into the credential store without showing it",
        "表示せずに資格情報ストアへ移す方法は docs/AUTH.md にあります",
    ),
    (
        "expected a Radicle repository ID (rad:z...)",
        "RadicleのリポジトリID(rad:z...)が必要です",
    ),
    ("no Radicle identity was found", "RadicleのIDが見つかりません"),
    (
        "run `gm auth login radicle` and enter the passphrase, or add --passphrase-stdin",
        "「鍵のロックを解除」を押して、パスフレーズを入力してください",
    ),
    (
        "run `rad auth`",
        "アカウント画面の「新規作成」で作成してください(`rad auth`)",
    ),
    ("the key is still locked: {}", "鍵はまだロックされています: {}"),
    (
        "check the passphrase, and whether the SSH agent accepts new keys",
        "パスフレーズと、SSHエージェントが新しい鍵を受け付けるかを確認してください",
    ),
    ("no other node answered", "応答したほかのノードはありません"),
    (
        "there is no Radicle identity to unlock",
        "ロックを解除するRadicleのIDがありません",
    ),
    (
        "run `gm account create radicle --name <public name>`",
        "アカウント画面の「新規作成」で作成してください",
    ),
    ("the node needs a Radicle identity", "ノードにはRadicleのIDが必要です"),
    (
        "the node starts only with the passphrase of the key",
        "ノードの起動には、鍵のパスフレーズが必要です",
    ),
    (
        "run `gm provider node radicle start` in a terminal, or add --passphrase-stdin",
        "アカウント画面の「ノード」で「起動」を押し、パスフレーズを入力してください",
    ),
    (
        "check the passphrase; `rad node logs` shows what the node said",
        "パスフレーズを確認してください。ノードの記録は `rad node logs` で見られます",
    ),
    ("the Radicle node still runs", "Radicleのノードがまだ動いています"),
    (
        "another program may start it again, such as a service of the system",
        "システムのサービスなど、別のプログラムが再起動している可能性があります",
    ),
    (
        "a Radicle name has at most 32 bytes and no spaces",
        "Radicleの名前は、空白なしで32バイト以内にしてください",
    ),
    (
        "gm does not create private Radicle repositories",
        "非公開のRadicleリポジトリは作成しません",
    ),
    (
        "run `gm provider node radicle start`",
        "アカウント画面の「ノード」で「起動」を押してください",
    ),
    ("invalid name for a storage", "ストレージの名前が正しくありません"),
    (
        "use letters, digits, '-', '_', '.' and '+', starting with a letter or digit",
        "英数字で始め、英数字・「-」「_」「.」「+」だけを使ってください",
    ),
    (
        "rclone already has a remote with this name",
        "この名前のストレージは、rcloneにすでにあります",
    ),
    (
        "it was not changed; choose another name",
        "変更していません。別の名前を選んでください",
    ),
    (
        "rclone has no remote with this name",
        "この名前のストレージは、rcloneにありません",
    ),
    (
        "`gm storage list` shows the names",
        "「ストレージ」画面で名前を確認してください",
    ),
    (
        "rclone has no such storage type",
        "rcloneに、この種類のストレージはありません",
    ),
    (
        "`gm storage kinds` lists them",
        "「ストレージを追加」で種類を確認できます",
    ),
    ("a field is missing", "必要な項目が入力されていません"),
    (
        "this storage type has no such field",
        "この種類のストレージに、その項目はありません",
    ),
    (
        "this kind of storage has no login with a browser",
        "この種類のストレージは、ブラウザーでのログインに対応していません",
    ),
    (
        "its password or keys are settings; add the storage again under another name if they changed",
        "パスワードやキーは設定に含まれます。変更された場合は、別の名前で追加し直してください",
    ),
    (
        "Google Drive needs a client ID of your own: rclone is retiring the one that all its users shared",
        "Google Driveには自分のクライアントIDが必要です。rcloneは全利用者共有のIDの廃止を告知しています",
    ),
    (
        "make one as {} describes, and enter its ID and secret. gm creates nothing at Google for you",
        "{} の手順で作成し、IDとシークレットを入力してください。GitMultiがGoogle側に何かを作ることはありません",
    ),
    (
        "this remote is encrypted already",
        "このリモートはすでに暗号化されています",
    ),
    (
        "use it as it is, or choose the storage below it",
        "そのまま使うか、その下にあるストレージを選んでください",
    ),
    (
        "invalid directory for the encrypted files",
        "暗号化したファイルの保存先フォルダーが正しくありません",
    ),
    (
        "name a directory of its own, such as gitmulti; for a storage of type local a complete path",
        "gitmulti のような専用のフォルダーを指定してください。種類が local のストレージでは絶対パスが必要です",
    ),
    ("the password is too short", "パスワードが短すぎます"),
    (
        "use at least {} characters, or let gm make one",
        "{} 文字以上にするか、自動生成を使ってください",
    ),
    (
        "the remote {} stands on top of this one",
        "このリモートの上に {} があります",
    ),
    ("remove that one first", "先にそちらを削除してください"),
    ("not logged in to {}", "{} にログインしていません"),
    (
        "create a token ({}), then run `gm auth login {} --token-stdin`",
        "トークンを作成し({})、アカウント画面で入力してください(`gm auth login {} --token-stdin`)",
    ),
    (
        "the service did not name the account",
        "サービスがアカウント名を返しませんでした",
    ),
    ("{} needs OWNER/NAME", "{} では「所有者/名前」の形が必要です"),
    (
        "no such group or user: {}",
        "このグループまたはユーザーはありません: {}",
    ),
    (
        "the repository exists and is private; publish it on the website, or keep it private",
        "リポジトリは非公開ですでにあります。ウェブサイトで公開するか、非公開のまま使ってください",
    ),
    ("no such group: {}", "このグループはありません: {}"),
    (
        "the group {} is {}, so it cannot hold a public repository",
        "グループ {} は {} のため、公開リポジトリを置けません",
    ),
    (
        "an owner can open the group on the website, under Settings > General; or pass --private",
        "所有者がウェブサイトの Settings > General でグループを公開できます。または「非公開」を選んでください",
    ),
    ("use OWNER/NAME", "「所有者/名前」の形で指定してください"),
    ("SmolForge could not {}", "SmolForgeの処理に失敗しました: {}"),
    ("sf did not name the account", "sfがアカウント名を返しませんでした"),
    (
        "SmolForge does not use a token through gm",
        "SmolForgeは、GitMulti経由ではトークンを使いません",
    ),
    (
        "run `gm auth login smolforge` without --token-stdin; it starts `sf auth login`",
        "アカウント画面のログインを使ってください。`sf auth login` が始まります",
    ),
    (
        "the address has to end in `.git`, or `sf` gives Git no credential",
        "URLは `.git` で終わる必要があります。それ以外には `sf` が資格情報を渡しません",
    ),
    ("use {}/{}.git", "{}/{}.git を使ってください"),
    ("choose a visibility", "公開範囲を選んでください"),
    (
        "sf creates repositories only in the own account, which is {}",
        "sfが作成できるのは、自分のアカウント({})のリポジトリだけです",
    ),
    (
        "create it on the website, then use its address",
        "ウェブサイトで作成し、そのURLを使ってください",
    ),
    (
        "sf reported success, but did not name the new repository",
        "sfは成功と報告しましたが、新しいリポジトリの名前を返しませんでした",
    ),
    (
        "look at `sf repo list` before you try again",
        "やり直す前に `sf repo list` を確認してください",
    ),
    (
        "`gm account list rclone` shows the names",
        "「ストレージ」画面で名前を確認してください",
    ),
    (
        "use <rclone remote>/<path>",
        "「ストレージ名/フォルダー」の形で指定してください",
    ),
    (
        "rclone can hold many logins; choose one first",
        "rcloneは複数のログインを持てます。先に1つ選んでください",
    ),
    (
        "run `gm account use {} <remote>`; `gm account list {}` shows the names",
        "`gm account use {} <ストレージ名>` で選びます。名前は `gm account list {}` で確認できます",
    ),
    (
        "rclone cannot end the login of this kind of storage",
        "この種類のストレージは、rcloneからログアウトできません",
    ),
    (
        "withdraw the access of rclone on the website of the service",
        "サービスのウェブサイトで、rcloneのアクセスを取り消してください",
    ),
    ("rclone has no settings yet", "rcloneの設定はまだありません"),
    (
        "a passphrase protects this file",
        "このファイルはパスフレーズで保護されています",
    ),
    (
        "enter the passphrase of the export, or add --passphrase-stdin",
        "書き出したときのパスフレーズを入力してください",
    ),
    (
        "only a crypt remote keeps the data private",
        "データを非公開に保てるのは暗号化リモートだけです",
    ),
    (
        "create a crypt remote on top of this one with `gm storage encrypt`, and use that",
        "「ストレージ」画面でこのリモートの上に暗号化リモートを作り、そちらを使ってください",
    ),
    (
        "this directory already has files",
        "このフォルダーにはすでにファイルがあります",
    ),
    (
        "run `gm storage add <name> <type>` for the storage, then `gm storage encrypt <new name> --on <name>`",
        "「ストレージ」画面でストレージを追加し、その上に暗号化リモートを作ってください",
    ),
    (
        "nobody saved the keys of {} yet; without them the stored data is lost",
        "{} の暗号化鍵の控えがありません。鍵を失うと、保存したデータは復元できません",
    ),
    (
        "run `gm account export rclone --to <file> --confirm-secret-export --passphrase-stdin`, and keep the file on another device",
        "「控えを書き出す」を押し、ファイルを別の機器に保管してください",
    ),
    ("nobody is logged in to {}", "{} はログインしていません"),
    (
        "run `gm storage connect {}`",
        "「ストレージ」画面で {} を開き、「ブラウザーでログイン」を押してください",
    ),
    (
        "{} uses the client ID of rclone, which is being retired",
        "{} は、廃止が告知されているrcloneの共有クライアントIDを使っています",
    ),
    (
        "make one of your own as {} describes, and add the storage with it",
        "{} の手順で自分のIDを作成し、それを使ってストレージを追加してください",
    ),
    (
        "its public document names no server",
        "公開文書にサーバーの記載がありません",
    ),
    ("no such account", "このアカウントはありません"),
    ("not logged in to Tangled", "Tangledにログインしていません"),
    (
        "run `gm auth login tangled --account <handle>`",
        "アカウント画面でハンドルを入力してログインしてください",
    ),
    (
        "Tangled needs your handle or DID",
        "Tangledでは、ハンドルまたはDIDが必要です",
    ),
    (
        "run `gm auth login tangled --account <handle or DID>`; a handle is a domain name such as alice.tngl.sh",
        "アカウント画面でハンドルかDIDを入力してください。ハンドルは alice.tngl.sh のようなドメイン名です",
    ),
    (
        "the new repository has no public record yet",
        "新しいリポジトリの公開記録がまだありません",
    ),
    (
        "wait a minute, then run the command again",
        "1分ほど待って、もう一度実行してください",
    ),
    ("there is no Twigpine identity", "TwigpineのIDがありません"),
    (
        "run `gm account create twigpine`",
        "アカウント画面の「新規作成」で作成してください",
    ),
    (
        "check providers.twigpine.endpoint",
        "providers.twigpine.endpoint の設定を確認してください",
    ),
    ("run `gm auth login twigpine`", "アカウント画面でログインしてください"),
    (
        "pacman -S openssh (or your system's package manager)",
        "pacman -S openssh(または使用中のOSのパッケージ管理)",
    ),
    (
        "the credential store did not keep the backup key",
        "OSの資格情報ストアに、バックアップ用の鍵が保存されませんでした",
    ),
    ("temporary ref was not removed", "一時的な参照を削除できませんでした"),
    ("the content checksum differs", "内容のチェックサムが異なります"),
    (
        "not an address of rclone storage",
        "rcloneのストレージのURLではありません",
    ),
    ("invalid rclone remote name", "rcloneのリモート名が正しくありません"),
    (
        "pacman -S rclone, or https://rclone.org/downloads/",
        "pacman -S rclone、または https://rclone.org/downloads/",
    ),
    ("list its remotes", "ストレージの一覧を取得"),
    (
        "the backup uses manifest version {}",
        "バックアップの目録の形式は {} です",
    ),
    (
        "the backup manifest names an unexpected file",
        "バックアップの目録に想定外のファイルがあります",
    ),
    ("read the backup manifest", "バックアップの目録を読み取り"),
    ("create the directory", "フォルダーを作成"),
    ("list the backup", "バックアップの一覧を取得"),
    ("upload to the storage", "ストレージへアップロード"),
    ("write to the storage", "ストレージへ書き込み"),
    (
        "the uploaded bundle differs from the local one",
        "アップロードしたバンドルが元と異なります",
    ),
    (
        "the uploaded bundle has the wrong size",
        "アップロードしたバンドルのサイズが違います",
    ),
    (
        "deleted {} older bundle(s) with purged history",
        "消去した履歴を含む古いバンドル {} 件を削除しました",
    ),
    ("download the bundle", "バンドルをダウンロード"),
    (
        "the downloaded bundle is damaged",
        "ダウンロードしたバンドルが壊れています",
    ),
    (
        "there are no refs to back up",
        "バックアップするブランチもタグもありません",
    ),
    (
        "it is a directory of this computer",
        "このコンピューターのフォルダーです",
    ),
    (
        "the network may drop data that nobody asks for, so this must not be the only backup",
        "要求されないデータはネットワークから消える可能性があるため、唯一のバックアップにはしないでください",
    ),
    (
        "pacman -S git (or your system's package manager)",
        "pacman -S git(または使用中のOSのパッケージ管理)",
    ),
    (
        "the repository was not added to the list",
        "リポジトリを一覧に追加できませんでした",
    ),
    (
        "a passphrase protects the key, and no SSH agent has it unlocked: unlock it once (for Radicle with `gm auth login radicle`). It then stays unlocked for the command and the window until this computer restarts",
        "鍵がパスフレーズで保護されていて、まだ解除されていません。アカウント画面の「鍵のロックを解除」を一度行うと、再起動するまで `gm` コマンドとこの画面の両方で使えます",
    ),
    (
        "there is no local branch, tag or commit with this name; see `gm branch --all` and `gm tag`",
        "この名前のブランチ・タグ・コミットはローカルにありません。`gm branch --all` と `gm tag` で確認できます",
    ),
    (
        "somebody else may answer in place of the server, such as the login page of this network; nothing was sent. Do not switch the check off",
        "ネットワークのログインページなど、サーバー以外が応答している可能性があります。何も送信していません。証明書の確認は無効にしないでください",
    ),
    (
        "wait for the limit to reset, then retry",
        "制限が解除されるまで待ってから、やり直してください",
    ),
    (
        "the service refuses pushes of this size; see `gm provider info`",
        "サービスがこのサイズのプッシュを拒否しました。上限はアカウント画面で確認できます",
    ),
    (
        "check `gm auth status`; the account may lack access to this repository. A 403 can also come from a protection in front of the server",
        "アカウント画面でログインを確認してください。このリポジトリへの権限がない可能性もあります。403はサーバー手前の保護機能が返す場合もあります",
    ),
    (
        "verify the server's SSH host key and add it to known_hosts yourself",
        "サーバーのSSHホスト鍵を自分で確認し、known_hosts に追加してください",
    ),
    (
        "the remote helper for this URL is not installed; see `gm doctor`",
        "このURL用のGitリモートヘルパーが導入されていません。「診断」で確認できます",
    ),
    (
        "the remote changed; fetch, review and retry",
        "リモートが変わりました。取得して確認し、やり直してください",
    ),
    (
        "the service refused the update; check its branch rules",
        "サービスが更新を拒否しました。ブランチの保護設定を確認してください",
    ),
    (
        "check the URL and your access; private repositories look missing without permission",
        "URLと権限を確認してください。権限のない非公開リポジトリは、存在しないように見えます",
    ),
    (
        "check the connection; the operation is safe to retry",
        "接続を確認してください。この操作は安全にやり直せます",
    ),
    ("the endpoint is not a valid URL", "接続先のURLが正しくありません"),
    (
        "an endpoint cannot contain credentials",
        "接続先のURLに資格情報は含められません",
    ),
    ("an endpoint must use https://", "接続先は https:// にしてください"),
    (
        "the token is missing, expired or revoked; run `gm auth login <provider>`",
        "トークンがないか、期限切れか、無効化されています。アカウント画面でログインし直してください",
    ),
    (
        "the network in front of the service refused the request before the service saw it, which says nothing about your account; try again later or from another network",
        "サービスの手前のネットワークが要求を拒否しました。アカウントの問題とは限りません。時間を置くか、別のネットワークで試してください",
    ),
    (
        "a proxy or the login page of this network stands in between",
        "プロキシか、このネットワークのログインページが間に入っています",
    ),
    (
        "the account or token lacks permission for this operation",
        "アカウントまたはトークンに、この操作の権限がありません",
    ),
    (
        "check the name; private repositories also look missing without permission",
        "名前を確認してください。権限のない非公開リポジトリも、存在しないように見えます",
    ),
    ("the service refused the request", "サービスが要求を拒否しました"),
    (
        "the request is larger than the service accepts",
        "サービスが受け付けるサイズを超えています",
    ),
    (
        "the API moved; check the configured endpoint",
        "APIの場所が変わりました。設定した接続先を確認してください",
    ),
    (
        "unexpected answer from the service",
        "サービスから想定外の応答がありました",
    ),
    (
        "the process ended before this operation finished; compare `changes` with the remote",
        "操作の完了前にプログラムが終了しました。変更内容をリモートと比べてください",
    ),
    (
        "install git-lfs (`pacman -S git-lfs`, or https://git-lfs.com)",
        "git-lfsを導入してください(`pacman -S git-lfs`、または https://git-lfs.com)",
    ),
    (
        "the Git LFS files could not be uploaded: {}",
        "Git LFSのファイルをアップロードできませんでした: {}",
    ),
    (
        "the record of purged commits is missing or damaged; using its copy",
        "消去済みコミットの記録がないか壊れているため、控えを使っています",
    ),
    ("not available in this situation", "この状況では利用できません"),
    (
        "nobody can withdraw what was sent there",
        "送信した内容は誰にも取り消せません",
    ),
    ("it is experimental", "実験的なサービスです"),
    ("it is turned off", "無効になっています"),
    (
        "the commits are only on this computer",
        "コミットはこのコンピューターにしかありません",
    ),
    (
        "nobody else has said yet that they have the commits",
        "コミットを受け取ったと報告した相手は、まだいません",
    ),
    (
        "it is not known whether anybody else got the commits",
        "ほかにコミットを受け取った相手がいるかは不明です",
    ),
    ("{} does not exist on the remote", "{} はリモートにありません"),
    ("(the remote could not be read)", "(リモートを読み取れませんでした)"),
    (
        "a remote URL cannot be empty or start with '-'",
        "リモートURLを空にしたり、「-」で始めたりすることはできません",
    ),
    (
        "a remote URL cannot contain control characters or outer spaces",
        "リモートURLの前後に空白を入れたり、制御文字を含めたりすることはできません",
    ),
    (
        "the URL contains the key that opens the repository, or asks for one",
        "URLに、リポジトリを開く鍵またはその要求が含まれています",
    ),
    ("the URL contains credentials", "URLに資格情報が含まれています"),
    (
        "the URL has an invalid host or user name",
        "URLのホスト名またはユーザー名が正しくありません",
    ),
    (
        "the URL has an invalid host or path",
        "URLのホスト名またはパスが正しくありません",
    ),
    ("not a recognised remote URL", "リモートURLとして認識できません"),
    (
        "this transport can run arbitrary commands and is always refused",
        "この接続方式は任意のコマンドを実行できるため、常に拒否します",
    ),
    (
        "this transport is not encrypted; use https:// or ssh://",
        "この接続方式は暗号化されません。https:// か ssh:// を使ってください",
    ),
    (
        "if you trust the installed git-remote-{} helper, allow it with `gm config set --global security.allowed_schemes {}`",
        "導入済みの git-remote-{} を信頼する場合は、`gm config set --global security.allowed_schemes {}` で許可してください",
    ),
    (
        "{} no longer points to the saved commit",
        "{} は退避したコミットを指していません",
    ),
    (
        "this branch contains the sensitive history that was purged; gm refuses to push it",
        "このブランチには消去した機密情報の履歴が含まれます。プッシュは拒否されます",
    ),
    ("gm rules only", "GitMulti内蔵の規則のみ"),
    ("{} is not installed", "{} が導入されていません"),
    (
        "{} does not tell its version ({}) and has no command `dir`",
        "{} の版を確認できず({})、`dir` コマンドもありません",
    ),
    ("{} {} is older than {}.{}", "{} {} は {}.{} より古い版です"),
    ("no report was written", "報告書が作られませんでした"),
    ("the report is not valid JSON", "報告書の形式が正しくありません"),
    ("the report is marked incomplete", "報告書が未完了になっています"),
    ("the report has an unknown format", "報告書の形式を認識できません"),
    ("a finding has an unknown format", "検出結果の形式を認識できません"),
    (
        "the settings switch the external secret scanner off",
        "設定で外部の機密検査ツールが無効になっています",
    ),
    (
        "no external secret scanner can be used ({})",
        "利用できる外部の機密検査ツールがありません({})",
    ),
    (
        "Git LFS files could not be fetched from {}: {}",
        "Git LFSのファイルを {} から取得できませんでした: {}",
    ),
    (
        "the push reported an error, but the remote has the new commits: {}",
        "プッシュはエラーを報告しましたが、新しいコミットは届いています: {}",
    ),
    (
        "the result could not be read back: {}",
        "結果を読み戻せませんでした: {}",
    ),
    (
        "deleted {} Git LFS file(s) that nothing uses any more",
        "使われなくなったGit LFSのファイル {} 件を削除しました",
    ),
    (
        "an older bundle has commits that are missing here, so gm cannot tell which Git LFS files it needs and kept all of them; files of the purged history can be among them. Fetch it with `gm restore --from-remote`, or delete `lfs/` files with rclone",
        "古いバンドルにここにないコミットがあり、必要なGit LFSのファイルを判断できないため、すべて残しました。消去した履歴のファイルが含まれる可能性があります。`gm restore --from-remote` で取得するか、rcloneで `lfs/` のファイルを削除してください",
    ),
    (
        "the primary remote has nothing to synchronise",
        "プライマリに、同期するブランチもタグもありません",
    ),
    (
        "not synchronised after a push, because the target is set to manual; run `gm sync {}` when the copy should be updated",
        "プッシュ後の同期が無効のため、更新していません。必要なときに「同期」を押してください(`gm sync {}`)",
    ),
    (
        "the last synchronisation was {} second(s) ago and providers.{}.min_sync_interval_secs is {}; run `gm sync {}` to do it now",
        "前回の同期から {} 秒しか経っていません(providers.{}.min_sync_interval_secs = {})。すぐに行うには「同期」を押してください(`gm sync {}`)",
    ),
    (
        "the target is set to copy only the pointers",
        "ポインターだけを複製する設定です",
    ),
    (
        "start the program that passes them on, then run `gm sync --retry-failed`",
        "コミットを配布するプログラムを起動してから、「失敗分を再試行」を押してください",
    ),
    (
        "the commits are saved, but it is not known that anybody else got them",
        "コミットは保存しましたが、ほかに届いたかは確認できていません",
    ),
    (
        "`gm sync --status` asks again; `gm sync --retry-failed` announces them again",
        "「外部の複製を確認」でもう一度確認できます。「失敗分を再試行」で通知し直せます",
    ),
    (
        "this is the primary repository itself, not a backup",
        "これはプライマリ自身で、バックアップ先にはできません",
    ),
    (
        "the result on {} could not be read back: {}",
        "{} の結果を読み戻せませんでした: {}",
    ),
    (
        "{} ({} bytes) is larger than the limit of {} bytes per object",
        "{} ({} バイト)が、1オブジェクトの上限 {} バイトを超えています",
    ),
    (
        "the repository is larger than the limit of {} bytes",
        "リポジトリが上限の {} バイトを超えています",
    ),
    (
        "{} needs a forced update that is too large for one push",
        "{} の置き換えは、1回のプッシュには大きすぎます",
    ),
    (
        "{} is too large for one push and is not a branch",
        "{} は1回のプッシュには大きすぎ、ブランチではないため分割できません",
    ),
    (
        "one commit in {} adds more than {} bytes",
        "{} に、{} バイトを超えるコミットがあります",
    ),
    ("has a format that gm cannot open", "GitMultiで開けない形式です"),
    (
        "is damaged or not what it seems to be",
        "壊れているか、拡張子と内容が異なります",
    ),
    (
        "expands to more than security.max_unpacked_bytes",
        "展開後のサイズが security.max_unpacked_bytes を超えます",
    ),
    (
        "is nested deeper than security.max_archive_depth",
        "入れ子の深さが security.max_archive_depth を超えます",
    ),
    (
        "contains more than security.max_unpacked_files files",
        "ファイル数が security.max_unpacked_files を超えます",
    ),
    (
        "takes longer to open than security.max_unpack_secs",
        "展開時間が security.max_unpack_secs を超えます",
    ),
    ("is not on this computer", "このコンピューターにありません"),
    (
        "cargo install freenet-git (its releases have no finished programs)",
        "cargo install freenet-git(配布版に実行ファイルがないため)",
    ),
    ("installed together with freenet-git", "freenet-gitと一緒に導入されます"),
    (
        "the official program from https://freenet.org/quickstart",
        "https://freenet.org/quickstart の公式プログラム",
    ),
    (
        "nodes drop data that nobody requests, so a repository can disappear",
        "要求されないデータはノードから削除され、リポジトリが消える可能性があります",
    ),
    ("read the identity", "IDを読み取り"),
    (
        "run `gm account create freenet --name <public name> --email <public address>`, or `gm account import freenet --from <file>` for an existing one. Everyone can read the name and the email address, and nobody can withdraw them",
        "下の「新規作成」を使うか、既存のものがあれば「取り込み」を使ってください。名前とメールアドレスは誰でも読め、後から取り消せません",
    ),
    ("an identity of freenet-git", "freenet-gitのID"),
    ("create the identity", "IDを作成"),
    ("import the identity", "IDを取り込み"),
    ("export the identity", "IDを書き出し"),
    ("create the repository", "リポジトリを作成"),
    (
        "the node on this computer answers, and a second node could get the data from it through the network. Only a restore while this node is stopped, for example on another computer, shows that others have a copy",
        "このコンピューターのノードは応答し、別のノードがネットワーク経由でデータを取得できました。ほかに複製があるかは、このノードを止めた状態で復元しないと確認できません",
    ),
    ("unknown; the server decides", "不明(サーバーによって異なります)"),
    (
        "the website names 3 private repositories and 10 GiB for the free plan",
        "ウェブサイトによると、無料プランは非公開リポジトリ3個と10 GiBまで",
    ),
    (
        "pacman -S github-cli, or https://cli.github.com",
        "pacman -S github-cli、または https://cli.github.com",
    ),
    (
        "GitHub blocks files above 100 MiB and pushes above 2 GiB; larger files need Git LFS",
        "100 MiBを超えるファイルと2 GiBを超えるプッシュは拒否されます。大きなファイルにはGit LFSが必要です",
    ),
    ("read its login state", "ログイン状態を読み取り"),
    ("state {}, git protocol {}", "状態 {}、Gitの接続方式 {}"),
    ("gh removed the login of {}.", "ghが {} のログインを削除しました。"),
    ("read the repository", "リポジトリを読み取り"),
    (
        "the official programs from https://github.com/mmalmi/hashtree/releases (both are in the archive), or cargo install hashtree-cli git-remote-htree",
        "https://github.com/mmalmi/hashtree/releases の公式プログラム(2つとも含まれます)、または cargo install hashtree-cli git-remote-htree",
    ),
    ("installed together with htree", "htreeと一緒に導入されます"),
    (
        "depends on the Blossom servers that store the data",
        "データを保存するBlossomサーバーによって異なります",
    ),
    ("read the identities", "IDの一覧を読み取り"),
    (
        "run `gm account create iris`, or `gm account import iris --from <file with an nsec key> --name <short name>` for an existing one",
        "下の「新規作成」を使うか、既存のnsec鍵があれば「取り込み」を使ってください",
    ),
    ("a file with an nsec key", "nsec鍵のファイル"),
    (
        "{} was added; `htree user {}` makes it the default",
        "{} を追加しました。`htree user {}` で標準に設定できます",
    ),
    (
        "a program on this computer answers at {}, where Hashtree looks first; stop it for this check",
        "このコンピューターのプログラムが {} で応答しています。Hashtreeが最初に参照する場所のため、確認の間は停止してください",
    ),
    ("list the repositories", "リポジトリの一覧を取得"),
    ("list repositories", "リポジトリの一覧を取得"),
    (
        "the official packages from https://keybase.io/download",
        "https://keybase.io/download の公式パッケージ",
    ),
    ("installed together with keybase", "keybaseと一緒に導入されます"),
    (
        "the announcement from 2017 names 100 GB in total; the current value was not confirmed",
        "2017年の告知では合計100 GBまで(現在の値は未確認)",
    ),
    ("not logged in; `gm auth login keybase`", "ログインしていません"),
    (
        "Keybase ended the session on this computer.",
        "このコンピューターのKeybaseからログアウトしました。",
    ),
    ("read the login state", "ログイン状態を読み取り"),
    (
        "run `gm auth login keybase` for an existing account, or `gm account create keybase` for a new one",
        "既存のアカウントは「ログイン」、新しいアカウントは「新規作成」から設定してください",
    ),
    (
        "gm cannot switch off the cache of Keybase on this system",
        "このOSではKeybaseのキャッシュを無効にできません",
    ),
    ("no fixed limit is documented", "決まった上限の記載はありません"),
    ("must be running", "起動している必要があります"),
    ("there is no identity yet", "IDはまだありません"),
    (
        "identities exist, but none is active",
        "IDはありますが、どれも使用中ではありません",
    ),
    (
        "the official programs from https://ngit.dev/install, or cargo install ngit",
        "https://ngit.dev/install の公式プログラム、または cargo install ngit",
    ),
    ("installed together with ngit", "ngitと一緒に導入されます"),
    (
        "depends on the GRASP servers that store the repository",
        "リポジトリを保存するGRASPサーバーによって異なります",
    ),
    (
        "set servers that support GRASP-08 with `git config --global nostr.grasp-default-set <https://...>`, or use --public",
        "GRASP-08に対応したサーバーを `git config --global nostr.grasp-default-set <https://...>` で設定するか、「公開」を選んでください",
    ),
    ("export the account", "アカウントを書き出し"),
    ("no answer in time", "時間内に応答がありません"),
    (
        "ngit no longer uses this account by itself. Its key is still stored.",
        "ngitはこのアカウントを自動では使わなくなりました。鍵は残っています。",
    ),
    ("read the accounts", "アカウントの一覧を読み取り"),
    (
        "run `gm account create nostr --name <public name>`, or `gm account import nostr --from <file with an nsec key>` for an existing one. `gm auth login nostr` starts the login of ngit, which can also use a remote signer",
        "下の「新規作成」を使うか、既存のnsec鍵があれば「取り込み」を使ってください。ngitのログインでは、外部の署名アプリも使えます",
    ),
    ("create the account", "アカウントを作成"),
    ("import the account", "アカウントを取り込み"),
    (
        "pacman -S radicle, or the official programs from https://radicle.dev/download",
        "pacman -S radicle、または https://radicle.dev/download の公式プログラム",
    ),
    ("installed together with rad", "radと一緒に導入されます"),
    (
        "depends on the nodes that seed the repository",
        "リポジトリを配布するノードによって異なります",
    ),
    (
        "a repository that is not on this computer yet needs a running node (`gm provider node radicle start`)",
        "このコンピューターにないリポジトリには、起動中のノードが必要です",
    ),
    (
        "starts `rad auth`, which unlocks the key or creates the first identity. The key stays open in the SSH agent that the command and the window share",
        "鍵のロックを解除するか、最初のIDを作成します。解除した鍵は、`gm` コマンドとこの画面が共有するSSHエージェントに残ります",
    ),
    ("find its directory", "フォルダーの場所を確認"),
    ("no SSH agent runs", "SSHエージェントが起動していません"),
    ("the SSH agent does not have it", "SSHエージェントに登録されていません"),
    ("unlock the key", "鍵のロックを解除"),
    ("ask who has it", "複製を持つノードを確認"),
    ("connect to another node", "ほかのノードに接続"),
    (
        "get the repository from another node",
        "ほかのノードからリポジトリを取得",
    ),
    ("read the state of its node", "ノードの状態を読み取り"),
    ("start its node", "ノードを起動"),
    ("stop its node", "ノードを停止"),
    (
        "run `gm account create radicle --name <public name>`, or for an existing key `gm account import radicle --from <key file> --name <public name>`. The file `<key file>.pub` must stand next to it",
        "下の「新規作成」を使うか、既存の鍵があれば「取り込み」を使ってください。取り込みには、鍵と同じ場所に `.pub` ファイルも必要です",
    ),
    ("a private SSH key as Radicle keeps it", "Radicle形式のSSH秘密鍵"),
    ("the public part of an Ed25519 key", "Ed25519鍵の公開部分"),
    ("write its settings", "設定を書き込み"),
    ("follow the repository", "リポジトリをフォロー"),
    (
        "get the repository from the network",
        "ネットワークからリポジトリを取得",
    ),
    (
        "the Radicle node is stopped; `gm provider node radicle start` lets others fetch the commits",
        "Radicleのノードが停止中です。アカウント画面で起動すると、ほかのノードがコミットを取得できます",
    ),
    (
        "read whether the node offers the repository",
        "ノードがリポジトリを配布しているか確認",
    ),
    ("offer the repository to other nodes", "リポジトリをほかのノードへ配布"),
    ("announce the commits", "コミットを通知"),
    (
        "announced, but {} other node(s) still have an older state",
        "通知しましたが、ほかのノード {} 台はまだ古い状態です",
    ),
    ("the Radicle node is stopped", "Radicleのノードが停止中です"),
    (
        "no other node reports the present state",
        "最新の状態を報告したほかのノードはありません",
    ),
    ("list its connections", "接続の一覧を取得"),
    (
        "none of the nodes that have it is connected at the moment",
        "複製を持つノードは、いま接続されていません",
    ),
    ("list its storage types", "ストレージの種類を取得"),
    ("read its settings", "設定を読み取り"),
    (
        "a password of its own protects rclone.conf; set RCLONE_PASSWORD_COMMAND or RCLONE_CONFIG_PASS for gm, as https://rclone.org/docs/#configuration-encryption describes",
        "rclone.conf がrclone自身のパスワードで保護されています。https://rclone.org/docs/#configuration-encryption の説明に従い、RCLONE_PASSWORD_COMMAND か RCLONE_CONFIG_PASS を設定してください",
    ),
    (
        "another login of rclone waits for the browser; finish or close it, then try again",
        "rcloneの別のログインが、ブラウザーの操作を待っています。完了するか中止してから、やり直してください",
    ),
    (
        "the service refused the client ID; check it, or make one of your own as https://rclone.org/drive/#making-your-own-client-id describes",
        "サービスがクライアントIDを拒否しました。入力を確認するか、https://rclone.org/drive/#making-your-own-client-id の手順で作成してください",
    ),
    (
        "the login has ended or was withdrawn; log in again with `gm storage connect <name>`",
        "ログインの期限が切れたか、取り消されました。「ストレージ」画面の「ブラウザーでログイン」でログインし直してください",
    ),
    (
        "the login was not finished; nothing was saved",
        "ログインが完了しませんでした。何も保存していません",
    ),
    (
        "the storage is full, or its plan allows no more",
        "ストレージの空きがないか、プランの上限に達しています",
    ),
    (
        "the storage refused the login; check the user name, the password or the keys",
        "ストレージがログインを拒否しました。ユーザー名、パスワード、キーを確認してください",
    ),
    (
        "the message of rclone says what is wrong; `rclone config` can also change every setting",
        "rcloneの出力で原因を確認してください。`rclone config` ですべての設定を変更できます",
    ),
    ("start its interface for programs", "プログラム用の接続口を起動"),
    ("finish the login", "ログインを完了"),
    ("read the storage", "ストレージを読み取り"),
    (
        "no limit is published in the API; check the project settings",
        "APIに上限の記載はありません。プロジェクトの設定を確認してください",
    ),
    (
        "the Free plan includes 5 GiB in total and 60 pushes per minute, according to the documentation",
        "文書によると、無料プランは合計5 GiB、1分あたり60プッシュまで",
    ),
    (
        "the documentation states 100 MB per push, 100 MiB per object, 5 GB per repository, 300 pushes per hour and 100 new repositories per day",
        "文書によると、1プッシュ100 MB、1オブジェクト100 MiB、1リポジトリ5 GB、1時間300プッシュ、1日100リポジトリの作成まで",
    ),
    ("no limit is published", "上限の記載はありません"),
    (
        "the documentation states 500 MiB per push",
        "文書によると、1プッシュ500 MiBまで",
    ),
    (
        "run `gm auth login smolforge`, or `sf auth login`",
        "アカウント画面でログインしてください",
    ),
    (
        "the account lacks permission for this",
        "アカウントにこの操作の権限がありません",
    ),
    (
        "see `gm repo list --provider smolforge`",
        "アカウント画面の「一覧を取得」で確認できます",
    ),
    ("wait, then retry", "しばらく待ってから、やり直してください"),
    ("`sf help` describes the commands", "`sf help` でコマンドを確認できます"),
    (
        "sf ended its session. gm also removed the token that an older version had stored; revoke it on the website.",
        "sfからログアウトしました。以前の版が保存したトークンも削除しました。ウェブサイトで無効化してください。",
    ),
    (
        "sf ended its session and revoked its Git credentials.",
        "sfからログアウトし、Git用の資格情報を無効化しました。",
    ),
    (
        "starts `rclone config`. `gm storage add` and `gm storage encrypt` do the same step by step, and so does the window",
        "`rclone config` を起動します。「ストレージ」画面では、同じ設定を順に案内します",
    ),
    (
        "starts `rclone config`, or `rclone config reconnect` for the remote that `gm account use` chose. `gm storage connect` needs only a browser",
        "「ストレージ」画面の「ブラウザーでログイン」から行えます",
    ),
    (
        "copies rclone.conf, without which nobody can read a crypt remote. With a passphrase the file is encrypted in the format of age",
        "rclone.conf を複製します。これがないと、暗号化リモートは誰にも読めません。パスフレーズを付けると、ファイルをage形式で暗号化します",
    ),
    (
        "adds the remotes that this computer does not have, and changes no other",
        "このコンピューターにないストレージだけを追加し、既存の設定は変更しません",
    ),
    (
        "depends on the storage behind the rclone remote",
        "保存先のストレージによって異なります",
    ),
    (
        "Back up rclone.conf separately with `gm account export rclone --to <file> --confirm-secret-export --passphrase-stdin`: its passwords are the only way to read the data.",
        "rclone.conf の控えを別の場所に保管してください(「ストレージ」画面の「控えを書き出す」)。中のパスワードがないとデータを読めません。",
    ),
    (
        "Google Drive needs a client ID of your own, because rclone retires the one that all its users share. See https://rclone.org/drive/#making-your-own-client-id",
        "Google Driveには自分のクライアントIDが必要です。rcloneは全利用者共有のIDの廃止を告知しています。詳細: https://rclone.org/drive/#making-your-own-client-id",
    ),
    (
        "the plan's storage limit applies; check it on the website",
        "契約プランの容量が上限です。ウェブサイトで確認してください",
    ),
    ("find its settings", "設定の場所を確認"),
    ("end the login", "ログアウト"),
    (
        "rclone ended the login of {}. Its settings and the passwords of crypt remotes are still there; `gm auth login {}` connects it again.",
        "{} からログアウトしました。設定と暗号化パスワードは残っています。「ストレージ」画面の「ブラウザーでログイン」で再接続できます(`gm auth login {}`)。",
    ),
    (
        "run `gm storage add <name> <type>` for the storage, and then `gm storage encrypt <new name> --on <name>`. For settings from another computer: `gm account import rclone --from <file>`",
        "「ストレージ」画面でストレージを追加し、その上に暗号化リモートを作ってください。別のコンピューターの設定は「控えから取り込む」で追加できます",
    ),
    ("an rclone.conf", "rclone.conf"),
    (
        "added: {}. Not changed, because the name exists already: {}",
        "追加: {}。同じ名前があるため変更していないもの: {}",
    ),
    ("look for repositories", "リポジトリを検索"),
    (
        "the official program from https://cli.tangled.org/install",
        "https://cli.tangled.org/install の公式プログラム",
    ),
    (
        "depends on the knot that hosts the repository",
        "リポジトリを置くサーバー(knot)によって異なります",
    ),
    (
        "not logged in; `gm auth login tangled --account <handle>`",
        "ログインしていません",
    ),
    (
        "the session has ended; `gm auth login tangled --account <handle>`",
        "ログインの有効期限が切れました",
    ),
    (
        "run `gm auth login tangled --account <handle or DID>`, for example --account alice.tngl.sh",
        "alice.tngl.sh のようなハンドルか、DIDを入力してログインしてください",
    ),
    (
        "tangled removed the login of its current account.",
        "使用中のアカウントからログアウトしました。",
    ),
    ("installed together with twigpine", "twigpineと一緒に導入されます"),
    ("depends on the node", "ノードによって異なります"),
    ("register at the node", "ノードに登録"),
    (
        "run `gm account create twigpine`, or `gm account import twigpine --from <file>` for an existing one, and then `gm auth login twigpine`, which registers it at the node",
        "下の「新規作成」か「取り込み」を使い、その後にログインしてください。ログインでノードに登録されます",
    ),
    ("an identity backup of twigpine", "twigpineのIDの控え"),
    ("key copy: {}", "鍵の控え: {}"),
    ("storage login: {}", "ストレージのログイン: {}"),
    ("client ID: {}", "クライアントID: {}"),
    ("crypt remote: {}", "暗号化リモート: {}"),
];

#[cfg(test)]
mod tests {
    use super::*;
    use gm_core::provider::Capability;

    #[test]
    fn every_remark_of_a_provider_has_a_japanese_text() {
        let mut missing = std::collections::BTreeSet::new();
        for p in &gm_providers::registry().0 {
            let d = p.descriptor();
            let mut all: Vec<String> = d.notes.iter().map(|n| (*n).to_owned()).collect();
            all.extend(Capability::ALL.iter().map(|c| d.feature(*c).note.to_owned()));
            all.extend(d.token.map(|t| t.help.to_owned()));
            all.extend(gm_core::accounts::remarks(d));
            missing.extend(all.into_iter().filter(|t| !t.is_empty() && translate(t).is_none()));
        }
        assert!(missing.is_empty(), "{missing:#?}");
    }

    #[test]
    fn changing_parts_are_kept_and_translated_too() {
        assert_eq!(
            translate("version 1.2; gm was tested with 1.4").unwrap(),
            "バージョン 1.2(動作を確認した版は 1.4)"
        );
        assert_eq!(
            translate("account: not logged in").unwrap(),
            "アカウント: ログインしていません"
        );
        assert_eq!(translate("version "), None);
        assert_eq!(translate("something new"), None);
    }

    #[test]
    fn several_explanations_are_translated_one_by_one() {
        assert_eq!(
            sentence("the login was not finished; nothing was saved; version 3"),
            "ログインが完了しませんでした。何も保存していません。バージョン 3"
        );
        assert_eq!(
            sentence("something new; not logged in"),
            "something new。ログインしていません"
        );
    }

    #[test]
    fn no_text_stands_twice() {
        let mut seen = std::collections::BTreeSet::new();
        let twice: Vec<_> = TEXTS.iter().filter(|(en, _)| !seen.insert(*en)).collect();
        assert!(twice.is_empty(), "{twice:#?}");
    }

    /// The strings in the parentheses after `at`, with `{}` for every part that changes.
    fn strings(source: &str) -> Vec<String> {
        let (mut all, mut depth, mut chars) = (vec![], 0, source.chars().peekable());
        while let Some(c) = chars.next() {
            match c {
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
                '"' => {
                    let mut text = String::new();
                    while let Some(c) = chars.next() {
                        match c {
                            '"' => break,
                            '\\' => match chars.next() {
                                // The line goes on below, without its indentation.
                                Some('\n') => while chars.next_if(|c| c.is_whitespace()).is_some() {},
                                Some('n') => text.push('\n'),
                                Some(c) => text.push(c),
                                None => break,
                            },
                            '{' if chars.next_if_eq(&'{').is_some() => text.push('{'),
                            '}' if chars.next_if_eq(&'}').is_some() => text.push('}'),
                            '{' => {
                                while chars.next().is_some_and(|c| c != '}') {}
                                text.push_str("{}");
                            }
                            c => text.push(c),
                        }
                    }
                    all.push(text);
                }
                _ => {}
            }
        }
        all
    }

    /// Errors, what helps against them, and the steps of an account are what the window shows of the
    /// core. So a new one needs a Japanese text, or people see two languages at once.
    #[test]
    fn errors_and_steps_have_a_japanese_text() {
        // The names of steps are translated in `words.rs`, and commands stay as they are.
        const NAMES: &[&str] = &["crypt remote", "key copy", "storage login", "client ID"];
        // Only the command does this.
        const COMMAND_ONLY: &[&str] = &["archive.rs", "verify.rs", "retired.rs"];
        let mut missing = std::collections::BTreeSet::new();
        for dir in ["../gm-core/src", "../gm-providers/src"] {
            for file in std::fs::read_dir(dir).unwrap() {
                let path = file.unwrap().path();
                let name = path.file_name().unwrap().to_string_lossy().into_owned();
                if COMMAND_ONLY.contains(&name.as_str()) {
                    continue;
                }
                let source = std::fs::read_to_string(&path).unwrap();
                let source = source.split("#[cfg(test)]").next().unwrap();
                for start in ["GmError::new(", ".hint(", "Step::ok(", "Step::note(", "Step::todo("] {
                    for (at, _) in source.match_indices(start) {
                        for text in strings(&source[at + start.len() - 1..]) {
                            let sentence = text.contains(' ') && text.chars().any(|c| c.is_lowercase());
                            let whole = TEXTS.iter().any(|(en, _)| *en == text);
                            let known = whole || text.split("; ").all(|t| TEXTS.iter().any(|(en, _)| *en == t));
                            if sentence && !known && !NAMES.contains(&text.as_str()) {
                                missing.insert(format!("{name}: {text}"));
                            }
                        }
                    }
                }
            }
        }
        assert!(missing.is_empty(), "{missing:#?}");
    }

    #[test]
    fn both_sides_have_the_same_parts() {
        for (en, ja) in TEXTS {
            assert_eq!(en.matches("{}").count(), ja.matches("{}").count(), "{en}");
        }
    }
}
