# 認証とIdentityのバックアップ

## 認証情報を持つのは誰か

| 種類 | 保存する場所 | ログアウト |
| --- | --- | --- |
| GitGudなど、トークンを使うサービス | OSの資格情報ストア(gmが保存) | `gm auth logout <provider>` |
| GitHub | `gh` | `gh auth logout` |
| ngit、Radicle、Tangled、Keybaseなど | それぞれの公式ツール | 公式ツールで行う |
| SSH鍵、Gitのcredential helper | これまでどおり | gmは関与しない |

gmは、ほかのツールの認証情報を変更も削除もしません。

## ログイン

```sh
gm auth login github                      # gh の画面に進む
gm auth login gitgud --token-stdin        # トークンを標準入力から読む
gm auth status                            # 有効なプロバイダーの状態
```

トークンはコマンドラインの引数では受け取りません。履歴やプロセス一覧に残るためです。パスワード管理ツールの出力を
渡すか、端末で `gm auth login gitgud` を実行して入力します。保存する前にサービスへ問い合わせ、無効なトークンなら保存済みのものを
置き換えません。

自動処理では、`GM_GITGUD_TOKEN` のような環境変数を使えます。変数名は [PROVIDERS.md](PROVIDERS.md) にあります。

Gitへは、対象のホストに限って応答するcredential helper経由でトークンを渡します。

## 公開IDと秘密鍵

| 公開してよいもの | 決して渡してはいけないもの |
| --- | --- |
| `npub1...` | `nsec1...`(持っている人があなたとして振る舞える) |
| `did:key:...`(Radicle) | `rad self --home` の下の `keys` |
| `age1...`(バックアップの宛先) | `AGE-SECRET-KEY-...` |

`gm account list` は公開IDだけを表示します。中央集権型サービスのパスワードと違い、秘密鍵をなくすと誰も再発行
できません。

## 必ずバックアップするもの

| 対象 | 方法 | なくした場合 |
| --- | --- | --- |
| gmのバックアップ鍵 | `gm backup key export --to <file> --confirm-secret-export` | 暗号化ローカルバックアップを読めない |
| rclone cryptのパスワード | `rclone config file` が示すファイルを保管 | クラウド上のBundleを読めない |
| Nostr(ngit) | `ngit account export-keys` を自分で実行 | そのnpubでは二度と更新できない |
| Radicle | `rad self --home` の `keys` とパスフレーズ | そのDIDのリポジトリを更新できない |
| Hashtree | `~/.hashtree/keys`(平文のnsec) | 同上 |
| Twigpine | `~/.twigpine/identity.pem`(暗号化されていない) | 同上 |
| Keybase | `keybase paperkey` で紙の鍵を追加 | 全端末を失うと暗号化リポジトリを読めない |

ngit、Radicle以外の行は、公式の文書かソースコードで確認しただけで、実際には試していません。

書き出したファイルは秘密そのものです。リポジトリやクラウドに平文で置かず、暗号化した外部媒体や紙で保管して
ください。復元できることも一度確かめてください。

```sh
gm backup verify <バックアップID> --identity-file gm-backup-key.txt
```

## ログアウトとIdentityの削除は別のもの

`gm auth logout` は、この端末にあるgmのトークンを消すだけです。サービス側のトークンは有効なままなので、不要なら
サービスの画面で失効させてください。gmにはIdentity(秘密鍵)を削除する機能がありません。
