# 認証とIdentityのバックアップ

## 認証情報を持つのは誰か

| 種類 | 保存する場所 | ログアウト |
| --- | --- | --- |
| GitGudなど、トークンを使うサービス | OSの資格情報ストア(GitMultiが保存) | `gmulti auth logout <provider>` |
| GitHub、SmolForge、Tangled、Keybase、ngit | それぞれの公式ツール(`gh`、`sf` など) | `gmulti auth logout <provider>`(公式ツールのログアウトを実行) |
| rclone | rclone.conf | `gmulti account use rclone <remote>` の後に `gmulti auth logout rclone`。対応するストレージだけ |
| Radicle、Hashtree、Freenet、Twigpine | それぞれの公式ツール | ない。鍵そのものがアカウントのため |
| SSH鍵、Gitのcredential helper | これまでどおり | GitMultiは関与しない |

GitMultiが、頼まれていないのにほかのツールの認証情報を変更・削除することはありません。既存のIdentityがある場合、
作成とインポートは上書きせずに停止します。

## ログイン

```sh
gmulti auth login github                      # gh の画面に進む
gmulti auth login smolforge                   # sf の画面に進む。sf でログイン済みなら不要
gmulti auth login tangled --account <ハンドル名>   # tangled はハンドル名を尋ねない
gmulti auth login gitgud --token-stdin        # トークンを標準入力から読む
gmulti auth status                            # 有効なプロバイダーの状態
```

ログインとプロバイダーの有効化は別の操作です。ログインしても `gmulti provider enable` するまで何も送られず、有効に
してもログインしたことにはなりません。`gmulti provider setup <ID> --online` は、有効か、ツールがあるか、ログイン済みかを
分けて表示します。JSONでは `enabled`、`installed`、`authenticated`、`reachable` です。確かめられなかった項目は `null` に
なります。サービスに接続できないときは `connection` の問題として表示し、ログインの失敗とは扱いません。

トークンはコマンドラインの引数では受け取りません。履歴やプロセス一覧に残るためです。パスワード管理ツールの出力を
渡すか、端末で `gmulti auth login gitgud` を実行して入力します。保存する前にサービスへ問い合わせ、無効なトークンなら保存済みのものを
置き換えません。

自動処理では、`GM_GITGUD_TOKEN` のような環境変数を使えます。変数名は [PROVIDERS.md](PROVIDERS.md) にあります。

Gitへは、対象のホストに限って応答するcredential helper経由でトークンを渡します。

GUIでは「アカウント」画面から同じ操作ができます。トークンとパスフレーズは伏せ字で入力し、処理が始まると画面から消えます。

### Radicleの鍵のロック

パスフレーズ付きの鍵は、SSHエージェントに読み込むまで署名に使えません。`gmulti provider setup radicle` の `key` の行が
今の状態を示します。GUIではアカウント画面の「鍵のロックを解除」、CLIでは次のどちらかを使います。パスフレーズは `rad` に
渡すだけで、保存しません。

```sh
gmulti auth login radicle                       # rad の画面に進む
gmulti auth login radicle --passphrase-stdin    # パスフレーズを標準入力から読む
```

CLIとGUIは同じSSHエージェントを使います。アプリランチャーから起動したGUIには、端末の `SSH_AUTH_SOCK` が伝わりません。
そのためGitMultiは、次の順に動いているエージェントを探します。鍵を持つものを優先し、本人のソケットだけを使います。

1. 環境変数 `SSH_AUTH_SOCK`
2. CLIが最後に見たエージェント
3. `$XDG_RUNTIME_DIR` にある標準の場所(OpenSSH、GNOME)と `~/.ssh/agent/`
4. GitMultiが以前に起動したもの(`$XDG_RUNTIME_DIR/gmulti/ssh-agent`)

1つも見つからないときだけ、4の場所に1つ起動します。場所が決まっているので、増えることはありません。ログアウトするか
再起動すると、鍵はもう一度ロックされます。

### Radicleのノード

ノードが動いていないと、変更はこのコンピューターに留まります。GUIのアカウント画面か、次のコマンドで操作します。

```sh
gmulti provider node radicle                                # 状態
gmulti provider node radicle start                          # 鍵のパスフレーズを端末で尋ねる
gmulti provider node radicle start --passphrase-stdin
gmulti provider node radicle stop
```

ノードは鍵のファイルを自分で読むため、エージェントで解除済みでも、起動にはパスフレーズが必要です。

### rcloneのストレージ

GUIの「ストレージ」画面か `gmulti storage` で、追加、ログイン、暗号化、確認、削除ができます。設定はrclone自身のもの
(`rclone config file` が示すファイル)をそのまま使い、ログインのページもrcloneが開きます。

```sh
gmulti storage kinds                            # 種類と、rcloneのサポートTier(1が最良)
gmulti storage add usb local
gmulti storage add mydrive drive --set client_id=<自分のID> --fields-stdin   # client_secret=... を標準入力から
gmulti storage encrypt mydrive-crypt --on mydrive
gmulti storage list
```

| 種類 | 内容を読める人 |
| --- | --- |
| 通常のリモート | ストレージの運営者と、そのアカウントを使える人 |
| 暗号化リモート(crypt) | このコンピューターの設定か、その控えを持つ人だけ |

非公開のリポジトリには、暗号化リモートを使ってください。

**Google Driveには、自分のOAuthクライアントIDが必要です。** rcloneは、全利用者が共有するIDの廃止を告知しています。作り方は
[rcloneの手順](https://rclone.org/drive/#making-your-own-client-id) にあり、GUIの追加画面にも要点があります。GitMultiは
Google Cloudに何も作成・変更しません。公開状態が「テスト」のままだと、ログインは7日で切れます。

### SmolForge

`sf` のログインをそのまま使います。GitMultiはトークンを受け取らず、保存もしません。Gitの認証には `sf` 自身の
credential helperを使い、GitMultiがGitを動かす間だけ、`forge.smol.ai` に限って指定します。グローバルのGit設定は
変わりません。`sf` は、必要になったときにリポジトリごとの資格情報(有効期間は7日)を作ります。

`gmulti auth logout smolforge` は `sf auth logout` を実行します。`sf` が作ったGitの資格情報もすべて失効します。

以前のGitMultiに個人アクセストークンを保存した場合、そのトークンはもう使われません。`gmulti auth logout smolforge` が
一緒に取り除きます。環境変数 `GM_SMOLFORGE_TOKEN` も読みません。

## 公開IDと秘密鍵

| 公開してよいもの | 決して渡してはいけないもの |
| --- | --- |
| `npub1...` | `nsec1...`(持っている人があなたとして振る舞える) |
| `did:key:...`(Radicle) | `rad self --home` の下の `keys` |
| `age1...`(バックアップの宛先) | `AGE-SECRET-KEY-...` |

`gmulti account list` は公開IDだけを表示します。中央集権型サービスのパスワードと違い、秘密鍵をなくすと誰も再発行
できません。

## 必ずバックアップするもの

| 対象 | 方法 | なくした場合 |
| --- | --- | --- |
| GitMultiのバックアップ鍵 | `gmulti backup key export --to <file> --confirm-secret-export` | 暗号化ローカルバックアップを読めない |
| rclone cryptの鍵 | `gmulti account export rclone`(※)。GUIは「控えを書き出し」 | クラウド上のBundleを読めない |
| Nostr(ngit) | `gmulti account export nostr`(※) | そのnpubでは二度と更新できない |
| Radicle | `gmulti account export radicle`(※)とパスフレーズ | そのDIDのリポジトリを更新できない |
| Hashtree(Iris)、Twigpine、Freenet | `gmulti account export <provider>`(※) | 同上 |
| Keybase | `keybase paperkey` で紙の鍵を追加 | 全端末を失うと暗号化リポジトリを読めない |

※ どれも `--to <file> --confirm-secret-export` が必要です。

```sh
gmulti account export nostr --to nostr-key.txt --confirm-secret-export
gmulti account import nostr --from nostr-key.txt        # 新しい端末で
```

rcloneの控えには、すべてのストレージの設定とログインも入ります。`--passphrase-stdin`(GUIではパスフレーズの欄)を使うと、
ageで暗号化したファイルになります。`age -d` でも開けます。パスフレーズはファイルとは別に保管してください。取り込みは
足りないストレージだけを加え、同じ名前の既存の設定は変えません。控えのない鍵があると、`gmulti storage list` とGUIが知らせます。

```sh
gmulti account export rclone --to rclone-keys.age --confirm-secret-export --passphrase-stdin
gmulti account import rclone --from rclone-keys.age --passphrase-stdin
```

作成とインポートに必要な引数は、プロバイダーによって違います。

| プロバイダー | 新しく作る | 既存の鍵を使う |
| --- | --- | --- |
| Radicle | `account create radicle --name <名前>` | `account import radicle --from <鍵> --name <名前>`。`<鍵>.pub` を隣に置く |
| Freenet | `account create freenet --name <名前> --email <アドレス>` | `account import freenet --from <file>` |
| Nostr(ngit) | `account create nostr --name <名前>` | `account import nostr --from <nsecの入ったファイル>` |
| Hashtree(Iris) | `account create iris` | `account import iris --from <nsecの入ったファイル> --name <短い名前>` |
| Twigpine | `account create twigpine` の後に `auth login twigpine` | `account import twigpine --from <file>` |

名前は公開されます。**Freenetではメールアドレスも公開され、取り消せません。** 公開してよいアドレスを使ってください。

`--dry-run` を付けると、引数、ファイルの形式、既存のIdentityの有無を確かめ、何も変えずに終わります。

どれを実物のツールで確認し、どれが代役でのテストだけかは、[PROVIDERS.md](PROVIDERS.md) の `identity_export` と
`identity_import` の欄にあります。Keybaseの行は公式の文書で確認しただけです。

書き出したファイルは秘密そのものです。リポジトリやクラウドに平文で置かず、暗号化した外部媒体や紙で保管して
ください。復元できることも一度確かめてください。

```sh
gmulti backup verify <バックアップID> --identity-file gm-backup-key.txt
```

## Git設定にある平文のnsecを移す

ngitは、以前のログインで `nostr.nsec` をグローバルのGit設定に平文で保存した場合があります。`gmulti doctor` は、項目が
あることだけを知らせます。値は読み上げず、設定も変更しません。

値を画面に出さずに移せます。`git config --list` や `git config nostr.nsec` は値を表示するので使わないでください。
AIエージェントに任せず、自分の端末で行ってください。

1. 項目の有無を、名前だけで確認します。

   ```sh
   git config --global --name-only --get-regexp '^nostr\.'
   ```

2. 秘密鍵の控えがなければ、先に `ngit account export-keys` で作り、オフラインで保管します。このコマンドは秘密鍵を
   表示します。
3. 公開鍵(`npub1...`)を確認し、それを指定してログインし直します。秘密鍵の入力は不要です。

   ```sh
   ngit account whoami --offline
   ngit account login <npub>
   ```

4. 表示された保存先を確認します。OSの資格情報ストアが使えないと、ngitは
   `~/.local/share/ngit/credentials.json` に保存します。その場合はキーリングを解錠し、手順3をやり直してください。
5. 手順1をもう一度実行し、`nostr.nsec` が消えたことを確かめます。

`~/.gitconfig` をdotfilesのリポジトリやバックアップに入れていた場合、鍵は漏れたと考えてください。nsecは作り直しが
できないため、新しいIdentityへ移る必要があります。

この手順は、ngit 3.3.0と使い捨ての鍵を使い、隔離した環境で確認しました。確認できたのは、`nostr.nsec` が設定から
消えて `credentials.json` に移るところまでです。OSの資格情報ストアへの保存は試していません。

## ログアウトとIdentityの削除は別のもの

`gmulti auth logout` は、この端末にあるGitMultiのトークンを消すだけです。サービス側のトークンは有効なままなので、不要なら
サービスの画面で失効させてください。GitMultiにはIdentity(秘密鍵)を削除する機能がありません。
