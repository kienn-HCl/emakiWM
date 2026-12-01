//! Overview (全ワークスペースの縮小一覧、FR-4.11) の表示。
//!
//! 他アプリのウィンドウは実際には縮小できないため、DWM サムネイル
//! (`DwmRegisterThumbnail`) を使う。自前の全画面ポップアップに各ウィンドウの
//! ライブな縮小画像を貼り、実ウィンドウは元の位置に置いたままその背後に隠す。
//!
//! スレッド構成:
//! - ウィンドウはフックスレッドで作る ([`create_window`])。マウス・キー入力を
//!   受けるにはメッセージポンプを持つスレッドの所有でなければならないため。
//!   入力は `WmEvent` として Core スレッドへ送るだけで、状態は触らない。
//! - 表示・更新・非表示は Core スレッドから呼ぶ ([`show`] / [`update`] / [`hide`])。
//!   同一プロセス内の別スレッド所有ウィンドウへの SetWindowPos / DWM 呼び出しは可能。
//!   ただし SetWindowPos 等は所有スレッドへ同期メッセージを送るため、
//!   ウィンドウ呼び出しの間は WM_PAINT 側と共有するロックを保持してはならない。
//!
//! サムネイルは DWM がウィンドウ自身の描画の上に合成するので、背景・行・
//! ハイライトの輪は WM_PAINT で描き、輪はサムネイルの外側へはみ出させる。
//!
//! 絞り込み検索 (FR-4.12): 文字入力は `WM_CHAR` で受けて Core へ送る。検索欄は
//! サムネイルに隠されないよう、Overview が所有する別ウィンドウ ([`set_search`]) に描く。

use std::sync::atomic::{AtomicI32, AtomicIsize, Ordering};
use std::sync::Mutex;

use emakiwm_core::layout::Rect;
use emakiwm_core::overview::{intersect, Crop};
use emakiwm_core::switcher::Key;
use windows::core::{w, BOOL};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmRegisterThumbnail, DwmUnregisterThumbnail, DwmUpdateThumbnailProperties,
    DWM_THUMBNAIL_PROPERTIES, DWM_TNP_OPACITY, DWM_TNP_RECTDESTINATION, DWM_TNP_RECTSOURCE,
    DWM_TNP_SOURCECLIENTAREAONLY, DWM_TNP_VISIBLE,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateFontW, CreateSolidBrush,
    DeleteDC, DeleteObject, DrawTextW, EndPaint, FillRect, InvalidateRect, MonitorFromPoint,
    SelectObject, SetBkMode, SetTextColor, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET,
    DT_CALCRECT, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_RIGHT, DT_SINGLELINE, DT_VCENTER,
    FW_NORMAL, MONITOR_DEFAULTTONEAREST, OUT_DEFAULT_PRECIS, PAINTSTRUCT, SRCCOPY, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::Ime::{ImmAssociateContext, HIMC};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, VIRTUAL_KEY, VK_BACK, VK_DOWN, VK_ESCAPE, VK_RETURN, VK_SHIFT, VK_TAB, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, GetWindowRect, LoadCursorW, RegisterClassW,
    SetLayeredWindowAttributes, SetWindowPos, ShowWindow, HTTRANSPARENT, HWND_TOPMOST, IDC_ARROW,
    LWA_COLORKEY, MA_NOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SW_HIDE,
    WM_CHAR, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_NCHITTEST, WM_PAINT,
    WM_SYSCHAR, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT, WS_POPUP,
};

use crate::events::{self, WmEvent};

/// 背景色 (COLORREF 0x00BBGGRR)。
const BACKDROP: u32 = 0x0020_2020;
/// ワークスペース行の色。active はわずかに明るくする。
const ROW_COLOR: u32 = 0x002A_2A2A;
const ROW_ACTIVE_COLOR: u32 = 0x0036_3636;
/// フォーカス枠の輪の太さ (px)。
const RING_THICKNESS: i32 = 4;
/// focused の枠色が未設定のときの輪の色 (#4c8bf5)。
pub const DEFAULT_RING: u32 = 0x00F5_8B4C;

/// 検索欄の背景色・文字色・件数表示の文字色。
const SEARCH_BG: u32 = 0x0030_3030;
const SEARCH_TEXT: u32 = 0x00F0_F0F0;
const SEARCH_DIM_TEXT: u32 = 0x00A0_A0A0;

/// タイトルの札のウィンドウの透過色 (この色の部分は見えずクリックも素通りする)。
const LABEL_KEY: u32 = 0x00FF_00FF;
/// 札の背景色・文字色。
const LABEL_BG: u32 = 0x0018_1818;
const LABEL_TEXT: u32 = 0x00F0_F0F0;

/// 作成済みの Overview ウィンドウ。0 = 未作成。
static HWND_OVERVIEW: AtomicIsize = AtomicIsize::new(0);
/// 作成済みのタイトルの札のウィンドウ (Overview が所有)。0 = 未作成。
static HWND_LABELS: AtomicIsize = AtomicIsize::new(0);
/// 作成済みの検索欄ウィンドウ (Overview が所有)。0 = 未作成。
static HWND_SEARCH: AtomicIsize = AtomicIsize::new(0);
/// ウィンドウ左上のスクリーン座標 (クライアント座標への変換用)。
static ORIGIN_X: AtomicI32 = AtomicI32::new(0);
static ORIGIN_Y: AtomicI32 = AtomicI32::new(0);

/// WM_PAINT が描く内容 (スクリーン座標)。Core スレッドが書き、フックスレッドが読む。
#[derive(Default)]
struct Paint {
    /// (矩形, active か)
    rows: Vec<(Rect, bool)>,
    highlight: Option<Rect>,
    ring: u32,
    /// 全サムネイルの描画先 (札の置き場所が他のサムネイルに重なるかの判定用)
    items: Vec<Rect>,
}
static PAINT: Mutex<Paint> = Mutex::new(Paint {
    rows: Vec::new(),
    highlight: None,
    ring: DEFAULT_RING,
    items: Vec::new(),
});

/// 登録済みサムネイル 1 枚。`thumb` が None なら登録に失敗した窓
/// (毎フレーム再試行しないよう記録だけ残す)。
struct Thumb {
    hwnd: u64,
    thumb: Option<isize>,
    /// 不可視リサイズ枠を除いた可視部分のソース矩形 (ウィンドウ左上基準)
    source: RECT,
}
static THUMBS: Mutex<Vec<Thumb>> = Mutex::new(Vec::new());

/// 1 枚ぶんのサムネイル指定。`rect` はクリップ済みのスクリーン座標の描画先、
/// `crop` は元の可視部分のうち描く割合。
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub hwnd: u64,
    pub rect: Rect,
    pub crop: Crop,
    /// 不透明度 (255 = 不透明)。検索で外れた窓は薄くする
    pub opacity: u8,
}

/// Overview ウィンドウを作る。フックスレッド (メッセージポンプを持つスレッド) から呼ぶこと。
pub fn create_window() {
    unsafe {
        let instance = GetModuleHandleW(None).unwrap_or_default();
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wnd_proc),
            hInstance: instance.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: w!("emakiwm_overview"),
            ..Default::default()
        };
        if RegisterClassW(&wc) == 0 {
            tracing::warn!("Overview ウィンドウクラスの登録に失敗しました");
            return;
        }
        // WS_EX_TOOLWINDOW で Alt+Tab・タスクバーから外す。自プロセスのウィンドウなので
        // WM のフィルタ (自プロセス除外) によりタイル・フロートの対象にもならない
        match CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            w!("emakiwm_overview"),
            w!("emakiwm overview"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(instance.into()),
            None,
        ) {
            Ok(h) => {
                HWND_OVERVIEW.store(h.0 as isize, Ordering::SeqCst);
                // 検索は英数字で行う。IME を切り離し、IME がオンのまま開いても
                // 打った文字が未確定文字に溜まらず、そのまま WM_CHAR で届くようにする
                let _ = ImmAssociateContext(h, HIMC::default());
                create_labels_window(instance.into(), h);
                create_search_window(instance.into(), h);
            }
            Err(e) => tracing::warn!("Overview ウィンドウの作成に失敗しました: {e}"),
        }
    }
}

/// 検索欄のウィンドウを作る。Overview が所有する (常にその手前に出る) 別ウィンドウにするのは、
/// Overview 自身に描くと DWM サムネイルがその上に合成されて隠れることがあるため。
/// 前面化はしない (キー入力は Overview ウィンドウが受ける)。
unsafe fn create_search_window(instance: windows::Win32::Foundation::HINSTANCE, owner: HWND) {
    let wc = WNDCLASSW {
        lpfnWndProc: Some(search_proc),
        hInstance: instance,
        hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
        lpszClassName: w!("emakiwm_overview_search"),
        ..Default::default()
    };
    if RegisterClassW(&wc) == 0 {
        tracing::warn!("検索欄ウィンドウクラスの登録に失敗しました");
        return;
    }
    match CreateWindowExW(
        WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
        w!("emakiwm_overview_search"),
        w!("emakiwm overview search"),
        WS_POPUP,
        0,
        0,
        0,
        0,
        Some(owner),
        None,
        Some(instance),
        None,
    ) {
        Ok(h) => HWND_SEARCH.store(h.0 as isize, Ordering::SeqCst),
        Err(e) => tracing::warn!("検索欄ウィンドウの作成に失敗しました: {e}"),
    }
}

/// タイトルの札のウィンドウを作る。Overview と同じ範囲を覆う透明なウィンドウで、
/// 透過色 ([`LABEL_KEY`]) で塗った部分は見えず、クリックも素通りして Overview に届く。
/// 検索欄と同じく、サムネイルに隠されないよう Overview とは別のウィンドウにしている。
unsafe fn create_labels_window(instance: windows::Win32::Foundation::HINSTANCE, owner: HWND) {
    let wc = WNDCLASSW {
        lpfnWndProc: Some(labels_proc),
        hInstance: instance,
        lpszClassName: w!("emakiwm_overview_labels"),
        ..Default::default()
    };
    if RegisterClassW(&wc) == 0 {
        tracing::warn!("タイトル表示ウィンドウクラスの登録に失敗しました");
        return;
    }
    match CreateWindowExW(
        WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED | WS_EX_TRANSPARENT,
        w!("emakiwm_overview_labels"),
        w!("emakiwm overview labels"),
        WS_POPUP,
        0,
        0,
        0,
        0,
        Some(owner),
        None,
        Some(instance),
        None,
    ) {
        Ok(h) => {
            let _ = SetLayeredWindowAttributes(h, COLORREF(LABEL_KEY), 0, LWA_COLORKEY);
            HWND_LABELS.store(h.0 as isize, Ordering::SeqCst);
        }
        Err(e) => tracing::warn!("タイトル表示ウィンドウの作成に失敗しました: {e}"),
    }
}

fn labels_hwnd() -> Option<HWND> {
    let h = HWND_LABELS.load(Ordering::SeqCst);
    (h != 0).then_some(HWND(h as _))
}

/// サムネイル 1 枚ぶんのタイトルの札。
#[derive(Debug, Clone, PartialEq)]
pub struct Label {
    /// サムネイルの描画先 (スクリーン座標)。この左上の内側に札を出す
    pub rect: Rect,
    pub text: String,
    /// 選択中 (輪の付いた) 窓か。札を輪の色で塗る
    pub selected: bool,
}

/// 札の描画内容 (WM_PAINT 用)。Core スレッドが書き、フックスレッドが読む。
static LABELS: Mutex<Vec<Label>> = Mutex::new(Vec::new());

/// 札を出す (`Some`) / 隠す (`None`)。呼び出し側が差分を取り、変化があったときだけ呼ぶこと。
/// [`show`] の後に呼ぶ。Core スレッドから呼ぶ。
pub fn set_labels(labels: Option<&[Label]>) {
    let Some(h) = labels_hwnd() else {
        return;
    };
    let Some(labels) = labels else {
        LABELS.lock().unwrap_or_else(|e| e.into_inner()).clear();
        unsafe {
            let _ = ShowWindow(h, SW_HIDE);
        }
        return;
    };
    *LABELS.lock().unwrap_or_else(|e| e.into_inner()) = labels.to_vec();
    let mut bounds = RECT::default();
    if let Some(ov) = hwnd() {
        unsafe {
            let _ = GetWindowRect(ov, &mut bounds);
        }
    }
    // ロックは WM_PAINT 側と共有するので、ウィンドウ呼び出しの前に手放している。
    // 検索欄のすぐ奥に置く (札が検索欄を隠さないように)
    let after = search_hwnd().unwrap_or(HWND_TOPMOST);
    unsafe {
        let _ = SetWindowPos(
            h,
            Some(after),
            bounds.left,
            bounds.top,
            bounds.right - bounds.left,
            bounds.bottom - bounds.top,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
        let _ = InvalidateRect(Some(h), None, false);
    }
}

unsafe extern "system" fn labels_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            paint_labels(hwnd);
            LRESULT(0)
        }
        // マウスは下の Overview へ通す (WS_EX_TRANSPARENT に加えて念のため)
        WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

/// モニターの拡大率 (96 DPI = 1.0)。取得できなければ 1.0。
fn monitor_scale(x: i32, y: i32) -> f32 {
    unsafe {
        let mon = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST);
        let (mut dx, mut dy) = (0u32, 0u32);
        match GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy) {
            Ok(()) if dx > 0 => dx as f32 / 96.0,
            _ => 1.0,
        }
    }
}

/// UI 用のフォント (Segoe UI) を作る。`px` は文字の高さ (ピクセル)。
fn ui_font(px: i32) -> windows::Win32::Graphics::Gdi::HFONT {
    unsafe {
        CreateFontW(
            -px,
            0,
            0,
            0,
            FW_NORMAL.0 as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            CLEARTYPE_QUALITY,
            0,
            w!("Segoe UI"),
        )
    }
}

/// 札を描く: 全体を透過色で塗り、各サムネイルのすぐ上 (収まらなければ左上の内側) に、
/// 文字幅に合わせた札を置く。サムネイルが小さすぎて札が収まらないものは描かない。
fn paint_labels(hwnd: HWND) {
    let labels = LABELS.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let (ring, items) = {
        let p = PAINT.lock().unwrap_or_else(|e| e.into_inner());
        (p.ring, p.items.clone())
    };
    // 札の色が透過色と同じだと抜けてしまうので 1 だけずらす
    let ring = if ring == LABEL_KEY { ring ^ 1 } else { ring };
    unsafe {
        let mut ps = PAINTSTRUCT::default();
        let hdc = BeginPaint(hwnd, &mut ps);
        let mut win = RECT::default();
        let _ = GetWindowRect(hwnd, &mut win);
        let (cw, ch) = (win.right - win.left, win.bottom - win.top);

        let mem = CreateCompatibleDC(Some(hdc));
        let bmp = CreateCompatibleBitmap(hdc, cw.max(1), ch.max(1));
        let old = SelectObject(mem, bmp.into());
        let fill = |r: RECT, color: u32| {
            let brush = CreateSolidBrush(COLORREF(color));
            FillRect(mem, &r, brush);
            let _ = DeleteObject(brush.into());
        };
        fill(
            RECT {
                left: 0,
                top: 0,
                right: cw,
                bottom: ch,
            },
            LABEL_KEY,
        );
        SetBkMode(mem, TRANSPARENT);
        SetTextColor(mem, COLORREF(LABEL_TEXT));
        // 元のフォントを退避するため、いったん等倍のフォントを選んでおく。
        // 以降はモニターの拡大率が変わったときだけ作り直し、外したフォントは捨てる
        let old_font = SelectObject(mem, ui_font(13).into());
        let mut font_scale = 1.0f32;
        for l in &labels {
            let scale = monitor_scale(l.rect.x + l.rect.w / 2, l.rect.y + l.rect.h / 2);
            let px = |v: f32| (v * scale).round() as i32;
            if scale != font_scale {
                let prev = SelectObject(mem, ui_font(px(13.0)).into());
                let _ = DeleteObject(prev);
                font_scale = scale;
            }
            let (inset, pad, height) = (px(6.0), px(6.0), px(22.0));
            // 上に置くときのサムネイルとの間隔 (選択中の輪にかからないよう、その外側に置く)
            let gap = px(4.0) + RING_THICKNESS;
            if l.rect.w < px(40.0) {
                continue;
            }
            let mut text: Vec<u16> = l.text.encode_utf16().collect();
            let mut measure = RECT::default();
            DrawTextW(
                mem,
                &mut text,
                &mut measure,
                DT_CALCRECT | DT_SINGLELINE | DT_NOPREFIX,
            );
            let text_w = measure.right - measure.left + 2 * pad;
            // 基本はサムネイルのすぐ上 (外側)。他のサムネイルに重なる (列の 2 段目以降など)・
            // ウィンドウの外へ出るときだけ、サムネイルの左上の内側に置く
            let above = Rect {
                x: l.rect.x,
                y: l.rect.y - gap - height,
                w: text_w.min(l.rect.w),
                h: height,
            };
            let fits_above = above.y >= win.top
                && !items
                    .iter()
                    .any(|r| *r != l.rect && intersect(*r, above).is_some());
            let place = if fits_above {
                above
            } else {
                let max_w = l.rect.w - 2 * inset;
                if max_w < px(40.0) || l.rect.h < height + 2 * inset {
                    continue;
                }
                Rect {
                    x: l.rect.x + inset,
                    y: l.rect.y + inset,
                    w: text_w.min(max_w),
                    h: height,
                }
            };
            let (left, top, w) = (place.x - win.left, place.y - win.top, place.w);
            fill(
                RECT {
                    left,
                    top,
                    right: left + w,
                    bottom: top + height,
                },
                if l.selected { ring } else { LABEL_BG },
            );
            let mut text_rect = RECT {
                left: left + pad,
                top,
                right: left + w - pad,
                bottom: top + height,
            };
            DrawTextW(
                mem,
                &mut text,
                &mut text_rect,
                DT_LEFT | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | DT_END_ELLIPSIS,
            );
        }
        let last = SelectObject(mem, old_font);
        let _ = DeleteObject(last);

        let _ = BitBlt(hdc, 0, 0, cw, ch, Some(mem), 0, 0, SRCCOPY);
        SelectObject(mem, old);
        let _ = DeleteObject(bmp.into());
        let _ = DeleteDC(mem);
        let _ = EndPaint(hwnd, &ps);
    }
}

fn hwnd() -> Option<HWND> {
    let h = HWND_OVERVIEW.load(Ordering::SeqCst);
    (h != 0).then_some(HWND(h as _))
}

fn search_hwnd() -> Option<HWND> {
    let h = HWND_SEARCH.load(Ordering::SeqCst);
    (h != 0).then_some(HWND(h as _))
}

/// 検索欄に出す内容。
#[derive(Debug, Clone, PartialEq)]
pub struct SearchView {
    /// 入力中のクエリ
    pub query: String,
    /// 右端に出す件数表示 ("2/5" など)
    pub count: String,
    /// 検索欄を置くモニターの作業領域 (この上端の中央に出す)
    pub work: Rect,
    /// 枠の色 (COLORREF)
    pub ring: u32,
}

/// 検索欄の描画内容 (WM_PAINT 用)。Core スレッドが書き、フックスレッドが読む。
struct SearchPaint {
    query: String,
    count: String,
    ring: u32,
    /// 96 DPI を 1.0 とした拡大率
    scale: f32,
}
static SEARCH: Mutex<Option<SearchPaint>> = Mutex::new(None);

/// 検索欄を出す (`Some`) / 隠す (`None`)。呼び出し側が差分を取り、変化があったときだけ呼ぶこと。
/// Core スレッドから呼ぶ。
pub fn set_search(view: Option<&SearchView>) {
    let Some(h) = search_hwnd() else {
        return;
    };
    let Some(v) = view else {
        *SEARCH.lock().unwrap_or_else(|e| e.into_inner()) = None;
        unsafe {
            let _ = ShowWindow(h, SW_HIDE);
        }
        return;
    };
    let w = v.work;
    let scale = monitor_scale(w.x + w.w / 2, w.y + w.h / 2);
    let px = |v: f32| (v * scale).round() as i32;
    let width = px(560.0).min(w.w - px(32.0)).max(1);
    let height = px(44.0);
    let (x, y) = (w.x + (w.w - width) / 2, w.y + px(24.0));
    *SEARCH.lock().unwrap_or_else(|e| e.into_inner()) = Some(SearchPaint {
        query: v.query.clone(),
        count: v.count.clone(),
        ring: v.ring,
        scale,
    });
    // ロックは WM_PAINT 側と共有するので、ウィンドウ呼び出しの前に手放している
    unsafe {
        let _ = SetWindowPos(
            h,
            Some(HWND_TOPMOST),
            x,
            y,
            width,
            height,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
        let _ = InvalidateRect(Some(h), None, false);
    }
}

unsafe extern "system" fn search_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            paint_search(hwnd);
            LRESULT(0)
        }
        // クリックされても前面化しない (キー入力は Overview ウィンドウに残す)
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

/// 検索欄を描く: 背景・枠・クエリ (左)・件数 (右)。
fn paint_search(hwnd: HWND) {
    let (query, count, ring, scale) = {
        let p = SEARCH.lock().unwrap_or_else(|e| e.into_inner());
        match p.as_ref() {
            Some(p) => (p.query.clone(), p.count.clone(), p.ring, p.scale),
            None => (String::new(), String::new(), DEFAULT_RING, 1.0),
        }
    };
    let px = |v: f32| (v * scale).round() as i32;
    unsafe {
        let mut ps = PAINTSTRUCT::default();
        let hdc = BeginPaint(hwnd, &mut ps);
        let mut win = RECT::default();
        let _ = GetWindowRect(hwnd, &mut win);
        let (cw, ch) = (win.right - win.left, win.bottom - win.top);

        let mem = CreateCompatibleDC(Some(hdc));
        let bmp = CreateCompatibleBitmap(hdc, cw.max(1), ch.max(1));
        let old = SelectObject(mem, bmp.into());
        let fill = |r: RECT, color: u32| {
            let brush = CreateSolidBrush(COLORREF(color));
            FillRect(mem, &r, brush);
            let _ = DeleteObject(brush.into());
        };
        let full = RECT {
            left: 0,
            top: 0,
            right: cw,
            bottom: ch,
        };
        let t = px(2.0).max(1);
        fill(full, ring);
        fill(
            RECT {
                left: t,
                top: t,
                right: cw - t,
                bottom: ch - t,
            },
            SEARCH_BG,
        );

        let font = ui_font(px(18.0));
        let old_font = SelectObject(mem, font.into());
        SetBkMode(mem, TRANSPARENT);
        let pad = px(14.0);
        let mut count_w: Vec<u16> = count.encode_utf16().collect();
        let mut count_rect = RECT {
            left: pad,
            top: 0,
            right: cw - pad,
            bottom: ch,
        };
        SetTextColor(mem, COLORREF(SEARCH_DIM_TEXT));
        DrawTextW(
            mem,
            &mut count_w,
            &mut count_rect,
            DT_RIGHT | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX,
        );
        // クエリは件数表示に重ならない幅に収め、はみ出したら末尾を省略する
        let mut query_w: Vec<u16> = format!("{query}_").encode_utf16().collect();
        let mut query_rect = RECT {
            left: pad,
            top: 0,
            right: cw - pad - px(80.0),
            bottom: ch,
        };
        SetTextColor(mem, COLORREF(SEARCH_TEXT));
        DrawTextW(
            mem,
            &mut query_w,
            &mut query_rect,
            DT_LEFT | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | DT_END_ELLIPSIS,
        );
        SelectObject(mem, old_font);
        let _ = DeleteObject(font.into());

        let _ = BitBlt(hdc, 0, 0, cw, ch, Some(mem), 0, 0, SRCCOPY);
        SelectObject(mem, old);
        let _ = DeleteObject(bmp.into());
        let _ = DeleteDC(mem);
        let _ = EndPaint(hwnd, &ps);
    }
}

/// ウィンドウを `bounds` (全モニターの外接矩形) に合わせる。まだ表示しない。
/// 最初のサムネイルを登録してから [`show`] で出すことで、背景だけが一瞬見えるのを避ける。
/// Core スレッドから呼ぶ。
pub fn place(bounds: Rect) {
    let Some(h) = hwnd() else {
        return;
    };
    ORIGIN_X.store(bounds.x, Ordering::SeqCst);
    ORIGIN_Y.store(bounds.y, Ordering::SeqCst);
    unsafe {
        let _ = SetWindowPos(
            h,
            Some(HWND_TOPMOST),
            bounds.x,
            bounds.y,
            bounds.w,
            bounds.h,
            SWP_NOACTIVATE,
        );
    }
}

/// [`place`] 済みのウィンドウを最前面に表示し、キー入力を受けられるよう前面化する。
/// Core スレッドから呼ぶ。
pub fn show() {
    let Some(h) = hwnd() else {
        return;
    };
    unsafe {
        let _ = SetWindowPos(
            h,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW,
        );
    }
    // Esc / Enter を受けるため前面化する (失敗時の迂回は focus_window が持つ)
    crate::wm::focus_window(h.0 as isize);
}

/// 内容を更新する。`items` は奥から手前の順。`rows` は (スクリーン座標の矩形, active か)、
/// `highlight` はフォーカス中の窓の矩形、`ring` はその輪の色 (COLORREF)。
/// 呼び出し側が差分を取り、変化があったときだけ呼ぶこと。
pub fn update(items: &[Item], rows: &[(Rect, bool)], highlight: Option<Rect>, ring: u32) {
    let Some(h) = hwnd() else {
        return;
    };
    let origin = (
        ORIGIN_X.load(Ordering::SeqCst),
        ORIGIN_Y.load(Ordering::SeqCst),
    );
    {
        let mut p = PAINT.lock().unwrap_or_else(|e| e.into_inner());
        p.rows = rows.to_vec();
        p.highlight = highlight;
        p.ring = ring;
        p.items = items.iter().map(|i| i.rect).collect();
    }
    // ロックは WM_PAINT 側と共有するので、ウィンドウ呼び出しの前に手放している
    unsafe {
        let _ = InvalidateRect(Some(h), None, false);
    }

    let mut thumbs = THUMBS.lock().unwrap_or_else(|e| e.into_inner());
    // 未登録の窓が増えた、または手前・奥の順序が変わったら登録し直す
    // (後に登録したものが手前に描かれるため、フロートをタイルの後ろに登録し直す必要がある)
    let known: Vec<u64> = thumbs
        .iter()
        .map(|t| t.hwnd)
        .filter(|x| items.iter().any(|i| i.hwnd == *x))
        .collect();
    let wanted: Vec<u64> = items.iter().map(|i| i.hwnd).collect();
    if known != wanted {
        unregister_all(&mut thumbs);
        for it in items {
            thumbs.push(register(h, it.hwnd));
        }
    }
    for t in thumbs.iter() {
        let Some(id) = t.thumb else { continue };
        let item = items.iter().find(|i| i.hwnd == t.hwnd);
        let props = match item {
            Some(it) => {
                let (sw, sh) = (
                    (t.source.right - t.source.left) as f32,
                    (t.source.bottom - t.source.top) as f32,
                );
                let at = |base: i32, size: f32, frac: f32| base + (size * frac).round() as i32;
                DWM_THUMBNAIL_PROPERTIES {
                    dwFlags: DWM_TNP_RECTDESTINATION
                        | DWM_TNP_RECTSOURCE
                        | DWM_TNP_VISIBLE
                        | DWM_TNP_OPACITY
                        | DWM_TNP_SOURCECLIENTAREAONLY,
                    rcDestination: RECT {
                        left: it.rect.x - origin.0,
                        top: it.rect.y - origin.1,
                        right: it.rect.x + it.rect.w - origin.0,
                        bottom: it.rect.y + it.rect.h - origin.1,
                    },
                    rcSource: RECT {
                        left: at(t.source.left, sw, it.crop.left),
                        top: at(t.source.top, sh, it.crop.top),
                        right: at(t.source.left, sw, it.crop.right),
                        bottom: at(t.source.top, sh, it.crop.bottom),
                    },
                    opacity: it.opacity,
                    fVisible: BOOL(1),
                    fSourceClientAreaOnly: BOOL(0),
                }
            }
            // 画面外へ出た窓は登録を残したまま隠す (再登録の連発を避ける)
            None => DWM_THUMBNAIL_PROPERTIES {
                dwFlags: DWM_TNP_VISIBLE,
                fVisible: BOOL(0),
                ..Default::default()
            },
        };
        if let Err(e) = unsafe { DwmUpdateThumbnailProperties(id, &props) } {
            tracing::debug!("DwmUpdateThumbnailProperties({:#x}) failed: {e}", t.hwnd);
        }
    }
}

/// サムネイルを登録する。失敗 (窓が消えた直後など) は debug ログのみで続行する。
fn register(dest: HWND, src: u64) -> Thumb {
    let src_hwnd = HWND(src as _);
    let thumb = match unsafe { DwmRegisterThumbnail(dest, src_hwnd) } {
        Ok(id) => Some(id),
        Err(e) => {
            tracing::debug!("DwmRegisterThumbnail({src:#x}) failed: {e}");
            None
        }
    };
    // 不可視リサイズ枠 (§8-2) を除いた可視部分をソースにする
    let mut win = RECT::default();
    let ok = unsafe { GetWindowRect(src_hwnd, &mut win).is_ok() };
    let (w, h) = (win.right - win.left, win.bottom - win.top);
    let source = match (ok, crate::wm::measure_border(src as isize)) {
        (true, Some((l, t, r, b))) => RECT {
            left: l,
            top: t,
            right: w - r,
            bottom: h - b,
        },
        _ => RECT {
            left: 0,
            top: 0,
            right: w,
            bottom: h,
        },
    };
    Thumb {
        hwnd: src,
        thumb,
        source,
    }
}

fn unregister_all(thumbs: &mut Vec<Thumb>) {
    for t in thumbs.drain(..) {
        if let Some(id) = t.thumb {
            let _ = unsafe { DwmUnregisterThumbnail(id) };
        }
    }
}

/// サムネイルを全て解除してウィンドウを隠す。Core スレッドから呼ぶ。
pub fn hide() {
    set_search(None);
    set_labels(None);
    unregister_all(&mut THUMBS.lock().unwrap_or_else(|e| e.into_inner()));
    if let Some(h) = hwnd() {
        unsafe {
            let _ = ShowWindow(h, SW_HIDE);
        }
    }
    let mut p = PAINT.lock().unwrap_or_else(|e| e.into_inner());
    p.rows.clear();
    p.highlight = None;
    p.items.clear();
}

fn send(ev: WmEvent) {
    if let Some(tx) = events::sender() {
        let _ = tx.send(ev);
    }
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            paint(hwnd);
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            // lParam は (符号付き) クライアント座標。Core にはスクリーン座標で渡す
            let x = (lp.0 & 0xFFFF) as u16 as i16 as i32;
            let y = ((lp.0 >> 16) & 0xFFFF) as u16 as i16 as i32;
            send(WmEvent::OverviewClick(
                x + ORIGIN_X.load(Ordering::SeqCst),
                y + ORIGIN_Y.load(Ordering::SeqCst),
            ));
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let shift = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
            let ev = match VIRTUAL_KEY(wp.0 as u16) {
                VK_RETURN => WmEvent::OverviewClose,
                VK_ESCAPE => WmEvent::OverviewKey(Key::Escape),
                VK_BACK => WmEvent::OverviewKey(Key::Backspace),
                VK_TAB if shift => WmEvent::OverviewKey(Key::Prev),
                VK_TAB | VK_DOWN => WmEvent::OverviewKey(Key::Next),
                VK_UP => WmEvent::OverviewKey(Key::Prev),
                _ => return unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
            };
            send(ev);
            LRESULT(0)
        }
        // 文字入力 (TranslateMessage が WM_KEYDOWN から作る)。制御文字のうち
        // Ctrl+N / Ctrl+P だけを候補の移動に使い、他 (Backspace・Tab・Enter・Esc が
        // 生む 0x08 等) は WM_KEYDOWN 側で処理済みなので捨てる
        WM_CHAR => {
            let key = match wp.0 as u32 {
                0x0E => Some(Key::Next),
                0x10 => Some(Key::Prev),
                c if c >= 0x20 && c != 0x7F => char::from_u32(c).map(Key::Char),
                _ => None,
            };
            if let Some(k) = key {
                send(WmEvent::OverviewKey(k));
            }
            LRESULT(0)
        }
        // 割り当てのない Alt+文字 から TranslateMessage が作る。DefWindowProc に渡すと
        // メニューのアクセスキーが見つからずビープが鳴るので捨てる
        WM_SYSCHAR => LRESULT(0),
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

/// 背景・ワークスペース行・ハイライトの輪を、ちらつかないようメモリ DC へ描いて転送する。
fn paint(hwnd: HWND) {
    // 描画内容はロックの中で複製して手放す (描画中に Core スレッドを待たせない)
    let (rows, highlight, ring) = {
        let p = PAINT.lock().unwrap_or_else(|e| e.into_inner());
        (p.rows.clone(), p.highlight, p.ring)
    };
    let (ox, oy) = (
        ORIGIN_X.load(Ordering::SeqCst),
        ORIGIN_Y.load(Ordering::SeqCst),
    );
    unsafe {
        let mut ps = PAINTSTRUCT::default();
        let hdc = BeginPaint(hwnd, &mut ps);
        let mut client = RECT::default();
        let _ = GetWindowRect(hwnd, &mut client);
        let (cw, ch) = (client.right - client.left, client.bottom - client.top);

        let mem = CreateCompatibleDC(Some(hdc));
        let bmp = CreateCompatibleBitmap(hdc, cw.max(1), ch.max(1));
        let old = SelectObject(mem, bmp.into());

        let fill = |r: RECT, color: u32| {
            let brush = CreateSolidBrush(COLORREF(color));
            FillRect(mem, &r, brush);
            let _ = DeleteObject(brush.into());
        };
        let to_rect = |r: Rect| RECT {
            left: r.x - ox,
            top: r.y - oy,
            right: r.x + r.w - ox,
            bottom: r.y + r.h - oy,
        };
        fill(
            RECT {
                left: 0,
                top: 0,
                right: cw,
                bottom: ch,
            },
            BACKDROP,
        );
        for (r, active) in &rows {
            fill(
                to_rect(*r),
                if *active { ROW_ACTIVE_COLOR } else { ROW_COLOR },
            );
        }
        if let Some(r) = highlight {
            // サムネイルの外側にリングを描く (サムネイルは DWM がこの上に合成する)
            let t = RING_THICKNESS;
            let o = to_rect(Rect {
                x: r.x - t,
                y: r.y - t,
                w: r.w + 2 * t,
                h: r.h + 2 * t,
            });
            let i = to_rect(r);
            for edge in [
                RECT { bottom: i.top, ..o },
                RECT { top: i.bottom, ..o },
                RECT {
                    top: i.top,
                    bottom: i.bottom,
                    right: i.left,
                    ..o
                },
                RECT {
                    top: i.top,
                    bottom: i.bottom,
                    left: i.right,
                    ..o
                },
            ] {
                fill(edge, ring);
            }
        }

        let _ = BitBlt(hdc, 0, 0, cw, ch, Some(mem), 0, 0, SRCCOPY);
        SelectObject(mem, old);
        let _ = DeleteObject(bmp.into());
        let _ = DeleteDC(mem);
        let _ = EndPaint(hwnd, &ps);
    }
}
