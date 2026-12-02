# emakiWM — niri風スクロール型タイリングWM for Windows 要件定義・設計書

- 版: 0.1 (2026-06-11)
- 対象OS: Windows 10 21H2+ / Windows 11
- 実装言語: Rust (windows crate / windows-rs)
- ライセンス方針: MIT (商用利用制限なし)

## 1. 背景と目的

niri (https://github.com/YaLTeR/niri) の「スクロール型タイリング」ワークフローを
Windows 上で実現する。Windows では DWM (Desktop Window Manager) を置換できないため、
komorebi / GlazeWM と同様に **外部プロセスから既存ウィンドウを操作するオーバーレイ型WM**
として実装する。

### niri モデルの核心仕様(本プロジェクトで再現するもの)

1. 各モニタは右方向に無限に伸びる仮想的な「ストリップ」を持つ
2. ウィンドウは「列 (Column)」単位でストリップ上に水平に並ぶ
3. **新しいウィンドウを開いても既存ウィンドウは決してリサイズされない**
4. モニタは「ビューポート」としてストリップの一部を表示する
5. フォーカス移動に追従してビューポートがスクロールする

### 非ゴール (Out of Scope)

- DWM の置換、独自コンポジタの実装
- ウィンドウ装飾(タイトルバー)の描画変更
- Linux/macOS 対応
- GUI 設定画面 (設定はテキストファイルのみ)
- Windows 仮想デスクトップ連携 (単一デスクトップ前提。他デスクトップのウィンドウは cloaked として無視し、デスクトップ切替時の uncloak 一斉発火への追従は保証しない)

## 2. 用語定義

| 用語 | 定義 |
|------|------|
| Strip | モニタごとに存在する無限幅の仮想水平空間。原点 x=0、右方向に伸びる |
| Column | Strip 上に並ぶ縦の区画。幅を持ち、1つ以上の Tile を縦に積む |
| Tile | Column 内の1ウィンドウ枠。実ウィンドウ (HWND) と1:1対応 |
| Viewport | モニタの作業領域 (タスクバー除く) が Strip 上のどこを映しているか。`offset_x` で表現 |
| Workspace | Strip + Viewport の組。モニタごとに複数持ち、縦方向に切替 (v1では1モニタ1個でも可) |
| Managed Window | 本WMが配置管理する HWND。除外ルールに該当しないトップレベル可視ウィンドウ |

## 3. 機能要件

### FR-1 ウィンドウ管理ライフサイクル
- FR-1.1 起動時に `EnumWindows` で既存のトップレベルウィンドウをスキャンし、管理対象を Strip に取り込む
- FR-1.2 `SetWinEventHook` で以下を購読し、リアルタイムに状態へ反映する:
  - `EVENT_OBJECT_SHOW` (新規ウィンドウ。`EVENT_OBJECT_CREATE` はスタイル未確定の段階で発火するため SHOW を主とする)
  - `EVENT_OBJECT_DESTROY` / `EVENT_OBJECT_HIDE` (消滅)
  - `EVENT_OBJECT_CLOAKED` / `EVENT_OBJECT_UNCLOAKED` (UWP の遅延実体化検出。§8-3)
  - `EVENT_OBJECT_LOCATIONCHANGE` (自己発生イベントの抑制・実サイズ読み戻しに使用。§8-1, §8-4)
  - `EVENT_SYSTEM_FOREGROUND` (フォーカス変更)
  - `EVENT_SYSTEM_MINIMIZESTART` / `MINIMIZEEND`
  - `EVENT_SYSTEM_MOVESIZEEND` (ユーザーによる手動移動・リサイズ)
- FR-1.2.1 WinEvent コールバックは `idObject == OBJID_WINDOW && idChild == CHILDID_SELF` かつトップレベル HWND のみ処理する (DESTROY / LOCATIONCHANGE 等は子 UI 要素でも大量発火するため必須のフィルタ)
- FR-1.3 新規ウィンドウは「フォーカス中の Column の右隣」に新しい Column として挿入する。既存 Column の幅・位置 (Strip座標) は変更しない
- FR-1.3.1 挿入後、新規ウィンドウへフォーカスを移し、Viewport を追従させる (niri 挙動)
- FR-1.4 ウィンドウ消滅時は Column から除去し、空になった Column は詰める (右側の Column が左へシフト)
- FR-1.5 WM 終了時 (正常終了・パニック時とも) に全 Managed Window を可視領域内へ復元する (必須。画面外に取り残さない)
- FR-1.6 panic ハンドラはプロセス kill・電源断をカバーできないため、`restore_rect` を `%LOCALAPPDATA%\emakiwm\state.json` へ永続化し (管理ウィンドウの増減時に書き出し、正常終了時に削除)、`emakiwm --restore` で事後復元できるレスキューコマンドを提供する

### FR-2 管理対象の判定
- FR-2.1 以下は管理対象外 (フローティング扱い、位置を触らない):
  - `WS_EX_TOOLWINDOW`、オーナー付きウィンドウ (ダイアログ)、`WS_POPUP` のみのウィンドウ
  - cloaked ウィンドウ (`DwmGetWindowAttribute(DWMWA_CLOAKED)` ≠ 0) — UWPゴースト対策。他仮想デスクトップのウィンドウもここに含まれる (非ゴール参照)
  - リサイズ不可 (`WS_THICKFRAME` なし) のウィンドウ
  - 自プロセスのウィンドウ
- FR-2.2 設定ファイルで exe名 / ウィンドウクラス / タイトルの正規表現により ignore / force-manage / force-float ルールを定義できる
- FR-2.3 管理者権限プロセスのウィンドウは操作失敗 (UIPI) を握りつぶし、untracked としてマークする (クラッシュ・無限リトライ禁止)

### FR-3 レイアウトと配置
- FR-3.1 Column は Strip 座標 `(x, width)` を持つ。Tile は Column 内で等分割 (v1)、weight 指定は v2
- FR-3.2 配置時、Viewport 内に見えている Column のみ実座標へ `DeferWindowPos` バッチで配置する
- FR-3.3 Viewport 外の Column の隠蔽方式は設定 (`hide`) で選択可能:
  - `offscreen` (デフォルト): モニタ外座標へ移動 (Alt+Tab・タスクバーに残る)
  - `cloak`: shell cloak + `WS_EX_TOOLWINDOW` で完全に隠す (Alt+Tab・タスクバーからも消える)。スライドイン前に戻し、アニメーション完了後に隠す。自分が発生させた CLOAKED イベントは無視する
    - 注: `DwmSetWindowAttribute(DWMWA_CLOAK)` は他プロセスには E_ACCESSDENIED で使えないため、非公開シェル COM の `IApplicationView::SetCloak` を使う
    - 注: cloak は描画停止のみで Alt+Tab の一覧には残る (仮想デスクトップの一覧フィルタは別機構)。一覧から消す `SetShowInSwitchers` は Win11 25H2 (26200) で E_NOTIMPL のため、文書化された WS_EX_TOOLWINDOW の一時付与で行う (管理対象は adopt 時点で TOOLWINDOW を持たないため復元時の無条件クリアが安全)
- FR-3.4 Column 幅プリセット: 画面幅の 1/3, 1/2, 2/3 をキーでサイクル。任意 px/% リサイズも可
- FR-3.5 gap (Column 間・画面端) を設定可能 (デフォルト 8px)
- FR-3.6 ウィンドウ最小/最大サイズ制約 (`WM_GETMINMAXINFO`) により要求サイズ通りにならない場合、実サイズを受け入れて Strip 座標のみ論理値を維持する
- FR-3.7 フォーカス中 / 非フォーカスのウィンドウ枠色を設定可能 (`DWMWA_BORDER_COLOR`、Win11)。未指定なら枠色には触らない。終了・レスキュー時は OS 既定色へ戻す。`border_thickness` > 0 で太枠オーバーレイ (クリックスルー・DWM 角丸・対象直下の Z) を管理ウィンドウに敷く
- FR-3.8 非フォーカスウィンドウの半透明化を設定可能 (`unfocused_opacity`、WS_EX_LAYERED + alpha)。アプリ自身が layered を使う窓は触らない。終了・レスキュー時は不透明へ戻す。`toggle-opacity` コマンドでウィンドウ単位の opacity ピン (非フォーカスでも `pinned_opacity` を維持) をトグルできる

### FR-4 ナビゲーションとスクロール
- FR-4.1 フォーカス移動: 左右 Column / Column 内上下 Tile。左右の端では停止 (ラップしない)。上下の端ではさらに押すと Workspace 切替へ続く (FR-5.4)
- FR-4.2 フォーカス先 Column が Viewport 外なら、その Column 全体が見える最小移動量で `offset_x` を自動調整する
- FR-4.3 明示的スクロール操作 (Viewport を1 Column / 半画面ぶん左右へ)
- FR-4.4 Column の並べ替え (フォーカス Column を左右へ移動)
- FR-4.5 Tile の Column 間移動 (右隣へ押し出して独立 / 右隣を取り込んで縦スタック化)。キーは Alt+Shift+Period / Comma (J/K は Workspace 移動に使用)
- FR-4.6 maximize-column トグル: フォーカス Column を一時的に Viewport 全幅へ。解除で元の幅へ復帰
- FR-4.7 fullscreen トグル: フォーカスウィンドウをモニタ全面 (タスクバー含む) へ
- FR-4.8 アニメーション: レイアウト変化 (スクロール・列の詰め・挿入) を各ウィンドウ Rect の約 180ms / ease-out 補間で滑らかに反映する (60fps 保証はしない)。設定で無効化・時間調整可能 (Phase 4)
- FR-4.9 フローティングの切替 (`toggle-floating`): 前面のタイルをレイアウトから外し、元の大きさ (作業領域の 8 割まで) で作業領域中央に最前面 (TOPMOST) で置く。以後は WM が位置を管理しない。管理外のウィンドウ (フロート化した窓・ダイアログ・ルールでフロートにした窓) が前面のときは逆にタイルとして取り込む。終了・レスキュー時は WM が付けた最前面指定を外す。フロート窓にもタイルと同じ枠色・太枠・非フォーカス時の半透明を適用し、前面のフロート窓がいる間はタイル側を非フォーカス表示にする。フロート窓が前面のとき Alt+Shift+H/J/K/L (move-column / move-window) はレイアウトではなくその窓を作業領域の 1/20 ずつ動かし、Alt+H / Alt+L (focus left/right) はタイルではなくその方向で最も近いフロート窓へフォーカスを移し (なければ何もしない)、Alt+J / Alt+K (focus down/up) はフロート窓にフォーカスを残したままワークスペースを切り替える (完全に画面外へは出さない)。ダイアログ・設定ルールで float にした窓など WM が浮かせたわけではないフロート窓 (可視・キャプション付き・ツールウィンドウ以外) にも同じ枠色・太枠・半透明・キー移動を適用する (位置・大きさは変えない)。WM が把握しているフロート窓 (toggle-floating・ダイアログ・ルールの float) はすべて最前面に保ってタイルの下へ沈まないようにし、フロートでなくなったとき・WM 終了時には WM が付けた最前面指定を外す。アプリが最前面指定を落としたら前面窓の変更時に付け直す
- FR-4.10 フローティングとタイルの間のフォーカス切替 (`focus-floating`): タイルからは最後に前面だったフロート窓へ、それ以外からはタイル側のフォーカスへ移る
- FR-4.11 Overview (`toggle-overview`、Alt+O): 全モニターの全 Workspace を縮小して一覧する (niri の Overview 相当)。実ウィンドウは縮小できないため DWM サムネイル (`DwmRegisterThumbnail`) による生きた縮小画像を、全モニターを覆う最前面の自前ウィンドウへ貼って描く (実ウィンドウは元の位置のまま背後に隠れる)。各モニターの Workspace は縦に積み、active を作業領域の中央に置く (上下の Workspace が行として見える。末尾の空 Workspace も含む)。縮小率は設定 `overview_zoom` (デフォルト 0.5、0.1〜0.9)。開閉は縮小率を 1.0 ⇔ `overview_zoom` で補間するアニメーション (`anim_ms`、0 で即時) で、zoom 1.0 のシーンは通常の配置と一致する。Overview 中も既存のキー (focus / workspace / move-column 等) は有効で、絵が追従する。ただし前面化は保留し、閉じるときにフォーカス中のウィンドウへ適用する。Esc / Enter / 空き領域のクリックで閉じ、ウィンドウをクリックするとそれをフォーカス、Workspace の行をクリックするとその Workspace へ切り替えて閉じる。フロート窓はタイルの手前に縮小表示する。開き切って止まっている間は、各サムネイルのすぐ上にウィンドウタイトルを出す (上が他のサムネイルに重なるときは左上の内側。小さすぎて収まらないものは省く)。状態 JSON に `overview` を含める
- FR-4.12 ウィンドウ切替 (Overview の絞り込み検索): Overview 中に文字を打つと、タイトルと exe 名に対する部分列一致 (大文字小文字を区別しない。空白区切りの語はすべて一致) で窓を絞り込む。合わない窓のサムネイルは薄く描き、最も合う窓を選ぶ (State のフォーカスを動かすので、画面外の列・他の Workspace の窓も Overview 上に出てくる)。同点は画面上の並び順 (今のモニター → 今の Workspace → 列の左から)。Tab / ↓ / Ctrl+N で次、Shift+Tab / ↑ / Ctrl+P で前の候補、Backspace で 1 文字消す、Enter で決定して閉じる。検索中の Esc は検索をやめて検索前のフォーカスへ戻し (クエリを消し切ったときも同じ)、検索していない Esc は閉じる。入力欄は検索を始めたモニターの上端中央に出す。検索は英数字で行う (Overview ウィンドウの IME は切り離す)

### FR-5 マルチモニタ・Workspace
- FR-5.1 モニタごとに独立した Strip を持つ。ウィンドウのモニタ間移動コマンドを提供する
- FR-5.2 モニタの接続/切断 (`WM_DISPLAYCHANGE`) で、消えたモニタの Column を他モニタの Strip 末尾へ退避する
- FR-5.3 Per-Monitor DPI v2 対応 (マニフェストで宣言)。座標計算は物理ピクセルで統一する
- FR-5.5 作業領域の変更 (解像度・タスクバー) に WM_DISPLAYCHANGE / WM_SETTINGCHANGE で追従して relayout する。AppBar 登録しないバー (Zebar 等) のために画面余白 (`margin = [上,右,下,左]`) を設定できる
- FR-5.4 モニタごとに複数 Workspace を縦に持つ (niri の動的モデル、v2 から前倒し):
  - 末尾に常に空の Workspace が 1 つあり、空になった中間 Workspace は自動消滅する
  - Alt+Shift+J/K でフォーカスウィンドウを下/上の Workspace へ移動 (フォーカス追従、下端では動的作成)
  - Alt+U/I で Workspace 切替。切替・移動は縦スライドのアニメーション
  - `workspace <n> [<monitor>]` で番号を指定して直接切り替える (キーバインド・ジェスチャ・IPC 共通)。番号・モニターとも 1 始まり (状態 JSON の添字 + 1)。モニターはモニター並び (左→右) の番号で、指定するとそのモニターをアクティブにする。末尾の空より大きい番号は末尾の空へ移る。存在しないモニターは何もしない (IPC はエラーを返す)。切替は縦スライドで目的の Workspace へ一度に移る。Overview 中も有効

### FR-6 入力・操作系
- FR-6.1 グローバルホットキーは原則 `RegisterHotKey` で登録する。低レベルフック (`WH_KEYBOARD_LL` / `WH_MOUSE_LL`) は AV 誤検知・遅延リスクがあるため、必要なときだけ登録する: キーボードフックは無変換を含むバインドがあるとき (または `mouse_scroll_focus`)、マウスフックは `mouse_scroll_focus` のときのみ
- FR-6.2 デフォルトの modifier は `Alt`。設定の `[vars]` の `mod` (キー中の `$mod`) で変更でき、デフォルトのバインドすべてが追従する。`mod = "muhenkan"` で無変換を修飾キーにできる (単打は IME へ再送)。デフォルトとのマージは展開後のキーの組み合わせ単位
- FR-6.3 全キーバインドは設定ファイルで再定義可能 (`"none"` で無効化。`$name` による変数展開に対応)
- FR-6.4 既知の制約 (ドキュメントに明記する):
  - 非昇格プロセスの `RegisterHotKey` は、管理者権限ウィンドウがフォアグラウンドの間は発火しない (UIPI)
  - Alt+Shift 系バインドは Windows のキーボードレイアウト切替 (Alt+Shift) と衝突し得る。切替ホットキーの無効化手順を README で案内する
- FR-6.5 タッチパッドの 3 本指スワイプ (Precision Touchpad) に任意コマンドを割当可能
  - Raw Input (HID Usage 0x0D:0x05) を直接解析し、OS のジェスチャ設定に依存しない
  - 設定 `[gestures]` の `swipe3-up/down/left/right` (値はキーバインドと同じコマンド構文)。未設定なら Raw Input を購読しない
  - 制約: OS 側の 3 本指ジェスチャ設定と併用すると二重反応するため、OS 側を「なし」にする手順を README で案内する

### FR-7 設定・IPC
- FR-7.1 設定ファイル: TOML。場所は `%USERPROFILE%\.config\emakiwm\config.toml`
- FR-7.2 設定ファイルのホットリロード (リロードコマンド)。キーバインド・ジェスチャも再起動なしで反映する
- FR-7.3 名前付きパイプによる IPC サーバーを持ち、CLI (`emakiwmc`) から全操作・状態取得 (JSON) ができる。外部ランチャー向けに、管理中の窓の一覧 (`windows`: hwnd・タイトル・exe 名・置き場所) と、hwnd を指定したフォーカス (`focus-window <hwnd>`。Overview 中なら閉じる) を持つ。ステータスバーからの操作向けに、番号指定のワークスペース切替 (`workspace <n> [<monitor>]`、FR-5.4) を持つ
- FR-7.4 状態取得 API はステータスバー連携 (Zebar / yasb 等) を想定した購読 (subscribe) モードを持つ
- FR-7.5 webview 系バー (Zebar) 向けに WebSocket (`ws_port`、localhost のみ) でも購読と同じ state JSON を配信する。ブラウザ上の外部サイトから読まれないよう Origin がループバック以外の http(s) の接続は拒否する。サンプルウィジェットを examples/zebar/ に同梱

## 4. 非機能要件

- NFR-1 操作レイテンシ: キー入力から配置完了まで 50ms 以内 (アニメーション除く)
- NFR-2 アイドル時 CPU 使用率 ≈ 0% (ポーリング禁止、完全イベント駆動)
- NFR-3 メモリ常駐 50MB 以下
- NFR-4 クラッシュ耐性: panic ハンドラで FR-1.5 のウィンドウ復元を必ず実行する。強制終了に備え FR-1.6 の永続化 + `--restore` も提供する
- NFR-5 実行ファイル単体で動作する (emakiwm.exe + emakiwmc.exe)。配置・PATH・自動起動の登録は任意のインストーラ (emakiwm-setup.exe) で行える
- NFR-6 ログ: `tracing` クレートで構造化ログ。`--verbose` でイベントダンプ

## 5. アーキテクチャ

```
┌──────────────────────────────────────────────────────────────┐
│ emakiwm.exe                                                  │
│                                                              │
│  [フックスレッド] events.rs (メッセージループを持つ)           │
│   ├ SetWinEventHook (出現・消滅・前面化・最小化・移動終了など) │
│   ├ RegisterHotKey / 無変換バインド用 WH_KEYBOARD_LL           │
│   ├ 不可視ウィンドウ: WM_DISPLAYCHANGE・タスクトレイ・          │
│   │   タッチパッド Raw Input                                  │
│   └ overview ウィンドウ (入力を受けるのでこのスレッドが所有)    │
│        ↓ WmEvent を mpsc チャネルへ送信                       │
│  [Core スレッド] wm.rs の Runtime                              │
│   ├ emakiwm_core::state::State  ← 論理状態と状態遷移 (純粋関数) │
│   │     モニター → ワークスペース (Stack) → Strip → Column     │
│   │     フォーカス・フロート窓・fullscreen                     │
│   ├ 配置とアニメーション (visual → targets の補間、DeferWindowPos)│
│   ├ 実サイズの読み戻し (最小サイズ制約・DPI 変更)               │
│   ├ cloak.rs / decor.rs / floats.rs (隠蔽・枠と半透明・フロート) │
│   └ ovctl.rs (overview の開閉と DWM サムネイルの更新)           │
│  [IPC スレッド] 名前付きパイプ \\.\pipe\emakiwm (接続ごとに 1 本)│
│  [WebSocket スレッド] ws_port 設定時のみ (状態の配信)          │
└──────────────────────────────────────────────────────────────┘
   emakiwmc.exe (CLI) ──コマンド / JSON──▶ IPC
```

- 状態遷移は `emakiwm-core` の `State` が持ち、Linux の `cargo test` で検証する。Core スレッドは OS への問い合わせ結果を `State` に渡し、戻り値 (前面化すべきウィンドウ等) に従って Win32 の副作用を実行するだけにする。
- 1 回のループの副作用の順序は `wm.rs` 冒頭のコメントに記載する (cloak と TOOLWINDOW の順序など、入れ替えると壊れるものがあるため)。
- 終了時の復元 (`restore.rs` の `restore_all`) は panic フックと Ctrl ハンドラ (別スレッド) からも呼ばれる。触る状態は static に置き、この経路に新しいロックを足さない。

### 5.1 状態モデル (emakiwm-core)

```rust
struct State {
    monitors: Vec<Monitor>,
    active_monitor: usize,
    focused: Option<WindowId>,        // タイル側のフォーカス
    fullscreen: Option<WindowId>,
    floating: Vec<WindowId>,          // toggle-floating で浮かせた窓
    passive_floats: Vec<WindowId>,    // ダイアログ・ルールで float の窓
    // float_active / float_focus: 前面・最後に前面だったフロート窓
}
struct Monitor {
    hmonitor: isize,
    work: Rect,           // margin 適用後の作業領域 (物理 px)
    monitor: Rect,        // モニター全面 (fullscreen 用)
    viewport_w: i32,
    stack: Stack,         // 縦に並ぶワークスペース列 (FR-5.4)
}
struct Stack { strips: Vec<Strip>, active: usize }  // 末尾に常に空の Strip が 1 つ
struct Strip {
    columns: Vec<Column>,
    offset_x: i32,        // Viewport 左端の Strip 座標
    last_focused: Option<WindowId>,
}
struct Column {
    x: i32,               // Strip 座標
    width: i32,           // px。viewport 幅が変わると比率を保って引き直す
    tiles: Vec<WindowId>,
    active_tile: usize,
    saved_width: Option<i32>,  // maximize 中の元の幅
}
```

HWND は `WindowId(u64)` として抽象化し、復元 Rect・不可視フレーム・cloak / 半透明の実状態などの Win32 固有の情報は shell 側 (`crates/emakiwm`) が持つ。

### 5.2 主要 Win32 API

| 目的 | API |
|------|-----|
| ウィンドウ列挙 | `EnumWindows`, `IsWindowVisible`, `GetWindowLongPtrW` |
| イベント購読 | `SetWinEventHook` (WINEVENT_OUTOFCONTEXT) |
| 配置 | `BeginDeferWindowPos` / `DeferWindowPos` / `EndDeferWindowPos` |
| 実フレーム取得 | `DwmGetWindowAttribute(DWMWA_EXTENDED_FRAME_BOUNDS)` ※下記 8.2 |
| cloak | 非公開シェル COM `IApplicationView::SetCloak` + `WS_EX_TOOLWINDOW` (FR-3.3。`DWMWA_CLOAK` は他プロセスに使えない) |
| フォーカス | `SetForegroundWindow` + `AllowSetForegroundWindow` 対策 |
| モニタ | `EnumDisplayMonitors`, `GetMonitorInfoW`, `GetDpiForMonitor` |
| ホットキー | `RegisterHotKey` |

## 6. レイアウトアルゴリズム

```
project(workspace, work_area):
  visible = work_area.width
  for col in columns:
    screen_x = col.x - offset_x + work_area.left + gap調整
    if col が [offset_x, offset_x + visible] と交差:
      col 内の各 tile を縦等分割して DeferWindowPos に積む
    else:
      隠蔽方式に応じて offscreen 移動 or cloak
focus_follow(col):
  if col.x < offset_x:                 offset_x = col.x
  elif col.right > offset_x + visible: offset_x = col.right - visible
```

- 挿入: `columns.insert(focused_idx + 1, new_col)`、以降の Column の x を new_col.width ぶん右へシフト
- 削除: 逆操作。offset_x が末尾を超えたらクランプ

## 7. デフォルトキーバインド

| キー | 動作 |
|------|------|
| Alt+H / Alt+L | 左 / 右の Column へフォーカス |
| Alt+J / Alt+K | Column 内 下 / 上の Tile へフォーカス (端ではさらに Workspace 切替) |
| Alt+Shift+H / L | Column を左 / 右へ移動 |
| Alt+Shift+J / K | ウィンドウを下 / 上の Workspace へ移動 (下端で動的作成) |
| Alt+U / Alt+I | Workspace を下 / 上へ切替 |
| Alt+Shift+Period / Comma | Tile を隣 Column へ押し出し / 取り込み |
| Alt+R | Column 幅プリセットをサイクル (1/3 → 1/2 → 2/3) |
| Alt+F | maximize-column トグル |
| Alt+Shift+F | fullscreen トグル |
| Alt+Comma / Period | Viewport を左 / 右へスクロール |
| Alt+Shift+Space | フォーカスウィンドウのフローティング ⇔ タイルを切替 |
| Alt+Space | フローティングウィンドウとタイルの間でフォーカスを切替 |
| Alt+O | Overview (全 Workspace の縮小一覧) を開閉 |
| (Overview 中に文字入力) | 窓をタイトル・exe 名で絞り込み (FR-4.12) |
| Alt+Shift+Q | フォーカスウィンドウを閉じる |
| Alt+Shift+E | WM 終了 (全ウィンドウ復元) |

## 8. 既知の罠・エッジケース (実装時必読)

1. **自己発生イベントのループ**: 自分の SetWindowPos が EVENT_OBJECT_LOCATIONCHANGE 等を発火させる。配置中フラグ + HWND ごとの「期待 Rect」を持ち、一致するイベントは無視する
2. **不可視フレーム**: Win10/11 のウィンドウは `GetWindowRect` に影付き不可視ボーダーを含む。`DWMWA_EXTENDED_FRAME_BOUNDS` との差分をオフセットとして補正しないと gap がガタつく
3. **UWP / ApplicationFrameWindow**: 起動直後は cloaked で、後から実体化する。EVENT_OBJECT_UNCLOAKED も監視する
4. **最小サイズ制約**: 要求幅より大きくなるウィンドウ (例: 一部 Electron アプリ) は隣と重なる。実サイズを読み戻して Strip 上の論理幅を更新する
5. **SetForegroundWindow 制限**: フォアグラウンドロックにより失敗することがある。`keybd_event` での Alt 空打ちワークアラウンド等は最終手段とし、まず AttachThreadInput を検討
6. **DPI 混在**: モニタ間でウィンドウを移動すると WM_DPICHANGED で自動リサイズが走る。移動→配置を 2 段階に分ける
7. **Explorer 再起動**: タスクバー再生成で work_area が変わる。WM_SETTINGCHANGE / WM_DISPLAYCHANGE で再計算
8. **アニメーション中の新イベント**: 進行中の補間は中断し、最新ターゲットへ向け直す (キューに溜めない)

## 9. 実装フェーズ計画 (Claude Code 向け)

各フェーズは独立にビルド・動作確認可能であること。受入条件を満たしてから次へ進む。

### Phase 0: 骨組み
- cargo workspace: `crates/emakiwm` (本体 bin) / `crates/emakiwmc` (CLI bin、空スケルトン) / `crates/emakiwm-core` (純粋ロジック lib。※ crate 名 `core` は Rust 組み込みクレートと衝突するため不可)
- windows crate (0.62) セットアップ、tracing 導入
- Per-Monitor v2 DPI マニフェスト埋め込み (`embed-manifest`)。これがないと dry-run の座標出力が DPI 仮想化で狂うため Phase 0 で行う (FR-5.3 の前倒し)
- 管理対象判定は純粋関数として emakiwm-core に実装し単体テストを付ける: `WindowInfo { style, ex_style, cloaked, has_owner, ... } -> Decision { Manage | Float(理由) | Ignore(理由) }`
- `emakiwm --dry-run`: 全トップレベルウィンドウの hwnd / exe / class / title / 判定+理由 / 昇格状態 (FR-2.3) を表出力する。`GetWindowRect` と `DWMWA_EXTENDED_FRAME_BOUNDS` の両方を出力し、§8-2 の不可視フレーム差分を先行検証する
- 開発環境: WSL2 + Nix (flake.nix)。`cargo build --target x86_64-pc-windows-gnu` でクロスビルドし、WSL interop で .exe を直接実行して確認する
- 受入: メモ帳 / ブラウザ / UWP 設定アプリ / 管理者 cmd / ツールウィンドウ各種に対し、期待判定 (manage / float / ignore) と dry-run 出力が一致する

### Phase 1: 静的タイリング (スクロールなし)
- 単一モニタ、Strip に Column を並べ、Viewport 内のみ配置 (はみ出しは offscreen)
- WinEventHook で開閉に追従。終了時復元 (FR-1.5)
- 受入: ウィンドウを 5 個開閉しても既存ウィンドウがリサイズされず、終了で全部戻る

### Phase 2: フォーカスナビゲーション + 自動スクロール
- Alt+H/L/J/K、フォーカス追従スクロール (FR-4.2)、EVENT_SYSTEM_FOREGROUND 同期
- 新規ウィンドウへのフォーカス移動 (FR-1.3.1)、スクロールアニメーション (FR-4.8 を Phase 5 から前倒し)
- 受入: 画面外の Column へフォーカスすると Viewport が追従する

### Phase 3: 列操作
- 幅プリセット、Column/Tile 移動、maximize-column、fullscreen、不可視フレーム補正
- 受入: 全デフォルトキーバインドが仕様通り動く

### Phase 4: 設定 + IPC
- TOML 設定、ルール (FR-2.2)、ホットリロード、名前付きパイプ + emakiwmc
- 受入: `emakiwmc state` が JSON を返し、`emakiwmc focus left` が効く

### Phase 5: マルチモニタ + 仕上げ
- 実装済み: 状態永続化 + `--restore` (FR-1.6)、cloak モード (FR-3.3)、subscribe (FR-7.4)、アニメーションの設定化 (Phase 4 で実装)
- 実装済み: モニタ間移動、切断退避 (FR-5.1/5.2)
- 実装済み: DPI 混在 (§8-6) — 100% / 150% の 2 モニタ環境で検証。配置後に実フレームを確認し、アプリが WM_DPICHANGED で上書きした場合は配置し直す
- 受入: 2 モニタ + DPI 混在環境で破綻しない

## 10. テスト戦略

- emakiwm-core クレートの reducer / レイアウト計算は HWND に依存させず、純粋関数として単体テスト (挿入・削除・スクロール・クランプの境界値)
- Win32 層は手動チェックリスト (メモ帳 / ブラウザ / Electron / UWP / 管理者 cmd で各操作)
- CI: `cargo test` + `cargo clippy -- -D warnings` (GitHub Actions, windows-latest)

## 11. 参考プロジェクト

- niri (本家・設計思想): https://github.com/YaLTeR/niri
- komorebi (Win32 オーバーレイ型WM、ライセンスは PolyForm Non-Commercial): https://github.com/LGUG2Z/komorebi
- GlazeWM (MIT、Rust 実装の参考に可): https://github.com/glzr-io/glazewm
- OpenNiri-Windows (同コンセプトの先行例): https://github.com/AdEx-Partners-DE/OpenNiri-Windows
- PaperWM (スクロール型の元祖): https://github.com/paperwm/PaperWM
- windows-rs: https://github.com/microsoft/windows-rs
