//! ウィンドウ切替 (Overview の絞り込み検索・IPC の `windows`) の純粋ロジック。
//!
//! - [`windows_in_order`] は管理中の窓を「画面上の並び順」で列挙する。検索の同点時の順序と
//!   IPC の一覧の順序はこれに従う (今のモニター → 今のワークスペース → 列の左から)
//! - [`rank`] はクエリに合う窓を合う度合いの高い順に返す。fzf 風の部分列一致で、
//!   大文字小文字は区別しない。空白で区切った語はすべて一致する必要がある
//!
//! タイトル・exe 名の取得は Win32 層が行い、ここには文字列だけを渡す。

use crate::layout::WindowId;
use crate::state::State;

/// 窓の置き場所。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    /// タイル。添字はいずれも 0 始まり
    Tile {
        monitor: usize,
        workspace: usize,
        column: usize,
        tile: usize,
    },
    /// フロート窓 (toggle-floating 済み・受動フロート)
    Float,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Entry {
    pub id: WindowId,
    pub place: Place,
}

/// 管理中の全窓を画面上の並び順で返す。
/// アクティブなモニター → 他のモニター (添字順)。各モニター内はアクティブな
/// ワークスペース → 他 (添字順)。各ワークスペース内は列の左から、列内は上から。
/// 最後にフロート窓を最近前面になった順で並べる。
pub fn windows_in_order(state: &State) -> Vec<Entry> {
    let mut out = Vec::new();
    let active = state.active_monitor;
    let monitors =
        std::iter::once(active).chain((0..state.monitors.len()).filter(|&i| i != active));
    for mi in monitors {
        let stack = &state.monitors[mi].stack;
        let order = std::iter::once(stack.active)
            .chain((0..stack.strips.len()).filter(|&i| i != stack.active));
        for wi in order {
            let Some(strip) = stack.strips.get(wi) else {
                continue;
            };
            for (ci, col) in strip.columns.iter().enumerate() {
                for (ti, &id) in col.tiles.iter().enumerate() {
                    out.push(Entry {
                        id,
                        place: Place::Tile {
                            monitor: mi,
                            workspace: wi,
                            column: ci,
                            tile: ti,
                        },
                    });
                }
            }
        }
    }
    // State::note_float_focus は前面になった窓を末尾へ回すので、逆順が新しい順
    let mut floats: Vec<WindowId> = state.floating.iter().rev().copied().collect();
    floats.extend(state.passive_floats.iter().rev().copied());
    out.extend(floats.into_iter().map(|id| Entry {
        id,
        place: Place::Float,
    }));
    out
}

/// 検索対象 1 件。
#[derive(Debug, Clone, Copy)]
pub struct Candidate<'a> {
    pub id: WindowId,
    pub title: &'a str,
    pub exe: &'a str,
}

/// 一致した 1 文字ごとの基本点。
const SCORE_MATCH: i32 = 16;
/// 文字列の先頭・単語の頭 (区切り文字の直後、小文字→大文字の変わり目) での一致。
const BONUS_BOUNDARY: i32 = 12;
/// 直前の文字に続けて一致したとき。
const BONUS_CONSECUTIVE: i32 = 12;
/// 一致と一致の間を空けたときの減点 (空けたこと自体)。
const PENALTY_GAP_START: i32 = 3;
/// 一致と一致の間に飛ばした 1 文字ごとの減点。
const PENALTY_GAP: i32 = 1;
/// exe 名で一致したときの加点 (タイトルより少し優先する)。
const BONUS_EXE: i32 = 8;

/// `query` に合う候補を、合う度合いの高い順に返す。同点なら `cands` の順を保つ。
/// `query` が空白だけ・空なら空を返す。
pub fn rank(query: &str, cands: &[Candidate]) -> Vec<WindowId> {
    let terms: Vec<Vec<char>> = query
        .split_whitespace()
        .map(|t| t.chars().map(fold).collect())
        .collect();
    if terms.is_empty() {
        return Vec::new();
    }
    let mut scored: Vec<(i32, usize, WindowId)> = cands
        .iter()
        .enumerate()
        .filter_map(|(i, c)| {
            let title = Text::new(c.title);
            let exe = Text::new(c.exe);
            let mut total = 0;
            for t in &terms {
                let s = match (score(t, &title), score(t, &exe)) {
                    (Some(a), Some(b)) => a.max(b + BONUS_EXE),
                    (Some(a), None) => a,
                    (None, Some(b)) => b + BONUS_EXE,
                    (None, None) => return None,
                };
                total += s;
            }
            Some((total, i, c.id))
        })
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    scored.into_iter().map(|(_, _, id)| id).collect()
}

/// 比較用に 1 文字を畳む (小文字化。複数文字に展開される文字は先頭だけを使う)。
fn fold(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

/// 検索される側の文字列。畳んだ文字と、各位置が単語の頭かを持つ。
struct Text {
    chars: Vec<char>,
    boundary: Vec<bool>,
}

impl Text {
    fn new(s: &str) -> Text {
        let orig: Vec<char> = s.chars().collect();
        let boundary = (0..orig.len())
            .map(|i| {
                i == 0 || {
                    let (p, c) = (orig[i - 1], orig[i]);
                    !p.is_alphanumeric() || (p.is_lowercase() && c.is_uppercase())
                }
            })
            .collect();
        Text {
            chars: orig.into_iter().map(fold).collect(),
            boundary,
        }
    }
}

/// `term` (畳み済み) を `text` の部分列として一致させたときの最高点。一致しなければ None。
///
/// 動的計画法: `prev[i]` = 直前の文字までを一致させ、直前の文字を位置 i に置いたときの最高点。
/// 間を空けて続ける場合の減点は (i - k - 1) に比例するので、`prev[k] + k` の
/// 累積最大を持てば各行を線形時間で埋められる。
fn score(term: &[char], text: &Text) -> Option<i32> {
    let n = text.chars.len();
    if term.is_empty() || term.len() > n {
        return None;
    }
    let bonus = |i: usize| SCORE_MATCH + if text.boundary[i] { BONUS_BOUNDARY } else { 0 };
    let mut prev: Vec<Option<i32>> = (0..n)
        .map(|i| (text.chars[i] == term[0]).then(|| bonus(i)))
        .collect();
    for &tc in &term[1..] {
        let mut cur = vec![None; n];
        // k <= i - 2 の範囲での max(prev[k] + k)
        let mut best_far: Option<i32> = None;
        for i in 1..n {
            if i >= 2 {
                if let Some(p) = prev[i - 2] {
                    let v = p + (i - 2) as i32;
                    best_far = Some(best_far.map_or(v, |b| b.max(v)));
                }
            }
            if text.chars[i] != tc {
                continue;
            }
            let near = prev[i - 1].map(|p| p + BONUS_CONSECUTIVE);
            let far = best_far.map(|b| b - (i as i32 - 1) * PENALTY_GAP - PENALTY_GAP_START);
            let base = match (near, far) {
                (Some(a), Some(b)) => Some(a.max(b)),
                (a, b) => a.or(b),
            };
            cur[i] = base.map(|b| b + bonus(i));
        }
        prev = cur;
    }
    prev.into_iter().flatten().max()
}

/// 窓をフォーカス対象にする (Overview のクリック選択と同じ扱い)。
/// フロート窓なら前面のフロート窓として、タイルならモニター・ワークスペースを
/// 切り替えて viewport へ入れる。戻り値: 管理中の窓だったか。
/// 実際の前面化は呼び出し側が行う。
pub fn select(state: &mut State, id: WindowId) -> bool {
    if state.is_float(id) {
        state.note_float_focus(id);
        state.set_float_foreground(Some(id));
        true
    } else {
        state.focus_window_by_id(id)
    }
}

/// Overview の検索欄への入力。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Char(char),
    Backspace,
    /// 次の候補へ
    Next,
    /// 前の候補へ
    Prev,
    Escape,
}

/// [`Search::key`] の結果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyResult {
    /// 検索の中で処理した (Overview は開いたまま)
    Handled,
    /// 検索していない状態での Esc: Overview を閉じる
    Close,
}

/// 検索の状態。クエリが空の間は検索していない (Overview の通常の動き) とみなす。
///
/// 候補を選ぶたびに `State` のフォーカスを動かす (Overview にその場で反映される)。
/// 検索を始めた時点のフォーカスを覚えておき、Esc やクエリを消し切ったときに戻す。
#[derive(Debug, Clone, Default)]
pub struct Search {
    query: String,
    /// 検索を始めた時点で「フォーカスされた見た目」だった窓
    origin: Option<WindowId>,
    matches: Vec<WindowId>,
    sel: usize,
}

impl Search {
    /// 検索中か (クエリが空でないか)。
    pub fn active(&self) -> bool {
        !self.query.is_empty()
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    /// 合う窓 (合う度合いの高い順)。
    pub fn matches(&self) -> &[WindowId] {
        &self.matches
    }

    /// 選択中の候補の位置 (0 始まり)。候補がなければ None。
    pub fn position(&self) -> Option<usize> {
        (!self.matches.is_empty()).then_some(self.sel)
    }

    /// 検索をやめる (フォーカスは戻さない)。Overview を閉じるときに呼ぶ。
    pub fn reset(&mut self) {
        *self = Search::default();
    }

    /// 1 入力を処理する。`cands` は (窓, タイトル, exe 名) を画面上の並び順で返す関数で、
    /// クエリが変わったときだけ呼ばれる。
    pub fn key<F>(&mut self, key: Key, state: &mut State, cands: F) -> KeyResult
    where
        F: FnOnce(&State) -> Vec<(WindowId, String, String)>,
    {
        match key {
            Key::Char(c) => {
                if self.query.is_empty() {
                    self.origin = state.highlighted();
                }
                self.query.push(c);
                self.requery(state, cands);
            }
            Key::Backspace => {
                if self.query.pop().is_some() {
                    if self.query.is_empty() {
                        self.cancel(state);
                    } else {
                        self.requery(state, cands);
                    }
                }
            }
            Key::Next | Key::Prev if !self.matches.is_empty() => {
                let n = self.matches.len();
                self.sel = if key == Key::Next {
                    (self.sel + 1) % n
                } else {
                    (self.sel + n - 1) % n
                };
                select(state, self.matches[self.sel]);
            }
            Key::Next | Key::Prev => {}
            Key::Escape => {
                if !self.active() {
                    return KeyResult::Close;
                }
                self.cancel(state);
            }
        }
        KeyResult::Handled
    }

    fn requery<F>(&mut self, state: &mut State, cands: F)
    where
        F: FnOnce(&State) -> Vec<(WindowId, String, String)>,
    {
        let list = cands(state);
        let view: Vec<Candidate> = list
            .iter()
            .map(|(id, title, exe)| Candidate {
                id: *id,
                title,
                exe,
            })
            .collect();
        self.matches = rank(&self.query, &view);
        self.sel = 0;
        if let Some(&first) = self.matches.first() {
            select(state, first);
        }
    }

    /// 検索をやめ、検索を始める前のフォーカスへ戻す。
    fn cancel(&mut self, state: &mut State) {
        if let Some(o) = self.origin {
            if !select(state, o) {
                // 元の窓が消えていた: フロートの見た目だけは外しておく
                state.set_float_foreground(None);
            }
        }
        self.reset();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::Rect;
    use crate::state::MonitorGeom;

    fn c<'a>(id: u64, title: &'a str, exe: &'a str) -> Candidate<'a> {
        Candidate {
            id: WindowId(id),
            title,
            exe,
        }
    }

    fn ids(v: &[WindowId]) -> Vec<u64> {
        v.iter().map(|w| w.0).collect()
    }

    #[test]
    fn empty_query_matches_nothing() {
        let cands = [c(1, "Firefox", "firefox.exe")];
        assert!(rank("", &cands).is_empty());
        assert!(rank("   ", &cands).is_empty());
    }

    #[test]
    fn subsequence_case_insensitive() {
        let cands = [
            c(1, "Mozilla Firefox", "firefox.exe"),
            c(2, "Visual Studio Code", "Code.exe"),
        ];
        assert_eq!(ids(&rank("FRFX", &cands)), vec![1]);
        assert_eq!(ids(&rank("vsc", &cands)), vec![2]);
        assert!(rank("zzz", &cands).is_empty());
    }

    #[test]
    fn matches_exe_name() {
        let cands = [c(1, "メモ帳", "notepad.exe"), c(2, "README.md", "Code.exe")];
        assert_eq!(ids(&rank("notepad", &cands)), vec![1]);
    }

    #[test]
    fn all_terms_must_match() {
        let cands = [
            c(1, "notes.md - Code", "Code.exe"),
            c(2, "todo.md - Code", "Code.exe"),
        ];
        assert_eq!(ids(&rank("code todo", &cands)), vec![2]);
        assert_eq!(ids(&rank("code md", &cands)), vec![1, 2]);
    }

    #[test]
    fn prefers_word_start_and_contiguous() {
        // "term" は 2 では単語の頭から連続して一致し、1 では散らばって一致する
        let cands = [
            c(1, "the great european rhubarb market", "x.exe"),
            c(2, "Windows Terminal", "y.exe"),
        ];
        assert_eq!(ids(&rank("term", &cands)), vec![2, 1]);
    }

    #[test]
    fn camel_case_boundary() {
        let cands = [c(1, "flowerpot", "a.exe"), c(2, "FlowLauncher", "b.exe")];
        // "fl" はどちらも先頭一致。"l" (Launcher の頭) で 2 が勝つ
        assert_eq!(ids(&rank("fll", &cands)), vec![2]);
        assert_eq!(ids(&rank("fla", &cands)), vec![2]);
    }

    #[test]
    fn exe_match_beats_equal_title_match() {
        let cands = [c(1, "slack", "x.exe"), c(2, "chat", "slack.exe")];
        assert_eq!(ids(&rank("slack", &cands)), vec![2, 1]);
    }

    #[test]
    fn ties_keep_input_order() {
        let cands = [
            c(3, "Terminal", "wt.exe"),
            c(1, "Terminal", "wt.exe"),
            c(2, "Terminal", "wt.exe"),
        ];
        assert_eq!(ids(&rank("term", &cands)), vec![3, 1, 2]);
    }

    #[test]
    fn longer_query_than_text_fails() {
        assert!(rank("abcdef", &[c(1, "abc", "d")]).is_empty());
    }

    #[test]
    fn japanese_title() {
        let cands = [c(1, "無題 - メモ帳", "notepad.exe")];
        assert_eq!(ids(&rank("メモ", &cands)), vec![1]);
    }

    fn geom(x: i32, hmonitor: isize) -> MonitorGeom {
        let r = Rect {
            x,
            y: 0,
            w: 1920,
            h: 1080,
        };
        MonitorGeom {
            hmonitor,
            work: r,
            monitor: r,
        }
    }

    #[test]
    fn order_starts_from_active_monitor_and_workspace() {
        let mut s = State::new(&[geom(0, 1), geom(1920, 2)], 8, 0.5);
        s.adopt_initial(0, WindowId(10));
        s.adopt_initial(0, WindowId(11));
        s.adopt_initial(1, WindowId(20));
        // 10 を下のワークスペースへ送る
        s.focus_window_by_id(WindowId(10));
        s.move_to_workspace(true);
        s.floating.push(WindowId(30));
        s.floating.push(WindowId(31));
        // モニター 1 をアクティブにする
        s.focus_window_by_id(WindowId(20));

        let order: Vec<(u64, Place)> = windows_in_order(&s)
            .into_iter()
            .map(|e| (e.id.0, e.place))
            .collect();
        let tile = |monitor, workspace, column| Place::Tile {
            monitor,
            workspace,
            column,
            tile: 0,
        };
        assert_eq!(
            order,
            vec![
                (20, tile(1, 0, 0)),
                // モニター 0 のアクティブなワークスペースは 1 (10 を追って移動した)
                (10, tile(0, 1, 0)),
                (11, tile(0, 0, 0)),
                (31, Place::Float),
                (30, Place::Float),
            ]
        );
    }
}

#[cfg(test)]
mod search_tests {
    use super::*;
    use crate::layout::Rect;
    use crate::state::MonitorGeom;

    fn state() -> State {
        let r = Rect {
            x: 0,
            y: 0,
            w: 1920,
            h: 1080,
        };
        let mut s = State::new(
            &[MonitorGeom {
                hmonitor: 1,
                work: r,
                monitor: r,
            }],
            8,
            0.5,
        );
        for id in [1, 2, 3] {
            s.adopt_initial(0, WindowId(id));
        }
        s.focus_window_by_id(WindowId(1));
        s
    }

    fn names(s: &State) -> Vec<(WindowId, String, String)> {
        let title = |id: u64| match id {
            1 => "Windows Terminal",
            2 => "Mozilla Firefox",
            3 => "Firefox Developer Edition",
            _ => "floating dialog",
        };
        windows_in_order(s)
            .into_iter()
            .map(|e| (e.id, title(e.id.0).to_string(), "app.exe".to_string()))
            .collect()
    }

    fn typ(search: &mut Search, s: &mut State, text: &str) {
        for c in text.chars() {
            search.key(Key::Char(c), s, names);
        }
    }

    #[test]
    fn typing_selects_best_match() {
        let mut s = state();
        // "fire" は 2 と 3 で同点 (どちらも単語の頭から連続一致) なので、画面上の並び順になる
        let mut q = Search::default();
        typ(&mut q, &mut s, "fire");
        assert!(q.active());
        assert_eq!(q.matches(), &[WindowId(2), WindowId(3)]);
        assert_eq!(q.position(), Some(0));
        assert_eq!(s.focused, Some(WindowId(2)));
    }

    #[test]
    fn next_prev_cycle_through_matches() {
        let mut s = state();
        let mut q = Search::default();
        typ(&mut q, &mut s, "fire");
        q.key(Key::Next, &mut s, names);
        assert_eq!(s.focused, Some(WindowId(3)));
        q.key(Key::Next, &mut s, names);
        assert_eq!(s.focused, Some(WindowId(2)));
        q.key(Key::Prev, &mut s, names);
        assert_eq!(s.focused, Some(WindowId(3)));
        assert_eq!(q.position(), Some(1));
    }

    #[test]
    fn no_match_keeps_focus() {
        let mut s = state();
        let mut q = Search::default();
        typ(&mut q, &mut s, "fire");
        typ(&mut q, &mut s, "zzz");
        assert!(q.matches().is_empty());
        assert_eq!(q.position(), None);
        assert_eq!(s.focused, Some(WindowId(2)));
        // 候補がないときの Tab は何もしない
        assert_eq!(q.key(Key::Next, &mut s, names), KeyResult::Handled);
    }

    #[test]
    fn escape_restores_origin_then_closes() {
        let mut s = state();
        let mut q = Search::default();
        typ(&mut q, &mut s, "fire");
        assert_eq!(q.key(Key::Escape, &mut s, names), KeyResult::Handled);
        assert!(!q.active());
        assert_eq!(s.focused, Some(WindowId(1)));
        assert_eq!(q.key(Key::Escape, &mut s, names), KeyResult::Close);
    }

    #[test]
    fn backspace_to_empty_restores_origin() {
        let mut s = state();
        let mut q = Search::default();
        typ(&mut q, &mut s, "fi");
        assert_eq!(s.focused, Some(WindowId(2)));
        q.key(Key::Backspace, &mut s, names);
        assert_eq!(q.query(), "f");
        q.key(Key::Backspace, &mut s, names);
        assert!(!q.active());
        assert_eq!(s.focused, Some(WindowId(1)));
        // 空のときの Backspace は何もしない
        assert_eq!(q.key(Key::Backspace, &mut s, names), KeyResult::Handled);
    }

    #[test]
    fn selects_float_window() {
        let mut s = state();
        s.floating.push(WindowId(9));
        let mut q = Search::default();
        typ(&mut q, &mut s, "dialog");
        assert_eq!(s.highlighted(), Some(WindowId(9)));
        // 戻すとフロートの見た目も外れる
        q.key(Key::Escape, &mut s, names);
        assert_eq!(s.highlighted(), Some(WindowId(1)));
    }
}
