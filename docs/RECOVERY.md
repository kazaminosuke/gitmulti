# 復旧ガイド

gmの復元は、必ず新しいローカルブランチか新しいディレクトリに作られます。プライマリを書き換えることはありません。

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
gm history                                  # 操作IDを探す
gm restore --op <操作ID>                     # 複数のRefがある操作では --ref <ブランチ> も指定
gm log <作られたブランチ>                     # 内容を確認
```

手元に残っていない場合は、Remoteにある救済ブランチ `gm-rescue/<操作ID>/<元のブランチ>` から取り出せます。タグは
同じ名前のタグとして保存されています。別の端末からでも使えます。

```sh
git fetch origin 'refs/heads/gm-rescue/*:refs/remotes/origin/gm-rescue/*'
```

元に戻すと決めたら、復元したブランチを通常どおりPushします。Force Pushになる場合は再び確認が必要です。

## 2. 途中で止まった

電源断や強制終了の後は、もう一度同じコマンドを実行してください。同期は `gm sync --retry-failed` で、失敗した送信先と
終わらなかった送信先だけを再実行します。中断した操作は `gm history` に `interrupted` と表示されます。

```sh
gm history show <操作ID>      # 何が成功し、何が失敗したか
gm sync --status             # 記録ではなく、実際のRemote Refと比較
```

終了コード7(`locked`)は、別のgmが同じリポジトリを操作中という意味です。ロックはプロセスが終わると自動で外れる
ため、ファイルを消す必要はありません。

## 3. プライマリを失った

gmは、プライマリが見つからない場合や空になった場合、バックアップ先を一切変更しません。

```sh
gm backup list
gm restore --from-remote <バックアップ名> --ref main
```

別のサービスをプライマリにする場合は、新しい空のリポジトリを作り、Remoteを変更してPushします。

```sh
gm remote add new-origin <URL>
gm config set primary new-origin
gm push new-origin --all
gm push new-origin --tags
```

## 4. 手元のCloneを失った

```sh
gm clone <URL>                                              # Remoteが無事な場合
gm restore --from-remote rclone-bundle://<remote>/<path> --to ./project
gm restore --from-file ~/.local/share/gm/backups/<リポジトリID>/<ファイル> --to ./project
```

暗号化バックアップには鍵が必要です。資格情報ストアも失った場合は、書き出しておいた鍵を `--identity-file` で
指定します。gmがなくても、`age -d -i <鍵> <ファイル> > project.bundle` と `git clone project.bundle` で取り出せます
(量子耐性のある鍵なので、対応する版のageが必要です。この手順は試していません)。

## 5. 機密情報をPushした

**最初に、漏れた認証情報を失効させて作り直してください。** 履歴を消しても、すでに見られた値は安全になりません。

1. バックアップ鍵を用意します。なければ手順3は中止されます。

   ```sh
   gm backup key init
   ```

2. 履歴から値を取り除きます。`git rebase` や `git filter-repo` を使います。gmは履歴を書き換えません。
3. 書き換えたブランチを送ります。

   ```sh
   gm push --purge-sensitive                  # 計画を確認
   gm push --purge-sensitive --confirm <ID>
   ```

   gmは手元に暗号化バックアップを作ってから置き換えます。救済ブランチは作らず、バックアップ先への同期も
   しません。取り除いたコミットを記録し、以後はそれを含むPushと同期を拒否します。

4. 結果に表示される残りの作業を行います。

   - バックアップ先ごとに `gm push <名前> --purge-sensitive <ブランチ>` を実行する。
   - rcloneの古いBundleは、次の同期が成功した後に `rclone` で削除する。
   - 同じコミットを含む別のブランチ、タグ、`gm-rescue/` のブランチを消す。
   - サービスのサポートに、キャッシュとPull Requestに残るコミットの削除を依頼する。

5. 手元の暗号化バックアップが不要になったら、自分で削除します。

次の場所からは、完全に消せるとは限りません。第三者のCloneとFork、Nostr・Radicle・IPFS・Freenetなどの分散型
ネットワーク、Software Heritage、検索エンジンやアーカイブの写し。

## Software Heritageから戻す

```sh
gm archive status --url <URL>                 # SWHIDを確認
gm archive restore <swh:1:snp:...> --to ./restored --wait 600
```

準備に時間がかかると `pending` を返します。後で同じコマンドを実行してください。この復元は模擬サーバーでだけ確認
しています。
