//! rust-explorer: dragging the column dividers of the details list, a step painted at once for the newest place of the pointer.
#![allow(unsafe_op_in_unsafe_fn)]
use super::*;
use winrust_common::backbuf::BackBuffer;

const MK_LBUTTON: usize = 0x0001;

/// A divider being dragged: its logical column, its visual left edge in header coords, grip offset, start widths, visual order.
#[derive(Clone)]
struct Drag { k: usize, left_x: i32, grip: i32, from: Vec<i32>, order: Vec<usize> }

thread_local! {
    static DRAG: RefCell<Option<Drag>> = const { RefCell::new(None) };
    static HELD: Cell<bool> = const { Cell::new(false) }; // the header waits for the list
}

/// Width of the dragged column with the pointer at `x`: the divider stays as far from the pointer as it was taken.
fn target(d: &Drag, x: i32) -> i32 { x - d.grip - d.left_x }

/// Computes resulting column widths and whether to activate temporary horizontal-scroll expansion.
/// Widening any column past the slack of its visual right neighbors expands cleanly without crushing
/// readable columns (`Date modified`, `Type`, `Size`) or blocking the drag; narrowing stays within the viewport.
fn drag_resize_plan(
    from: &[i32],
    order: &[usize],
    content_mins: &[i32],
    drag_mins: &[i32],
    k: usize,
    target: i32,
    already_fitted: bool,
) -> (Vec<i32>, bool) {
    let ncols = from.len();
    if k >= ncols || order.len() != ncols || drag_mins.len() != ncols {
        return (from.to_vec(), false);
    }
    let vis_pos = order.iter().position(|&s| s == k).unwrap_or(k);
    let rightmost = vis_pos + 1 == ncols;
    let right_slack: i32 = order[vis_pos + 1..]
        .iter()
        .map(|&s| {
            let floor = content_mins.get(s).copied().unwrap_or(drag_mins[s]).max(drag_mins[s]);
            (from[s] - floor).max(0)
        })
        .sum();
    let needs_expand = already_fitted || rightmost || (target > from[k] && target - from[k] > right_slack);
    if needs_expand {
        let mut next = from.to_vec();
        next[k] = target.max(drag_mins[k]);
        (next, !already_fitted)
    } else {
        let vis_from: Vec<i32> = order.iter().map(|&s| from[s]).collect();
        // When widening, respect each right-hand neighbor's measured content minimum (matching `right_slack`)
        // so dragging a column wider never crushes Date modified / Type / Size below readable text;
        // the dragged column itself may still be narrowed intentionally down to `drag_mins`.
        let vis_mins: Vec<i32> = order
            .iter()
            .enumerate()
            .map(|(vp, &s)| {
                if vp > vis_pos {
                    content_mins.get(s).copied().unwrap_or(drag_mins[s]).max(drag_mins[s])
                } else {
                    drag_mins[s]
                }
            })
            .collect();
        let vis_next = resized_dyn(&vis_from, &vis_mins, vis_pos, target).unwrap_or(vis_from);
        let mut out = from.to_vec();
        for (&sub, w) in order.iter().zip(vis_next) { out[sub] = w; }
        (out, false)
    }
}

/// Applies a divider drag on the list in visual column order: any column can be narrowed down to 36 DIP (60 DIP for Name),
/// and widening past available viewport slack expands freely with horizontal scrolling without crushing sibling columns.
unsafe fn resize_column(list: HWND, d: &Drag, target: i32) {
    let ncols = d.from.len();
    if d.k >= ncols || !columns_resizable(list) { return; }
    let drag_mins: Vec<i32> = (0..ncols).map(|s| if s == 0 { sc(60) } else { sc(36) }).collect();
    let mut content_mins = Vec::with_capacity(ncols);
    content_mins.push(sc(200));
    COL_MIN_DYN.with_borrow(|c| content_mins.extend_from_slice(c));
    content_mins.resize(ncols, sc(36));
    let (next, activate_temp) = drag_resize_plan(&d.from, &d.order, &content_mins, &drag_mins, d.k, target, fitted::active());
    if activate_temp {
        fitted::expand_temporarily();
        if d.k != 0 { fitted::dragged(next[0]); }
    }
    if fitted::active() && d.k == 0 { fitted::dragged(next[0]); }
    if d.k > 0 { USER_DRAGGED_COLS.set(true); }
    if next.len() >= 5 { COL_W.set([next[1], next[2], next[3], next[4]]); }
    COL_W_DYN.set(next[1..].to_vec());
    let cur = widths_now_dyn(list);
    if next == cur { return; }
    let mut old: RECT = std::mem::zeroed();
    let waiting = GetUpdateRect(list, &mut old, 0) != 0;
    set_widths_dyn(list, &cur, &next);
    ValidateRect(list, ptr::null());
    if waiting { InvalidateRect(list, &old, 0); }
    InvalidateRect(list, ptr::null(), 0);
}

/// Moves the divider to the pointer and paints at once: the list first, which takes the longest, then the header, so that both
/// halves of a divider reach the screen in the same frame.
unsafe fn step(hdr: HWND, d: &Drag, x: i32) {
    let list = GetParent(hdr);
    resize_column(list, d, target(d, x));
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
        let old_f = SelectObject(dc, kept_font(text_size::dip(13), 400, ui_face()) as HFONT as HGDIOBJ);
        DefSubclassProc(h, WM_PRINTCLIENT, dc as usize, PRF_CLIENT as isize);
        SelectObject(dc, old_f);
        PICTURE.with(|p| p.show(wdc, &cr));
    }
    EndPaint(h, &ps);
    if dc.is_null() { InvalidateRect(h, ptr::null(), 0); } // no memory: the header paints itself
    !dc.is_null()
}

/// The column dividers are dragged here, not by the header itself: the header's own drag draws a tracking line and
/// sets the widths too, which ghosts on fast moves. Double-clicking a divider auto-fits that column; right-clicking
/// the header opens the Windows-style column & auto-fit menu.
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
                if (0..ncols).contains(&k) {
                    if m == WM_LBUTTONDBLCLK {
                        auto_fit_column(list, k as usize);
                        return 0;
                    }
                    if m == WM_LBUTTONDOWN && columns_resizable(list) {
                        let k = k as usize;
                        let from = widths_now_dyn(list);
                        let order = crate::extra_cols::column_order_array(list, from.len());
                        let mut item_r: RECT = std::mem::zeroed();
                        SendMessageW(h, HDM_GETITEMRECT, k, &mut item_r as *mut _ as isize);
                        let grip = ht.pt.x - item_r.right;
                        DRAG.set(Some(Drag { k, left_x: item_r.left, grip, from, order }));
                        SetCapture(h);
                    }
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
        let d = Drag { k: 1, left_x: 400, grip: -3, from, order: vec![0, 1, 2, 3, 4] };
        assert_eq!(target(&d, 517), 120, "taken 3 px left of the divider: nothing jumps on the press");
        assert_eq!(target(&d, 537), 140);
    }

    #[test]
    fn widening_name_past_right_column_minimums_expands_freely_without_crushing_siblings() {
        let from = [400, 140, 100, 90];
        let order = [0, 1, 2, 3];
        let content_mins = [200, 140, 100, 90];
        let drag_mins = [60, 36, 36, 36];
        // Dragging Name wider when Date/Type/Size are at content minimums expands Name cleanly via temp horizontal scroll.
        let (next, expanded) = drag_resize_plan(&from, &order, &content_mins, &drag_mins, 0, 720, false);
        assert!(expanded);
        assert_eq!(next, vec![720, 140, 100, 90]);
        // Narrowing Name gives space to Date modified inside the viewport without turning on horizontal scroll.
        let (narrow, exp2) = drag_resize_plan(&from, &order, &content_mins, &drag_mins, 0, 340, false);
        assert!(!exp2);
        assert_eq!(narrow, vec![340, 200, 100, 90]);
        // Widening within total right slack must stop squeezing each right column at its content minimum
        // (never crush Date modified from 200 to 120 when its content minimum is 140).
        let (squeezed, exp3) = drag_resize_plan(&[400, 200, 150], &[0, 1, 2], &[200, 140, 100], &[60, 36, 36], 0, 480, false);
        assert!(!exp3);
        assert_eq!(squeezed, vec![480, 140, 130]);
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
