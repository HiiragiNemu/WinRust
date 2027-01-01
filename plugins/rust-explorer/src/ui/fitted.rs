//! rust-explorer: the details columns right next to the names, as in Explorer, instead of at the right edge of the list (View menu,
//! off by default). Name is as wide as the longest name shown, what is left stays empty right of the last column.
#![allow(unsafe_op_in_unsafe_fn)]
use super::*;
use std::sync::OnceLock;

const FILE: &str = "fitted-columns";
/// Name is never fitted narrower or wider than this (logical px): short names keep a clean floor,
/// while long names expand up to 1400 DIP so full folder/file names stay readable with horizontal scroll.
const NAME: [i32; 2] = [200, 1400];

static ON: AtomicBool = AtomicBool::new(false);
static INIT: OnceLock<()> = OnceLock::new();

thread_local! {
    static WIDTH: Cell<(i32, bool)> = const { Cell::new((0, false)) }; // of Name, and whether the user dragged it there
}

fn dir() -> PathBuf { PathBuf::from(env::var_os("APPDATA").unwrap_or_default()).join("rust-explorer") }

fn load_in(dir: &Path) -> bool { dir.join(FILE).exists() }

fn set_in(dir: &Path, on: bool) {
    let p = dir.join(FILE);
    if on {
        let _ = fs::create_dir_all(dir);
        let _ = fs::write(p, "1");
    } else {
        let _ = fs::remove_file(p);
    }
}

/// The option is on.
pub(crate) fn on() -> bool {
    INIT.get_or_init(|| ON.store(load_in(&dir()), Relaxed));
    ON.load(Relaxed)
}

/// `list` shows details with fitted columns: the other views take their own width from the Name column and keep it.
pub(crate) unsafe fn of(list: HWND) -> bool { on() && custom_rows(list) }

pub(crate) fn toggle() {
    let next = !on();
    ON.store(next, Relaxed);
    set_in(&dir(), next);
    let main = ST.with_borrow(|st| st.main_list);
    unsafe { if custom_rows(main) { measure_columns(main, false); } }
}

pub(crate) fn label() -> &'static str {
    tr!("rust_explorer.size_columns_to_fit")
}

/// Name's width when `fits` px fit its names; `keep` leaves a width the user dragged alone.
fn wanted(old: (i32, bool), fits: i32, keep: bool) -> (i32, bool) { if keep && old.1 { old } else { (fits, false) } }

/// Width of the longest of `names`, from `least` to `most`. Measuring is slow, so it is done only for a name with letters enough to
/// be longer than the longest so far (none is wider than `em`), and no more once one reaches `most`.
fn longest(names: impl Iterator<Item = String>, [least, most]: [i32; 2], em: i32, mut width: impl FnMut(&str) -> i32) -> i32 {
    let mut found = least;
    for name in names {
        if found >= most { break; }
        if name.encode_utf16().count() as i32 * em > found { found = found.max(width(&name)); }
    }
    found.min(most)
}

/// Measures the names shown (the caller has the names' font selected in `dc`).
pub(crate) unsafe fn measure(list: HWND, dc: HDC, drives: bool, keep: bool) {
    let himl = SendMessageW(list, LVM_GETIMAGELIST, LVSIL_SMALL as usize, 0);
    let (mut iw, mut ih) = (0, 0);
    ImageList_GetIconSize(himl as _, &mut iw, &mut ih);
    let around = icon_x() + iw + sc(24);
    let names = ST.with_borrow(|st| {
        longest(st.rows.iter().filter(|r| !r.hdr).take(2000).map(|r| row_title(&r.name, drives, r.dir)), NAME.map(|w| sc(w) - around), sc(16), |s| label_width(dc, s))
    });
    WIDTH.set(wanted(WIDTH.get(), around + names, keep));
}

/// `widths` in fitted mode keep Name and every enabled column at their full content/dragged width
/// (never squishing or dropping columns when wider than the viewport, activating horizontal scroll).
pub(crate) unsafe fn fit_dyn(list: HWND, mut widths: Vec<i32>, want_rest: &[i32]) -> Vec<i32> {
    if of(list) && !widths.is_empty() {
        if WIDTH.get().0 > 0 { widths[0] = WIDTH.get().0; }
        for (dst, &w) in widths[1..].iter_mut().zip(want_rest.iter()) {
            if w > 0 { *dst = w; }
        }
    }
    widths
}

/// The user dragged Name to `width` px.
pub(crate) fn dragged(width: i32) { WIDTH.set((width, true)); }

/// Right end of the rows in content coordinates: full sum of columns when horizontally scrollable.
pub(crate) unsafe fn rows_right(list: HWND, client_width: i32) -> i32 {
    let full = columns_right(client_width);
    let sum: i32 = widths_now_dyn(list).iter().sum();
    if of(list) { sum.max(sc(60)) } else { sum.max(full) }
}

/// Dynamic N-column fitted drag resize: column `k` moves freely (allowing widths wider than the viewport for horizontal scroll).
pub(crate) fn resized_dyn(cur: &[i32], mins: &[i32], k: usize, target: i32, _avail: i32) -> Vec<i32> {
    let mut next = cur.to_vec();
    if next.is_empty() || mins.len() != next.len() || k >= next.len() { return next; }
    next[k] = target.max(mins[k]);
    next
}

/// Column widths after a drag of the divider right of column `k` to `target` px, in a list with room for `avail`: the other columns
/// keep their widths. Before that a minimum that grew is met, Name gives the room when there is none left.
#[cfg(test)]
pub(crate) fn resized(cur: [i32; 5], mins: [i32; 5], k: usize, target: i32, avail: i32) -> [i32; 5] {
    let r = resized_dyn(&cur, &mins, k, target, avail);
    [r[0], r[1], r[2], r[3], r[4]]
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINS: [i32; 5] = [200, 100, 60, 50, 40];

    #[test]
    fn a_drag_moves_one_column_only() {
        let cur = [400, 120, 80, 60, 80];
        assert_eq!(resized(cur, MINS, 0, 450, 1000), [450, 120, 80, 60, 80]);
        assert_eq!(resized(cur, MINS, 0, 90, 1000), [200, 120, 80, 60, 80], "not below the minimum");
        assert_eq!(resized(cur, MINS, 4, 90, 1000), [400, 120, 80, 60, 90], "the last column has a divider too");
        assert_eq!(resized(cur, MINS, 1, 900, 780), [400, 900, 80, 60, 80], "fitted columns can widen past viewport for horizontal scroll");
    }

    #[test]
    fn a_minimum_that_grew_is_met() {
        assert_eq!(resized([400, 120, 80, 40, 80], MINS, 3, 40, 1000), [400, 120, 80, 50, 80]);
    }

    #[test]
    fn name_fits_the_longest_name_until_it_is_dragged() {
        assert_eq!(wanted((320, false), 450, true), (450, false), "a longer name came in");
        assert_eq!(wanted((250, true), 450, true), (250, true), "sorted or read again: the user's width stays");
        assert_eq!(wanted((250, true), 450, false), (450, false), "another folder");
    }

    #[test]
    fn only_names_that_can_be_the_longest_are_measured() {
        let run = |lens: &[usize]| {
            let mut measured = vec![];
            let w = longest(lens.iter().map(|&n| "a".repeat(n)), [100, 300], 16, |s| { measured.push(s.len()); s.len() as i32 * 8 });
            (w, measured)
        };
        assert_eq!(run(&[]), (100, vec![]));
        assert_eq!(run(&[3, 6]), (100, vec![]), "too short to be wider than the least width");
        assert_eq!(run(&[20, 10, 30, 12]), (240, vec![20, 30]));
        assert_eq!(run(&[90, 100]), (300, vec![90]), "at the most width there is nothing left to find");
    }

    #[test]
    fn the_choice_is_kept() {
        let tmp = std::env::temp_dir().join(format!("winrust-fitted-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        assert!(!load_in(&tmp), "off when missing");
        set_in(&tmp, true);
        assert!(load_in(&tmp));
        set_in(&tmp, false);
        assert!(!load_in(&tmp));
        let _ = fs::remove_dir_all(&tmp);
    }
}
