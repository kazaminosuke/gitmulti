//! Japanese for what the core and the providers explain in English. The English text is the key,
//! so the core needs to know nothing about languages. `{}` stands for a part that changes.
//! A text that is not here is shown in English, which is better than a wrong or missing one.

/// The Japanese text, or nothing if there is none.
pub fn translate(text: &str) -> Option<String> {
    if let Some((_, ja)) = TEXTS.iter().find(|(en, _)| *en == text) {
        return Some((*ja).into());
    }
    TEXTS.iter().filter(|(en, _)| en.contains("{}")).find_map(|(en, ja)| {
        let parts = captures(en, text)?;
        let mut out = String::new();
        let mut pieces = ja.split("{}");
        out.push_str(pieces.next().unwrap_or_default());
        for (piece, part) in pieces.zip(parts) {
            out.push_str(&translate(part).unwrap_or_else(|| part.into()));
            out.push_str(piece);
        }
        Some(out)
    })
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
    fn both_sides_have_the_same_parts() {
        for (en, ja) in TEXTS {
            assert_eq!(en.matches("{}").count(), ja.matches("{}").count(), "{en}");
        }
    }
}
