# 復旧ガイド

GitMultiの復元は、必ず新しいローカルブランチか新しいディレクトリに作られます。プライマリを書き換えることはありません。

## どれに当てはまるか

| 状況 | 手順 |
| --- | --- |
| Force Pushやブランチ削除を取り消したい | [1](#1-force-pushやブランチ削除を取り消す) |
| Pushや同期が途中で止まった | [2](#2-途中で止まった) |
| プライマリのサービスが使えない、消えた | [3](#3-プライマリを失った) |
| 手元のCloneを失った | [4](#4-手元のcloneを失った) |
| 機密情報をPushしてしまった | [5](#5-機密情報をpushした) |

## 1. Force Pushやブランチ削除を取り消す

```sh
gmulti history                                  # 操作IDを探す
gmulti restore --op <操作ID>                     # 複数のRefがある操作では --ref <ブランチ> も指定
gmulti log <作られたブランチ>                     # 内容を確認
```

手元に残っていない場合は、Remoteにある救済ブランチ `gm-rescue/<操作ID>/<元のブランチ>` から取り出せます。タグは
同じ名前のタグとして保存されています。別の端末からでも使えます。

```sh
git fetch origin 'refs/heads/gm-rescue/*:refs/remotes/origin/gm-rescue/*'
```

元に戻すと決めたら、復元したブランチを通常どおりPushします。Force Pushになる場合は再び確認が必要です。

## 2. 途中で止まった

電源断や強制終了の後は、もう一度同じコマンドを実行してください。同期は `gmulti sync --retry-failed` で、失敗した送信先と
終わらなかった送信先だけを再実行します。中断した操作は `gmulti history` に `interrupted` と表示されます。

```sh
gmulti history show <操作ID>      # 何が成功し、何が失敗したか
gmulti sync --status             # 記録ではなく、実際のRemote Refと比較
```

終了コード7(`locked`)は、別のGitMultiが同じリポジトリを操作中という意味です。ロックはプロセスが終わると自動で外れる
ため、ファイルを消す必要はありません。

## 3. プライマリを失った

GitMultiは、プライマリが見つからない場合や空になった場合、バックアップ先を一切変更しません。

新しい空のリポジトリを作り、Remoteの向き先を変えてから、バックアップの全ブランチと全タグを複製します。

```sh
gmulti backup list
gmulti remote set-url origin <新しいURL>
gmulti primary rebuild --from <バックアップ名> --dry-run    # 作られるRefを確認
gmulti primary rebuild --from <バックアップ名>
gmulti sync --status
```

このコマンドはRefを追加するだけです。複製先に異なる内容の同名Refがあれば、何も送らずに停止します。機密検査と
公開範囲の確認も、通常のPushと同じように行います。

1つのブランチだけを手元に戻すなら `gmulti restore --from-remote <バックアップ名> --ref main` を使います。

## 4. 手元のCloneを失った

```sh
gmulti clone <URL>                                              # Remoteが無事な場合
gmulti restore --from-remote <バックアップ先のURL> --to ./project                # 通常のGit Remote
gmulti restore --from-remote rclone-bundle://<remote>/<path> --to ./project
gmulti restore --from-file ~/.local/share/gm/backups/<リポジトリID>/<ファイル> --to ./project
```

暗号化バックアップには鍵が必要です。資格情報ストアも失った場合は、書き出しておいた鍵を `--identity-file` で
指定します。GitMultiがなくても、`age -d -i <鍵> <ファイル> > project.bundle` と `git clone project.bundle` で取り出せます
(量子耐性のある鍵なので、対応する版のageが必要です。age 1.4.0で確認しました)。この方法で戻るのは、ブランチとタグ
だけです。stashとnotesも必要なら `gmulti restore` を使ってください。古いstashは `refs/gm/stash/` に復元されます。

`gmulti backup verify <ID>` は、暗号化バックアップを一時ディレクトリに実際に復元して確かめます。

## 5. 機密情報をPushした

**最初に、漏れた認証情報を失効させて作り直してください。** 履歴を消しても、すでに見られた値は安全になりません。

1. バックアップ鍵を用意します。なければ手順3は中止されます。

   ```sh
   gmulti backup key init
   ```

2. 履歴から値を取り除きます。`git rebase` や `git filter-repo` を使います。GitMultiは履歴を書き換えません。
3. 書き換えたブランチを送ります。

   ```sh
   gmulti push --purge-sensitive                  # 計画を確認
   gmulti push --purge-sensitive --confirm <ID>
   ```

   GitMultiは手元に暗号化バックアップを作ってから置き換えます。救済ブランチは作らず、バックアップ先への同期も
   しません。取り除いたコミットとファイルを記録し、以後はそれを含むPushと同期を拒否します。cherry-pickなどで別の
   コミットに入ったファイルも対象です。

   秘密鍵がこの端末にないと、作ったバックアップを復号して確かめられません。その場合は計画に警告が出て、計画IDも
   変わります。完了後に `gmulti backup verify <ID> --identity-file <鍵>` を必ず実行してください。

4. 結果に表示される残りの作業を行います。

   - バックアップ先ごとに `gmulti push <名前> --purge-sensitive <ブランチ>` を実行する。
     rcloneの保存先では、これが機密を含む古いBundleと、どこからも使われなくなったGit LFSのファイルも消す。ほかに
     ない内容を持つ古いBundleは残し、名前を警告する。`gmulti restore --from-remote` で中身を確かめてから、`rclone` で消す。
   - 同じコミットを含む別のブランチ、タグ、`gm-rescue/` のブランチを消す。
   - サービスのサポートに、キャッシュとPull Requestに残るコミットの削除を依頼する。

5. 手元の暗号化バックアップが不要になったら、自分で削除します。

記録した内容は `gmulti history purged` で確認できます。機密ではないファイルまで止まる場合は、内容を確かめてから
`gmulti history release <ID> --reason <理由>` で許可します。操作ID、コミット、ファイルのどれでも指定できます。

次の場所からは、完全に消せるとは限りません。第三者のCloneとFork、Nostr・Radicle・Freenetなどの分散型
ネットワーク、Software Heritage、検索エンジンやアーカイブの写し。

## rcloneの古い版を選んで戻す

Force Pushやブランチ削除の前の状態は、古いBundleに残っています。

```sh
gmulti restore --from-remote <バックアップ名> --versions                          # 残っている版の一覧
gmulti restore --from-remote <バックアップ名> --at-version <ファイル名> --to ./old
```

## バックアップが端末の外にあるか

Radicleなどの分散型では、Pushの成功は「この端末に保存した」という意味しか持たないことがあります。GitMultiは、公式ツールや
ネットワークの答えを次の状態に分けます。`gmulti sync --status` で確認できます。

| 状態 | 意味 | 同期の結果 |
|---|---|---|
| `local_only` | この端末にだけある | 分散型では失敗(終了コード11)。ディレクトリへのバックアップでは成功 |
| `waiting` | 公開したが、現在の内容を持つ相手がまだいない | 待機。警告を出し、次の同期で再確認 |
| `sent` | サービスか他のノードが、現在の内容を持つと答えた | 成功 |
| `confirmed` | 端末の外から全部取得し、一致した | `gmulti sync --verify` だけが付ける |
| `failed` | 公式ツールか確認が失敗した | 失敗 |
| `unknown` | 確かめる方法がない | 送信は成功。バックアップがあるとは言えない |

`gmulti sync --verify [名前]` は、手元の写しを使わずに空のディレクトリへ取得します。Cloneと同じ時間がかかります。
`confirmed` 以外の送信先があれば終了コード11で、確かめる方法がないもの(`unknown`)は警告になります。

| プロバイダー | 確かめ方 |
|---|---|
| Radicle | `rad sync status` で現在の内容を持つノードを数える。`--verify` は一時的な別ノードを作り、相手のノードから取得する |
| Nostr | 公開リポジトリのGitサーバーに、認証なしで1つずつ尋ねる |
| Iris | 送信後は `unknown`。`--verify` は手元のデータを使わずに取得する。端末内のHashtreeデーモンが動いていると確認できない |
| Twigpine | 接続先のノードが端末の外にあるか。ほかのノードへの複製は分からない |
| Tangled | リポジトリを持つKnotに尋ねる |
| Keybase | 公式のHelperは、サーバーがすべて受け取ってから終わるため `sent`。`--verify` は端末内のキャッシュを使わずに読み戻す |
| Freenet | 端末内のノードが代わりに答えるため、常に `unknown`。使われないデータは消えるので、今日復元できても将来の保証にはならない |

## rcloneのBundleが減る条件

同期のたびに新しいBundleを追加します。`backup.keep_bundles`(標準は10)を超えたときだけ、古いBundleを消します。消すのは、
新しいBundleにすべての内容が含まれるものだけです。Force Push前のコミットなど、ほかにない内容を持つBundleは、数を
超えても残り、警告が出ます。

`gm-manifest.json` が壊れたり消えたりしても、各Bundleの隣にある記録とBundle自体から作り直します。

## Software Heritageから戻す

```sh
gmulti archive status --url <URL>                 # SWHIDを確認
gmulti archive restore <swh:1:snp:...> --to ./restored --wait 600
```

準備に時間がかかると `pending` を返します。後で同じコマンドを実行してください。この復元は模擬サーバーでだけ確認
しています。
