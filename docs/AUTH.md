# 認証とIdentityのバックアップ

## 認証情報を持つのは誰か

| 種類 | 保存する場所 | ログアウト |
| --- | --- | --- |
| GitGudなど、トークンを使うサービス | OSの資格情報ストア(gmultiが保存) | `gmulti auth logout <provider>` |
| GitHub、Tangled、Keybase、ngit | それぞれの公式ツール | `gmulti auth logout <provider>`(公式ツールのログアウトを実行) |
| rclone | rclone.conf | `gmulti account use rclone <remote>` の後に `gmulti auth logout rclone`。対応するストレージだけ |
| Radicle、Hashtree、Freenet、Gitopiaなど | それぞれの公式ツール | ない。鍵そのものがアカウントのため |
| SSH鍵、Gitのcredential helper | これまでどおり | gmultiは関与しない |

gmultiが、頼まれていないのにほかのツールの認証情報を変更・削除することはありません。既存のIdentityがある場合、
作成とインポートは上書きせずに停止します。

## ログイン

```sh
gmulti auth login github                      # gh の画面に進む
gmulti auth login gitgud --token-stdin        # トークンを標準入力から読む
gmulti auth status                            # 有効なプロバイダーの状態
```

トークンはコマンドラインの引数では受け取りません。履歴やプロセス一覧に残るためです。パスワード管理ツールの出力を
渡すか、端末で `gmulti auth login gitgud` を実行して入力します。保存する前にサービスへ問い合わせ、無効なトークンなら保存済みのものを
置き換えません。

自動処理では、`GM_GITGUD_TOKEN` のような環境変数を使えます。変数名は [PROVIDERS.md](PROVIDERS.md) にあります。

Gitへは、対象のホストに限って応答するcredential helper経由でトークンを渡します。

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
| gmultiのバックアップ鍵 | `gmulti backup key export --to <file> --confirm-secret-export` | 暗号化ローカルバックアップを読めない |
| rclone cryptのパスワード | `rclone config file` が示すファイルを保管 | クラウド上のBundleを読めない |
| Nostr(ngit) | `gmulti account export nostr` | そのnpubでは二度と更新できない |
| Radicle | `gmulti account export radicle` とパスフレーズ | そのDIDのリポジトリを更新できない |
| Hashtree(Iris)、Twigpine、Freenet、Gitopia、GOSH、Reticulum、IPFS | `gmulti account export <provider>` | 同上 |
| rclone | `gmulti account export rclone` | 上の「rclone crypt」と同じ |
| Keybase | `keybase paperkey` で紙の鍵を追加 | 全端末を失うと暗号化リポジトリを読めない |

```sh
gmulti account export nostr --to nostr-key.txt --confirm-secret-export
gmulti account import nostr --from nostr-key.txt        # 新しい端末で
```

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

`gmulti auth logout` は、この端末にあるgmultiのトークンを消すだけです。サービス側のトークンは有効なままなので、不要なら
サービスの画面で失効させてください。gmultiにはIdentity(秘密鍵)を削除する機能がありません。
