# gmulti

[English](README.md)

`gmulti` はシステムのGitを呼び出し、Gitにない次の機能を加えるCLIです。

- **Pushする内容をすべて機密検査**します。過去のコミット、コミットメッセージ、タグも対象です。
- **置き換え・削除されるコミットを先に保存**します。保存先はRemoteと手元のCloneです。
- **プライマリを複数のバックアップ先へ複製**します。1か所の障害は他へ影響しません。
- 失われた作業を、新しいローカルブランチか新しいディレクトリへ**復元**します。
- 安定したエラーコードと終了コードを持つ**JSON出力**で、スクリプトやAIエージェントから使えます。

Rust製で、GUIはありません。Linuxを使う1人の利用者を想定しています。Windowsは設計で考慮しただけで、ビルドも
テストもしていません。

## 現在の状態

バージョン0.1です。Core、CLI、`generic`、`rclone` は、ローカルのリポジトリと実際のツールで動作を確認しました。
**実在のアカウントへの書き込みで試したプロバイダーはありません。** ソースコードや文書だけを根拠に実装したものも
多くあります。プロバイダーごとの対応状況と確認方法は [docs/PROVIDERS.md](docs/PROVIDERS.md) に載せています。

## インストール

```sh
cargo install --path crates/gm-cli --bin gmulti --locked
```

`--bin gm` を指定すると、同じプログラムが短い名前で入ります。`gm` が空いている場合だけ使ってください。GraphicsMagickの
コマンドや、シェルの設定にある別名と衝突することがあります。どちらも `gmulti doctor` が知らせます。
ほかにGit 2.36以降(確認したのは2.98.0だけ)と [gitleaks](https://github.com/gitleaks/gitleaks) 8.19以降が必要です。詳細は
[docs/INSTALL.md](docs/INSTALL.md) にあります。

## 使い始める

```sh
gmulti doctor                                    # 導入済みのものと不足しているものを確認
gmulti push -u origin main                       # 検査してPushし、結果を照合
gmulti backup add mirror git@example.org:me/project.git
gmulti backup add cloud rclone-bundle://my-crypt-remote/project
gmulti sync --status                             # 実際のRemote Refと比較
```

以後は `gmulti push` のたびにバックアップ先も更新されます。ただし、消せないデータを公開するネットワークは例外で、
`gmulti sync` を実行したときだけ更新します。直前に更新したばかりの複製先も見送ります。見送った分は、次のPushか
`gmulti sync` で更新されます。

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
| [docs/PLAN.md](docs/PLAN.md) | 設計判断 |
| [AGENTS.md](AGENTS.md) | このコードを変更する人とエージェント向け |

## ライセンス

MITまたはApache-2.0のどちらかを選べます。
