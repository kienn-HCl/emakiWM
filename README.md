# emakiWM

Windows 向けのスクロール型タイリングウィンドウマネージャー。

![demo](assets/demo.gif)

## 特徴

- **スクロール型タイリング** — ウィンドウは列単位で右に並ぶ。新しいウィンドウを開いても既存のウィンドウはリサイズされない
- **ワークスペース** — モニタごとに複数のワークスペースを縦に持てる
- **気軽に導入・撤退** — 終了すればウィンドウはすべて元の位置に戻る。管理者権限不要
- **設定ファイルで自由にカスタマイズ** — ギャップ・アニメーション・ウィンドウルール・キーバインドを TOML で設定
- **タッチパッドジェスチャ** — 3 本指スワイプでワークスペース切替などを実行できる
- **フローティング** — 任意のウィンドウをタイルから外して最前面に浮かせ、キーで行き来できる。ダイアログやルールで float にした窓にも同じ枠・半透明が付き、前面のときは `Alt+Shift+H/J/K/L` で動かせ、`Alt+H` / `Alt+L` で左右のフロート窓へフォーカスを移せる (`Alt+J` / `Alt+K` はフロート窓にフォーカスを残したままワークスペースを切り替える)。フロート窓はタイルの上に保たれる
- **Overview** — `Alt+O` で全ワークスペースを縮小して一覧表示 (niri の Overview 風)。クリックでそのウィンドウ・ワークスペースへ移動できる。文字を打つとウィンドウをタイトル・exe 名で絞り込んで切り替えられる
- **タスクトレイ常駐** — 右クリックから設定再読み込み・終了が可能

## 動作環境

- Windows 10 21H2 以降 / Windows 11

## インストール

[Releases](../../releases) から `emakiwm-vX.X.X-windows.zip` をダウンロードして展開し、`emakiwm-setup.exe` を実行。

インストーラが以下を自動で行います：

- `%LOCALAPPDATA%\Programs\emakiwm` へバイナリを配置
- PATH への追加
- スタートメニューへのショートカット追加
- ログイン時の自動起動登録（オプション）

**Windows Defender の警告について：** 署名なしのソフトウェアのため SmartScreen の警告が出ることがあります。「詳細情報」→「実行」で続行できます。

### アンインストール

`emakiwm-setup.exe` を再度実行して「アンインストール」を選ぶか、設定 → アプリ からも削除できます。

## 使い方

インストール後、スタートメニューから `emakiwm` を起動する。既存のウィンドウが自動的にタイル配置される。

タスクトレイのアイコンを右クリックすると設定の再読み込みや終了が行える。

### デフォルトキーバインド

| キー | 動作 |
|------|------|
| `Alt+H` / `Alt+L` | 左 / 右の列へフォーカス |
| `Alt+J` / `Alt+K` | 列内で上 / 下のウィンドウへフォーカス |
| `Alt+Shift+H` / `Alt+Shift+L` | 列を左 / 右へ移動 |
| `Alt+Shift+J` / `Alt+Shift+K` | ウィンドウを上 / 下のワークスペースへ移動 |
| `Alt+U` / `Alt+I` | ワークスペースを切替 |
| `Alt+R` | 列幅をサイクル (1/3 → 1/2 → 2/3) |
| `Alt+F` | 列を全幅に最大化（トグル） |
| `Alt+Shift+F` | フルスクリーン（トグル） |
| `Alt+Comma` / `Alt+Period` | Viewport を左 / 右へスクロール |
| `Alt+Shift+Comma` / `Alt+Shift+Period` | ウィンドウを隣の列へ取り込み / 押し出し |
| `Alt+Shift+Space` | フローティング ⇔ タイルを切替（フローティング窓にもタイルと同じ枠・半透明が付く。フローティング窓が前面のとき `Alt+Shift+H` `Alt+Shift+J` `Alt+Shift+K` `Alt+Shift+L` はその窓を動かし、`Alt+H` `Alt+J` `Alt+K` `Alt+L` はその方向でいちばん近いフローティング窓へフォーカスを移す） |
| `Alt+Space` | フローティングウィンドウとタイルの間でフォーカスを切替 |
| `Alt+O` | Overview (全ワークスペースの縮小一覧) を開閉。`Esc` / `Enter` / クリックでも閉じる。各ウィンドウの上にタイトルが出る。開いている間も `Alt+H/J/K/L` などのキーはそのまま使え、閉じるときにフォーカスが反映される |
| (Overview 中に文字入力) | ウィンドウをタイトル・exe 名で絞り込む (例: `fire` で Firefox、`notepad` でメモ帳)。`Tab` / `↓` / `Ctrl+N` で次、`Shift+Tab` / `↑` / `Ctrl+P` で前の候補、`Enter` で決定。検索中の `Esc` は検索をやめて元のフォーカスに戻す。入力は英数字のみ (Overview では IME はオフになる) |
| `Alt+Shift+Q` | フォーカスウィンドウを閉じる |
| `Alt+Shift+E` | WM 終了 |

キーバインドは設定ファイルで変更できます。

### 設定

`%USERPROFILE%\.config\emakiwm\config.toml` に配置。ファイルがなければデフォルトで起動します。

設定を変えたら `emakiwmc reload` で即時反映されます（キーバインド・ジェスチャを含む。`ws_port` と `startup` のみ再起動が必要）。

設定例: [`examples/config.example.toml`](examples/config.example.toml)

```toml
gap = 8             # ウィンドウ間の隙間 (px)
anim_ms = 180       # アニメーション時間 (ms、0 で無効)
overview_zoom = 0.5 # Overview の縮小率 (0.1〜0.9)

# バー (Zebar 等) を使う場合: バーのぶんだけ余白を確保
margin = [40, 0, 0, 0]

# WM 起動時に一緒に起動するアプリ
startup = ["zebar"]
```

### 修飾キーの変更 (`[vars]`)

キーバインドのキーに書いた `$name` は `[vars]` の値へ置換されます。`mod` はデフォルトのバインドが使う修飾キーで、未設定なら `alt` です。`mod` を変えると、デフォルトのバインドがすべてそれに移ります。

```toml
[vars]
mod = "muhenkan"            # デフォルトの Alt+... を 無変換+... に

[keybinds]
"$mod+t" = "maximize"       # 自分で足すバインドも $mod に追従
"$mod+shift+e" = "none"     # デフォルトの quit を無効化
```

- 値には複数の修飾キーを書けます (`mod = "alt+shift"`)。未定義の変数を使ったバインドは警告してスキップされます
- デフォルトとのマージは展開後のキーの組み合わせで行うので、`"shift+alt+h"` でも `"$mod+shift+h"` を上書きできます
- 既存の設定に書いた `alt+...` のようなリテラルのキーはそのまま使えますが、`mod` には追従しません。追従させたいものは `$mod+...` に書き換えてください

#### 無変換を修飾キーにする

- 無変換だけを押して離したときは、離した時点で IME へ再送されるので、従来どおり使えます
- 無変換を押したまま、最後のキー操作から 5 秒たつと保持は自動で解除されます (無変換を離した操作を取りこぼしたときの対策)。例えば「無変換を押したまま L → L を離して 5 秒待つ → H」では、H は素の `h` として入力されます。無変換だけを押し続けている間は解除されません
- 他のホットキーと同様、管理者権限のウィンドウが前面のときは動きません
- 無変換を使うバインドがあるときだけ、低レベルキーボードフック (`WH_KEYBOARD_LL`) を登録します。使わない設定ではフックは入りません
- `mouse_scroll_focus` (Alt+ホイール) は引き続き Alt 固定です

### ワークスペースの番号指定

`workspace <n>` でアクティブなモニターの n 番目のワークスペースへ、`workspace <n> <monitor>` で指定したモニターの n 番目のワークスペースへ移ります (そのモニターがアクティブになる)。キーバインド・ジェスチャ・`emakiwmc` のどこでも同じ書き方です。

```toml
[keybinds]
"$mod+1" = "workspace 1"
"$mod+2" = "workspace 2"
"$mod+3" = "workspace 3"
```

- 番号は **1 始まり** です。モニターはモニターの並び (左→右) の 1 始まりの番号です。`state` の JSON の `active_workspace`・`monitors` の添字は 0 始まりなので、JSON の値に 1 を足したものを指定してください
- ワークスペースは中身があるものと末尾の空 1 つだけなので、それより大きい番号は末尾の空ワークスペースへ移ります
- 存在しないモニター番号は何もしません (`emakiwmc` ではエラーが返ります)。`0` や数字以外の番号は不正なコマンドです
- Overview を開いている間も使えます

### タッチパッドジェスチャ

Precision Touchpad の 3 本指スワイプに任意のコマンドを割り当てられます:

```toml
[gestures]
"swipe3-up" = "workspace down"    # 指を上へ = 下のワークスペースへ
"swipe3-down" = "workspace up"
"swipe3-left" = "focus right"
"swipe3-right" = "focus left"
```

OS 側の 3 本指ジェスチャと二重に反応しないよう、設定 > Bluetooth とデバイス > タッチパッド > 3 本指ジェスチャ のスワイプを「なし」にしてください。

## CLI (emakiwmc)

IPC 操作用の CLI ツールです。[Releases](../../releases) から単体でダウンロードできます。

```bash
emakiwmc state      # 状態を JSON で取得
emakiwmc windows    # 管理中のウィンドウ一覧 (hwnd・タイトル・exe 名・置き場所) を JSON で取得
emakiwmc focus-window 0x1a2b  # 指定のウィンドウへフォーカス (外部ランチャーからのウィンドウ切替用)
emakiwmc workspace 3   # アクティブなモニターの 3 番目のワークスペースへ
emakiwmc workspace 1 2 # 2 番目のモニターの 1 番目のワークスペースへ (ステータスバーのクリック用)
emakiwmc reload     # 設定を再読み込み
emakiwmc quit       # WM 終了
emakiwmc spawn wt   # アプリを起動
emakiwmc --version  # CLI のバージョンを表示 (動作中の WM のバージョンは state の "version")
```

## 既知の制約

- 管理者権限で動作するウィンドウはタイル管理できない (UIPI)
- `Alt+Shift` 系のキーバインドは Windows のキーボードレイアウト切替と衝突することがある  
  → 設定 > 時刻と言語 > 入力 > キーボードの詳細設定 > 入力言語のホットキー から無効化できる
- `mouse_scroll_focus` によるタッチパッドスクロールは WM_POINTER 対応アプリ（Firefox 等）では動作しない

## ライセンス

MIT — [LICENSE](LICENSE)

---

## 開発者向け

### ビルド

```powershell
cargo build --release
```

WSL2 からクロスビルドする場合:

```bash
nix develop
cargo build --release --target x86_64-pc-windows-gnu
```

### スタートアップ登録

```powershell
emakiwm --autostart on   # ログイン時の自動起動を登録
emakiwm --autostart off  # 解除
```

### レスキューコマンド

強制終了後にウィンドウが画面外に残った場合:

```powershell
emakiwm --restore       # state.json の位置へウィンドウを戻す
emakiwm --uncloak-all   # cloak が残ったウィンドウを一括解除
emakiwm --dry-run       # 管理対象の判定を確認 (デバッグ用)
emakiwm --version       # バージョンを表示
```
