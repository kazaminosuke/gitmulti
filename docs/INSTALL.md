# インストール・更新・アンインストール

## 必要なもの

| 必要なもの | 用途 | CachyOS / Arch Linux |
| --- | --- | --- |
| Rust 1.100以降 | ビルド | `rustup` |
| Git 2.36以降(確認したのは2.98.0だけ) | すべて | `pacman -S git` |
| gitleaks 8.19以降、または betterleaks 2.0以降 | 機密検査 | `pacman -S gitleaks` |
| Secret Service(gnome-keyring、KWalletなど) | トークンとバックアップ鍵の保存 | デスクトップ環境に付属 |

次のものは、使う機能に応じて入れてください。

| ツール | 必要になる場面 |
| --- | --- |
| `gh` | GitHubでのリポジトリ作成・一覧・Public/Private判定 |
| `rclone` | `rclone-bundle://` のバックアップ先 |
| `sf` | SmolForgeのすべての操作(`npm install -g @smolai/forge`) |
| `ngit`、`rad` など | 各プロバイダー([PROVIDERS.md](PROVIDERS.md) を参照) |

案内する入れ方は、パッケージマネージャー、公式の実行ファイル、`cargo install` の順に優先しています。

プロバイダーごとの不足は、次のコマンドで確かめられます。入れ方と次にすることも表示し、何も変更しません。

```sh
gmulti provider list
gmulti provider setup <ID>             # サービスには接続しない
gmulti provider setup <ID> --online    # 接続とログインも確かめる
```

gitleaksがなくても動きますが、検査はGitMultiの組み込み規則だけになります。その場合、Privateと確認できない送信先への
Pushは拒否されます。

## インストール

```sh
cargo install --path crates/gm-cli --bin gmulti --locked
gmulti doctor
```

実行ファイルは `~/.cargo/bin` に入ります。

### 短い名前 `gm`(任意)

正式なコマンド名は `gmulti` です。同じプログラムを `gm` という名前でも入れられます。

```sh
cargo install --path crates/gm-cli --bin gm --locked
```

先に、`gm` がほかで使われていないことを `type -a gm` で確かめてください。

- GraphicsMagickは `/usr/bin/gm` を入れます。`PATH` で先に見つかったほうが動きます。
- シェルの別名は `PATH` より優先されます。たとえばOh My Zshのgitプラグインは `gm` を `git merge` の別名にします。
  この状態で `gm push` と打つと、`git merge push` が動きます。

`gmulti doctor` は、`gm` が別のプログラムや別名を指していると警告します。

### GUI `gmulti-gui`(任意)

```sh
cargo install --path crates/gm-gui --locked
# アプリ一覧に出す。ランチャーの PATH に ~/.cargo/bin がなくても動くよう、絶対パスを書き込む
sed "s|^Exec=.*|Exec=$HOME/.cargo/bin/gmulti-gui|" crates/gm-gui/gmulti-gui.desktop |
  install -Dm644 /dev/stdin ~/.local/share/applications/gmulti-gui.desktop
```

GUIは独立したワークスペースです。AntiWebUIとその依存は、CLIのビルドには入りません。

- 動作を確かめたのは、CachyOS上のWayland(Hyprland 0.57.2とsway)です。拡大率は1.25倍と2倍を試しました。
- 描画にはVulkanかOpenGLのドライバー、ビルドと実行には `libxkbcommon`、`libxkbcommon-x11`、`libxcb`、`fontconfig` が必要です。
- フォルダーの選択とダークテーマの自動判定には、XDG Desktop Portalを使います。ない場合はパスを直接入力し、テーマを
  設定画面で選んでください。
- 公式クライアントが対話を必要とするログインでは、ターミナルを開きます。`TERMINAL` があればそれを、なければ
  `xdg-terminal-exec`、foot、kittyなどを順に探します。
- 設定、資格情報、リポジトリの一覧はCLIと共通です。GUIだけの項目(テーマ、テーマカラー、言語)は
  `~/.config/gm/gui.toml` に置きます。
- CLIで使ったリポジトリは自動で一覧に入ります。以前から使っていたものは、初回の起動時にホームの下から探します。
  CLIでは `gmulti repo known`、`register`、`forget`、`discover` が対応します。
- `~/.local/bin`、`~/.cargo/bin`、`~/.radicle/bin` は、`PATH` になくても公式クライアントを探します。

#### Hyprlandで背景が明るく見える場合

Hyprlandの `decoration:active_opacity` と `inactive_opacity` が1未満だと、ウィンドウ全体に壁紙が混ざります。ダークテーマでも
明るく見えるのはこのためで、アプリの配色では打ち消せません。GUIは自分では半透明にならず、Hyprlandの設定も変更しません。
元の配色で表示するには、次の規則を `~/.config/hypr/hyprland.lua` に加えます(0.57.2で確認)。設定画面からもコピーできます。

```lua
hl.window_rule({ match = { class = "^(gmulti-gui)$" }, opacity = "1.0 override" })
```

## 更新

ソースを更新して、同じコマンドをもう一度実行します。設定ファイルには形式の版番号があり、古いGitMultiは自分より新しい
形式のファイルを読まずに停止します。上書きはしません。

### 廃止したプロバイダーを使っていた場合

GerritHub、rclone-git、GOSH、Gitopia、IPFS Bridge、Reticulum Gitへの対応は終了しました。設定に残っていても読み込みは
失敗しません。該当するバックアップ先だけが失敗し、ほかの同期は続きます。`gmulti doctor` が残りを知らせます。

```sh
gmulti config migrate --dry-run    # 何が変わるかを見る
gmulti config migrate              # 古い設定の写しを残して掃除する。バックアップ先のあるリポジトリごとに実行する
gmulti auth logout gerrithub       # 保存したトークンがある場合
```

リポジトリ、鍵、トークンを勝手に消すことはありません。昔のデータをGitMultiなしで取り出す方法は、`gmulti provider list` の
末尾と [PROVIDERS.md](PROVIDERS.md#no-longer-supported) にあります。

## ファイルの場所

| 場所 | 内容 | 消すとどうなるか |
| --- | --- | --- |
| `~/.config/gm/` | グローバル設定 | 初期設定に戻る |
| `~/.cache/gm/` | 検査済みの記録、一時ファイル | 次回の検査が遅くなるだけ |
| `~/.local/state/gm/` | 操作履歴、同期状態、リポジトリの一覧、除去したコミットの記録、ログ | **除去した機密履歴の再送信を防げなくなる** |
| `~/.local/share/gm/backups/` | 暗号化ローカルバックアップ | **復元できなくなる** |
| リポジトリの `.git/gm/` | バックアップ先、許可した検出 | そのリポジトリの設定が消える |
| リポジトリの `refs/gm/` | 保存したコミット、プライマリの写し | **手元にある救済コミットが消える** |

`XDG_CONFIG_HOME` などを設定している場合は、その場所の `gm/` になります。

## アンインストール

1. 暗号化バックアップを残す場合は、先に鍵を書き出してオフラインに保管します。

   ```sh
   gmulti backup key export --to gm-backup-key.txt --confirm-secret-export
   ```

2. GitMultiが保存したトークンを消します。サービス側でも失効させてください。

   ```sh
   gmulti auth status
   gmulti auth logout gitgud
   ```

3. 実行ファイルを消します。

   ```sh
   cargo uninstall gm-cli
   cargo uninstall gm-gui    # GUIを入れた場合
   rm ~/.local/share/applications/gmulti-gui.desktop
   ```

4. 不要なら、上の表の場所を削除します。`~/.local/share/gm/backups/` は中身を確かめてから消してください。
5. リポジトリに残った設定は、リポジトリごとに次のコマンドで消せます。**2行目は救済コミットを捨てる操作です。**

   ```sh
   git config --local --unset gm.repositoryid && rm -r .git/gm
   git for-each-ref --format='delete %(refname)' refs/gm/ | git update-ref --stdin
   ```

6. 資格情報ストアに残った項目は、キーリング管理アプリ(Seahorseなど)でサービス名 `gmulti` を探して消します。
   バックアップ鍵 `backup-identity` を消すと、書き出した鍵なしでは復元できません。

Remoteに作られた `gm-rescue/` で始まるブランチとタグは自動では消えません。
