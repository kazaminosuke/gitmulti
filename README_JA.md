# GitMulti

[English](README.md)

`gmulti` はシステムのGitを呼び出し、Gitにない次の機能を加えるCLIです。

- **Pushする内容をすべて機密検査**します。過去のコミット、コミットメッセージ、タグも対象です。
- **置き換え・削除されるコミットを先に保存**します。保存先はRemoteと手元のCloneです。
- **プライマリを複数のバックアップ先へ複製**します。1か所の障害は他へ影響しません。
- 失われた作業を、新しいローカルブランチか新しいディレクトリへ**復元**します。
- 安定したエラーコードと終了コードを持つ**JSON出力**で、スクリプトやAIエージェントから使えます。

Rust製です。Linuxを使う1人の利用者を想定しています。Windowsは設計で考慮しただけで、ビルドもテストもしていません。

人が手で行う管理のために、GUIの `gmulti-gui` もあります。ログイン、鍵、公式クライアントの導入状況、
クラウドストレージ、バックアップ先、復元、機密検査の結果、診断を扱います。処理と設定はCLIと共通で、別にインストールします。CLIだけでも全機能を使えます。

## 現在の状態

バージョン0.1です。17のプロバイダーで仕様上できる機能は、すべて実装しました。2026年12月に、そのうち
11のプロバイダーで、実在のアカウントを使ってPush・同期・復元を確かめました。残りは、隔離した環境で実物のツールを動かして
確認したものと、代役を相手にしたテストだけのものです。
機能ごとの実装状況と、それとは別の検証状況は [docs/PROVIDERS.md](docs/PROVIDERS.md) に載せています。

`gmulti provider setup <ID>` は、使うために足りないものを表示します。`gmulti provider verify <ID>` は、テスト専用の
リポジトリを1つだけ使い、実サービスで動作を確かめます。

## インストール

```sh
cargo install --path crates/gm-cli --bin gmulti --locked
```

`--bin gm` を指定すると、同じプログラムが短い名前で入ります。`gm` が空いている場合だけ使ってください。GraphicsMagickの
コマンドや、シェルの設定にある別名と衝突することがあります。どちらも `gmulti doctor` が知らせます。
GUIは別のプログラムです。ビルドはCLIよりかなり大きくなります。

```sh
cargo install --path crates/gm-gui --locked   # アプリ一覧への登録は docs/INSTALL.md を参照
```

ほかにGit 2.36以降(確認したのは2.98.0だけ)と [gitleaks](https://github.com/gitleaks/gitleaks) 8.19以降が必要です。詳細は
[docs/INSTALL.md](docs/INSTALL.md) にあります。

## 使い始める

```sh
gmulti doctor                                    # 導入済みのものと不足しているものを確認
gmulti push -u origin main                       # 検査してPushし、結果を照合
gmulti backup add mirror git@example.org:me/project.git
gmulti storage add usb local                     # rcloneのストレージ。storage encrypt で暗号化リモートを重ねる
gmulti backup add cloud rclone-bundle://my-crypt-remote/project
gmulti sync --status                             # 実際のRemote Refと比較
gmulti sync --verify                             # 全バックアップを端末の外から取得して確認
```

以後は `gmulti push` のたびに、サービスの種類を問わず、有効なバックアップ先もすべて更新されます。差分がなければ何も
送りません。バックアップが失敗しても、プライマリへのPushは成功のままです。失敗は別に報告し(終了コード11)、次のPushか
`gmulti sync` で再試行します。消せないデータを公開するネットワークは、自分で有効にするまで使いません。

```sh
gmulti push --force-with-lease                   # 計画と計画IDを表示するだけで、何も変更しない
gmulti push --force-with-lease --confirm <ID>    # 古いコミットを保存してから置き換える
gmulti history                                   # gmultiが行った操作
gmulti restore --op <操作ID>                      # 古いコミットを新しいローカルブランチへ復元
gmulti primary rebuild --from <バックアップ名>     # 新しい空のプライマリへバックアップを複製
```

## 文書

| 文書 | 内容 |
| --- | --- |
| [docs/CLI.md](docs/CLI.md) | 全コマンドとオプション(コードから生成、英語) |
| [docs/PROVIDERS.md](docs/PROVIDERS.md) | プロバイダー、Capability、制限(コードから生成、英語) |
| [docs/INSTALL.md](docs/INSTALL.md) | インストール、更新、アンインストール |
| [docs/AUTH.md](docs/AUTH.md) | 認証、Identityとそのバックアップ |
| [docs/RECOVERY.md](docs/RECOVERY.md) | 失ったとき、漏えいしたときの手順 |
| [docs/SECURITY.md](docs/SECURITY.md) | セキュリティ設計とその限界 |
| [docs/AGENT_TEMPLATE.md](docs/AGENT_TEMPLATE.md) | AIエージェントの指示ファイルに加える文面 |
| [docs/BACKUP_COMPARISON.md](docs/BACKUP_COMPARISON.md) | rcloneを使うバックアップ方式の比較 |
| [docs/PLAN.md](docs/PLAN.md) | 設計判断 |
| [AGENTS.md](AGENTS.md) | このコードを変更する人とエージェント向け |

## ライセンス

Copyright (c) 2026 kazaminosuke。[MIT](LICENSE-MIT) または [Apache-2.0](LICENSE-APACHE) のどちらかを選べます
(`MIT OR Apache-2.0`)。特に断りがなければ、提供された変更にも同じライセンスを適用します。

コードはAIモデルを使って書かれています(コミットメッセージを参照)。参照した他プロジェクトのソースコードと照合し、
コピーは見つかりませんでした。Cargoが取得するライブラリには、それぞれのライセンスがあり、文面は
[THIRD-PARTY-LICENSES.md](THIRD-PARTY-LICENSES.md) にまとめています。GUIには[専用の一覧](crates/gm-gui/THIRD-PARTY-LICENSES.md)と、
内蔵フォントについて書いた [NOTICE.md](crates/gm-gui/NOTICE.md) があります。ビルド済みのプログラムを配布する場合は、
これらを添える必要があります。CIが一覧を照合し、ほかのライセンスのライブラリを拒否します。
