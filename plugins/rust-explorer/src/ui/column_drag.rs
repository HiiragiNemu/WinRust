//! rust-explorer: dragging the column dividers of the details list, a step painted at once for the newest place of the pointer.
#![allow(unsafe_op_in_unsafe_fn)]
use super::*;
use winrust_common::backbuf::BackBuffer;

const MK_LBUTTON: usize = 0x0001;

/// A divider being dragged: its column, how far from the divider it was taken, the widths at the start.
#[derive(Clone)]
struct Drag { k: usize, grip: i32, from: Vec<i32> }

thread_local! {
    static DRAG: RefCell<Option<Drag>> = const { RefCell::new(None) };
    static HELD: Cell<bool> = const { Cell::new(false) }; // the header waits for the list
}

/// Width of the dragged column with the pointer at `x`: the divider stays as far from the pointer as it was taken.
fn target(d: &Drag, x: i32) -> i32 { x - d.grip - d.from[..d.k].iter().sum::<i32>() }

/// Applies a divider drag on the list: from the widths `from` it began with, column `k` goes to `target` px within the
/// limits (see `resized_dyn`). Dragging back gives the columns pushed together their room again.
unsafe fn resize_column(list: HWND, from: &[i32], k: usize, target: i32) {
    let fit = fitted::on();
    let ncols = from.len();
    let max_k = if fit { ncols.saturating_sub(1) } else { ncols.saturating_sub(2) };
    if k > max_k || !columns_resizable(list) { return; }
    let min = COL_MIN_DYN.with_borrow(|c| c.clone());
    if min.len() + 1 != ncols { return; }
    let mut mins = Vec::with_capacity(ncols);
    mins.push(sc(200));
    mins.extend_from_slice(&min);
    let mut cr: RECT = std::mem::zeroed();
    GetClientRect(list, &mut cr);
    let next = if fit {
        fitted::resized_dyn(from, &mins, k, target, columns_right(cr.right))
    } else {
        let from = grown_dyn(from, &min);
        resized_dyn(&from, &mins, k, target).unwrap_or(from)
    };
    if fit && k == 0 { fitted::dragged(next[0]); }
    if next.len() >= 5 { COL_W.set([next[1], next[2], next[3], next[4]]); }
    COL_W_DYN.set(next[1..].to_vec());
    let cur = widths_now_dyn(list);
    let Some(left) = changed_from_dyn(&cur, &next, sc(60)) else { return };
    // on a big screen most of the list is the names left of the divider, which stay as they are: drawing them again for
    // each step took longer than a frame. Switching the redraw back on marks everything, so what was marked before is kept.
    let mut old: RECT = std::mem::zeroed();
    let waiting = GetUpdateRect(list, &mut old, 0) != 0;
    set_widths_dyn(list, &cur, &next);
    ValidateRect(list, ptr::null());
    if waiting { InvalidateRect(list, &old, 0); }
    InvalidateRect(list, &rc(left, 0, cr.right, cr.bottom), 0);
}

/// Moves the divider to the pointer and paints at once: the list first, which takes the longest, then the header, so that both
/// halves of a divider reach the screen in the same frame.
unsafe fn step(hdr: HWND, d: &Drag, x: i32) {
    let list = GetParent(hdr);
    resize_column(list, &d.from, d.k, target(d, x));
    HELD.set(true); // the list has its header paint before its own rows
    RedrawWindow(list, ptr::null(), ptr::null_mut(), RDW_UPDATENOW | RDW_NOCHILDREN);
    HELD.set(false);
    InvalidateRect(hdr, ptr::null(), 0);
    UpdateWindow(hdr);
}

/// `x` of the newest pointer move that waits for the header, else `x`: a step takes longer than a fast mouse needs for the next move.
unsafe fn newest(hdr: HWND, mut x: i32) -> i32 {
    let mut msg: MSG = std::mem::zeroed();
    while PeekMessageW(&mut msg, hdr, WM_MOUSEMOVE, WM_MOUSEMOVE, PM_REMOVE) != 0 {
        if msg.message == WM_QUIT { PostQuitMessage(msg.wParam as i32); break; } // comes through every filter
        if msg.wParam & MK_LBUTTON == 0 { break; } // moved after the button was let go
        x = (msg.lParam & 0xFFFF) as i16 as i32;
    }
    x
}

/// Paints the header offscreen first: it clears itself and then draws its titles, which flickers while a divider moves.
unsafe fn paint(h: HWND) -> bool {
    thread_local!(static PICTURE: BackBuffer = const { BackBuffer::new() });
    let mut cr: RECT = std::mem::zeroed();
    GetClientRect(h, &mut cr);
    let mut ps: PAINTSTRUCT = std::mem::zeroed();
    let wdc = BeginPaint(h, &mut ps);
    let dc = PICTURE.with(|p| p.get(wdc, cr.right, cr.bottom));
    if !dc.is_null() {
        fill_rect_solid(dc, &cr, pal().bg);
        let old_f = SelectObject(dc, kept_font(13, 400, ui_face()) as HFONT as HGDIOBJ);
        DefSubclassProc(h, WM_PRINTCLIENT, dc as usize, PRF_CLIENT as isize);
        SelectObject(dc, old_f);
        PICTURE.with(|p| p.show(wdc, &cr));
    }
    EndPaint(h, &ps);
    if dc.is_null() { InvalidateRect(h, ptr::null(), 0); } // no memory: the header paints itself
    !dc.is_null()
}

/// The column dividers are dragged here, not by the header itself: the header's own drag draws a tracking line and
/// sets the widths too, which ghosts on fast moves. The header's own hit test (HDM_HITTEST) says what is a divider,
/// so no press on a divider, however close to it, falls through to the header; a drag moves the divider right of
/// column `k` through `resize_column`; the right edge of the last column does not move, so the columns always fill
/// the list, unless they are kept next to the names (`fitted.rs`).
pub(crate) unsafe extern "system" fn hdr_sub(h: HWND, m: u32, wp: WPARAM, lp: LPARAM, _id: usize, _data: usize) -> LRESULT {
    match m {
        WM_PAINT if HELD.get() => {
            ValidateRect(h, ptr::null());
            return 0;
        }
        WM_PAINT if paint(h) => return 0,
        WM_ERASEBKGND => return 1,
        WM_RBUTTONUP => {
            let mut pt = POINT { x: (lp & 0xFFFF) as i16 as i32, y: ((lp >> 16) & 0xFFFF) as i16 as i32 };
            ClientToScreen(h, &mut pt);
            crate::extra_cols::show_header_menu(h, pt);
            return 0;
        }
        HDM_LAYOUT => {
            let res = DefSubclassProc(h, m, wp, lp);
            let hl = &mut *(lp as *mut HDLAYOUT);
            if !hl.pwpos.is_null() && !hl.prc.is_null() {
                let h_px = sc(24).max(20);
                (*hl.pwpos).cy = h_px;
                (*hl.prc).top = (*hl.pwpos).y + h_px;
            }
            return res;
        }
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
            let mut ht: HDHITTESTINFO = std::mem::zeroed();
            ht.pt = POINT { x: (lp & 0xFFFF) as i16 as i32, y: ((lp >> 16) & 0xFFFF) as i16 as i32 };
            SendMessageW(h, HDM_HITTEST, 0, &mut ht as *mut _ as isize);
            if ht.flags & HHT_ONDIVIDER != 0 {
                let list = GetParent(h);
                let k = ht.iItem;
                let ncols = list_col_count(list) as i32;
                let limit = if fitted::on() { ncols } else { ncols - 1 };
                if m == WM_LBUTTONDOWN && (0..limit).contains(&k) && columns_resizable(list) {
                    let (k, from, x) = (k as usize, widths_now_dyn(list), ht.pt.x);
                    let grip = x - from[..=k].iter().sum::<i32>();
                    DRAG.set(Some(Drag { k, grip, from }));
                    SetCapture(h);
                }
                return 0; // a divider: the header itself must not start a drag
            }
            if checks::press_all(GetParent(h), h, ht.pt) { return 0; } // the box over the list: no sorting
        }
        WM_MOUSEMOVE => {
            if let Some(d) = DRAG.with_borrow(|d| d.clone()) {
                step(h, &d, newest(h, (lp & 0xFFFF) as i16 as i32));
                SetCursor(LoadCursorW(ptr::null_mut(), IDC_SIZEWE));
                return 0;
            }
        }
        WM_LBUTTONUP => {
            if DRAG.with_borrow_mut(Option::take).is_some() {
                ReleaseCapture();
                return 0;
            }
        }
        WM_CAPTURECHANGED => { DRAG.set(None); }
        WM_SETCURSOR if DRAG.with_borrow(Option::is_some) => {
            SetCursor(LoadCursorW(ptr::null_mut(), IDC_SIZEWE));
            return 1;
        }
        _ => {}
    }
    DefSubclassProc(h, m, wp, lp)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_divider_keeps_its_distance_from_the_pointer() {
        let from = vec![400, 120, 80, 60, 90];
        let d = Drag { k: 1, grip: -3, from };
        assert_eq!(target(&d, 517), 120, "taken 3 px left of the divider: nothing jumps on the press");
        assert_eq!(target(&d, 537), 140);
    }

    #[test]
    fn dragging_there_and_back_restores_the_widths() {
        let (from, min) = ([400, 120, 80, 60, 90], [200, 100, 60, 50, 80]);
        assert_eq!(resized(from, min, 0, 440), Some([440, 100, 60, 60, 90]));
        assert_eq!(resized(from, min, 0, 400), None, "back where it began: the widths of the start");
    }

    #[test]
    fn only_what_moves_is_drawn_again() {
        let cur = [400, 120, 80, 60, 90];
        assert_eq!(changed_from(cur, [380, 140, 80, 60, 90], 60), Some(320), "the names left of their cut stay");
        assert_eq!(changed_from(cur, [440, 100, 60, 60, 90], 60), Some(340));
        assert_eq!(changed_from(cur, [400, 100, 100, 60, 90], 60), Some(400));
        assert_eq!(changed_from(cur, [400, 120, 80, 60, 120], 60), Some(660));
        assert_eq!(changed_from(cur, cur, 60), None);
    }

    #[test]
    fn a_minimum_that_grew_takes_its_room_from_the_name() {
        assert_eq!(grown([400, 120, 80, 60, 90], [100, 60, 75, 80]), [385, 120, 80, 75, 90]);
        assert_eq!(grown([400, 120, 80, 60, 90], [100, 60, 50, 80]), [400, 120, 80, 60, 90]);
    }
}
