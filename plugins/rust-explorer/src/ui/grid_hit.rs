//! Hit-testing and pointer handling for thumbnail / icon grid items (`LV_VIEW_ICON`, `LV_VIEW_SMALLICON`,
//! `LV_VIEW_LIST`). Native Explorer-themed items highlight their entire `LVIR_BOUNDS`, whereas `SysListView32`'s
//! own `LVM_HITTEST` returns `-1` inside the padding around the picture/label and would clear selection or pass
//! right-clicks through to the folder background menu.
#![allow(unsafe_op_in_unsafe_fn)]
use super::*;
use std::cell::Cell;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_CONTROL, VK_SHIFT};

thread_local! {
    static GRID_RCLICK: Cell<Option<(HWND, usize)>> = const { Cell::new(None) };
}

pub(crate) fn clear_grid_rclick() { GRID_RCLICK.set(None); }

#[inline]
pub(crate) fn pt_in_rect(r: RECT, pt: POINT) -> bool {
    pt.x >= r.left && pt.x < r.right && pt.y >= r.top && pt.y < r.bottom
}

/// Visible painted rectangle of a grid item: This PC drive tiles paint an inset rounded card;
/// native Explorer-themed icon/thumbnail items highlight their full `LVIR_BOUNDS`.
pub(crate) unsafe fn grid_item_rect(h: HWND, item: RECT) -> RECT {
    if drive_tiles::on(h) { grid_card_rect(item) } else { item }
}

unsafe fn native_hit(h: HWND, pt: POINT) -> isize {
    let mut ht: LVHITTESTINFO = std::mem::zeroed();
    ht.pt = pt;
    SendMessageW(h, LVM_HITTEST, 0, &mut ht as *mut _ as isize)
}

unsafe fn item_pos(h: HWND, i: usize) -> Option<POINT> {
    let mut p = POINT { x: 0, y: 0 };
    (SendMessageW(h, LVM_GETITEMPOSITION, i, &mut p as *mut _ as isize) != 0).then_some(p)
}

/// Exact number of items per grid row (`LV_VIEW_ICON`/`LV_VIEW_SMALLICON`) or column (`LV_VIEW_LIST`).
unsafe fn grid_span(h: HWND, n: usize, cx: i32, cy: i32, cr: RECT, is_list: bool, p0: POINT) -> usize {
    if n <= 1 { return 1; }
    let est = (if is_list { cr.bottom / cy } else { cr.right / cx }).max(1) as usize;
    let same_line = |k: usize| item_pos(h, k).is_some_and(|p| if is_list { p.x == p0.x } else { p.y == p0.y });
    let mut lo = 0usize;
    let mut hi = n.min(est.saturating_add(4));
    while hi < n && same_line(hi) {
        lo = hi;
        hi = (hi * 2).min(n);
    }
    while lo + 1 < hi {
        let mid = lo + (hi - lo) / 2;
        if same_line(mid) { lo = mid; } else { hi = mid; }
    }
    (lo + 1).max(1)
}

/// Returns the grid item whose visible painted rectangle contains `pt`, checking `LVM_HITTEST` first
/// and then the O(1) surrounding cells so padding inside `LVIR_BOUNDS` (between thumbnail/label or
/// along selection edges) still resolves to that item. Selected items take priority when expanded.
pub(crate) unsafe fn grid_item_at(h: HWND, cr: RECT, pt: POINT) -> Option<usize> {
    if !pt_in_rect(cr, pt) { return None; }
    if let Ok(i) = usize::try_from(native_hit(h, pt)) {
        let mut r = RECT { left: LVIR_BOUNDS as i32, ..std::mem::zeroed() };
        if SendMessageW(h, LVM_GETITEMRECT, i, &mut r as *mut _ as isize) != 0 && pt_in_rect(grid_item_rect(h, r), pt) {
            return Some(i);
        }
    }
    let Ok(n) = usize::try_from(SendMessageW(h, LVM_GETITEMCOUNT, 0, 0)) else { return None };
    if n == 0 { return None; }
    let sp = SendMessageW(h, LVM_GETITEMSPACING, (viewmode::compact_icon() && !showing_drives()) as usize, 0) as u32;
    let (cx, cy) = ((sp & 0xFFFF) as i32, ((sp >> 16) & 0xFFFF) as i32);
    if cx <= 0 || cy <= 0 { return None; }
    let p0 = item_pos(h, 0)?;
    let is_list = SendMessageW(h, LVM_GETVIEW, 0, 0) == LV_VIEW_LIST as isize;
    let span = grid_span(h, n, cx, cy, cr, is_list, p0);
    let col = (pt.x - p0.x).div_euclid(cx);
    let row = (pt.y - p0.y).div_euclid(cy);
    let mut fallback = None;
    let (c_lo, c_hi, r_lo, r_hi) = if is_list {
        ((col - 1).max(0), col + 1, (row - 1).max(0), (row + 1).min(span as i32 - 1))
    } else {
        ((col - 1).max(0), (col + 1).min(span as i32 - 1), (row - 2).max(0), row + 1)
    };
    for rr in r_lo..=r_hi {
        for cc in c_lo..=c_hi {
            let idx = if is_list { (cc as usize) * span + (rr as usize) } else { (rr as usize) * span + (cc as usize) };
            if idx >= n { continue; }
            let mut r = RECT { left: LVIR_BOUNDS as i32, ..std::mem::zeroed() };
            if SendMessageW(h, LVM_GETITEMRECT, idx, &mut r as *mut _ as isize) == 0 { continue; }
            if !pt_in_rect(grid_item_rect(h, r), pt) { continue; }
            if SendMessageW(h, LVM_GETITEMSTATE, idx, LVIS_SELECTED as isize) != 0 { return Some(idx); }
            if fallback.is_none() { fallback = Some(idx); }
        }
    }
    fallback
}

/// Handles a right press inside an item's visible `LVIR_BOUNDS` padding where `SysListView32`'s
/// native `LVM_HITTEST` misses: preserves any existing selection that includes the item (or selects
/// it otherwise) instead of letting ComCtl32 clear the selection and open the background menu.
pub(crate) unsafe fn on_rbutton_down(h: HWND, lp: LPARAM) -> bool {
    GRID_RCLICK.set(None);
    if !grid_view(h) { return false; }
    let pt = POINT { x: lp as i16 as i32, y: ((lp >> 16) & 0xFFFF) as i16 as i32 };
    if native_hit(h, pt) >= 0 { return false; }
    let mut cr: RECT = std::mem::zeroed();
    GetClientRect(h, &mut cr);
    let Some(hit) = grid_item_at(h, cr, pt) else { return false };
    SetFocus(h);
    if SendMessageW(h, LVM_GETITEMSTATE, hit, LVIS_SELECTED as isize) == 0 {
        let ctrl = GetKeyState(VK_CONTROL as i32) < 0;
        let mut it: LVITEMW = std::mem::zeroed();
        if !ctrl {
            it.stateMask = LVIS_SELECTED | LVIS_FOCUSED;
            SendMessageW(h, LVM_SETITEMSTATE, usize::MAX, &it as *const _ as isize);
        }
        it.stateMask = LVIS_SELECTED | LVIS_FOCUSED;
        it.state = LVIS_SELECTED | LVIS_FOCUSED;
        SendMessageW(h, LVM_SETITEMSTATE, hit, &it as *const _ as isize);
        SendMessageW(h, LVM_SETSELECTIONMARK, 0, hit as isize);
    }
    GRID_RCLICK.set(Some((h, hit)));
    true
}

/// Completes a right click started in `on_rbutton_down` by notifying the parent with `NM_RCLICK`
/// at the real release coordinates so the item context menu opens directly under the cursor.
pub(crate) unsafe fn on_rbutton_up(h: HWND, lp: LPARAM) -> bool {
    let Some((owner, hit)) = GRID_RCLICK.take() else { return false };
    if owner != h { return false; }
    let pt = POINT { x: lp as i16 as i32, y: ((lp >> 16) & 0xFFFF) as i16 as i32 };
    let id_from = GetDlgCtrlID(h) as u32 as usize;
    let mut nm: NMITEMACTIVATE = std::mem::zeroed();
    nm.hdr = NMHDR { hwndFrom: h, idFrom: id_from, code: NM_RCLICK };
    nm.iItem = hit as i32;
    nm.ptAction = pt;
    SendMessageW(GetParent(h), WM_NOTIFY, id_from, &mut nm as *mut _ as isize);
    true
}

/// Handles left clicks / double clicks in `LVIR_BOUNDS` padding where `LVM_HITTEST` misses so
/// clicking inside a thumbnail's visible selection box selects or activates it instead of clearing it.
pub(crate) unsafe fn on_lbutton_padding(h: HWND, m: u32, lp: LPARAM) -> bool {
    if !grid_view(h) || GetKeyState(VK_SHIFT as i32) < 0 { return false; }
    let pt = POINT { x: lp as i16 as i32, y: ((lp >> 16) & 0xFFFF) as i16 as i32 };
    if native_hit(h, pt) >= 0 { return false; }
    let mut cr: RECT = std::mem::zeroed();
    GetClientRect(h, &mut cr);
    let Some(hit) = grid_item_at(h, cr, pt) else { return false };
    SetFocus(h);
    if m == WM_LBUTTONDBLCLK {
        let id_from = GetDlgCtrlID(h) as u32 as usize;
        let mut nm: NMITEMACTIVATE = std::mem::zeroed();
        nm.hdr = NMHDR { hwndFrom: h, idFrom: id_from, code: LVN_ITEMACTIVATE };
        nm.iItem = hit as i32;
        nm.ptAction = pt;
        SendMessageW(GetParent(h), WM_NOTIFY, id_from, &mut nm as *mut _ as isize);
        return true;
    }
    let ctrl = GetKeyState(VK_CONTROL as i32) < 0;
    let mut it: LVITEMW = std::mem::zeroed();
    if ctrl {
        let was = SendMessageW(h, LVM_GETITEMSTATE, hit, LVIS_SELECTED as isize) != 0;
        it.stateMask = LVIS_SELECTED | LVIS_FOCUSED;
        it.state = if was { LVIS_FOCUSED } else { LVIS_SELECTED | LVIS_FOCUSED };
        SendMessageW(h, LVM_SETITEMSTATE, hit, &it as *const _ as isize);
    } else {
        it.stateMask = LVIS_SELECTED | LVIS_FOCUSED;
        SendMessageW(h, LVM_SETITEMSTATE, usize::MAX, &it as *const _ as isize);
        it.state = LVIS_SELECTED | LVIS_FOCUSED;
        SendMessageW(h, LVM_SETITEMSTATE, hit, &it as *const _ as isize);
    }
    SendMessageW(h, LVM_SETSELECTIONMARK, 0, hit as isize);
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicI32, AtomicUsize, Ordering};

    #[test]
    fn right_click_anywhere_inside_thumbnail_bounds_preserves_selection_and_hits_item() {
        static RCLICK_COUNT: AtomicUsize = AtomicUsize::new(0);
        static RCLICK_ITEM: AtomicI32 = AtomicI32::new(-2);

        unsafe extern "system" fn host_proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
            if m == WM_NOTIFY {
                let nm = &*(lp as *const NMHDR);
                if nm.code == NM_RCLICK {
                    let act = &*(lp as *const NMITEMACTIVATE);
                    RCLICK_COUNT.fetch_add(1, Ordering::Relaxed);
                    RCLICK_ITEM.store(act.iItem, Ordering::Relaxed);
                    return 1;
                }
            }
            DefWindowProcW(h, m, wp, lp)
        }

        unsafe {
            init_scale();
            InitCommonControlsEx(&INITCOMMONCONTROLSEX { dwSize: size_of::<INITCOMMONCONTROLSEX>() as u32, dwICC: ICC_LISTVIEW_CLASSES });
            let inst = GetModuleHandleW(ptr::null());
            let cls = w("RustExplorerGridHitTest");
            let mut wc: WNDCLASSW = std::mem::zeroed();
            wc.lpfnWndProc = Some(host_proc);
            wc.hInstance = inst;
            wc.lpszClassName = cls.as_ptr();
            RegisterClassW(&wc);

            let host = CreateWindowExW(0, cls.as_ptr(), ptr::null(), WS_POPUP, 0, 0, 640, 480, ptr::null_mut(), ptr::null_mut(), inst, ptr::null());
            let list = CreateWindowExW(0, w("SysListView32").as_ptr(), ptr::null(), WS_CHILD | WS_VISIBLE | LVS_ICON | LVS_SHOWSELALWAYS, 0, 0, 600, 440, host, 101 as _, inst, ptr::null());
            let il = ImageList_Create(96, 96, ILC_COLOR32, 4, 4);
            SendMessageW(list, LVM_SETIMAGELIST, LVSIL_NORMAL as usize, il as isize);
            SendMessageW(list, LVM_SETICONSPACING, 0, ((160isize) << 16) | 150isize);
            SetWindowSubclass(list, Some(list_sub), 1, 0);

            for (i, label) in ["Magius3_Capture_Long_Filename_01.png", "Magius3_Capture_Long_Filename_02.png", "c.png"].iter().enumerate() {
                let mut txt = w(label);
                let mut it: LVITEMW = std::mem::zeroed();
                it.mask = LVIF_TEXT;
                it.iItem = i as i32;
                it.pszText = txt.as_mut_ptr();
                SendMessageW(list, LVM_INSERTITEMW, 0, &it as *const _ as isize);
            }
            ST.with_borrow_mut(|s| {
                s.main_list = list;
                s.list = list;
                s.thumbs = true;
                s.grouped_icons = false;
                s.dir = PathBuf::from(r"C:\test");
            });

            // Select items 0 and 1.
            let mut sel: LVITEMW = std::mem::zeroed();
            sel.stateMask = LVIS_SELECTED | LVIS_FOCUSED;
            sel.state = LVIS_SELECTED | LVIS_FOCUSED;
            SendMessageW(list, LVM_SETITEMSTATE, 0, &sel as *const _ as isize);
            SendMessageW(list, LVM_SETITEMSTATE, 1, &sel as *const _ as isize);

            let mut cr: RECT = std::mem::zeroed();
            GetClientRect(list, &mut cr);
            let mut bounds = RECT { left: LVIR_BOUNDS as i32, ..std::mem::zeroed() };
            let mut icon = RECT { left: LVIR_ICON as i32, ..std::mem::zeroed() };
            assert_ne!(SendMessageW(list, LVM_GETITEMRECT, 1, &mut bounds as *mut _ as isize), 0);
            assert_ne!(SendMessageW(list, LVM_GETITEMRECT, 1, &mut icon as *mut _ as isize), 0);

            // 1. Edge pixel inside LVIR_BOUNDS (within the old GRID_CARD_X inset) must hit item 1, NOT HTTRANSPARENT.
            let edge = POINT { x: bounds.left + 1, y: (icon.top + icon.bottom) / 2 };
            assert_eq!(grid_item_at(list, cr, edge), Some(1));
            let mut scr = edge;
            ClientToScreen(list, &mut scr);
            let nc = SendMessageW(list, WM_NCHITTEST, 0, ((scr.y as u16 as isize) << 16) | (scr.x as u16 as isize));
            assert_eq!(nc, HTCLIENT as isize, "edge of visible LVIR_BOUNDS must not fall through to parent bg_menu");

            // 2. Find an interior padding pixel inside LVIR_BOUNDS where native LVM_HITTEST returns -1
            // (e.g. beside the icon or between icon and label).
            let mut pad_pt = None;
            for y in bounds.top..bounds.bottom {
                for x in bounds.left..bounds.right {
                    let p = POINT { x, y };
                    if native_hit(list, p) < 0 {
                        pad_pt = Some(p);
                        break;
                    }
                }
                if pad_pt.is_some() { break; }
            }
            let pad = pad_pt.expect("expected padding inside LVIR_BOUNDS where native LVM_HITTEST misses");
            assert_eq!(grid_item_at(list, cr, pad), Some(1));

            // Right-clicking that padding must keep BOTH items 0 and 1 selected and fire NM_RCLICK for item 1.
            RCLICK_COUNT.store(0, Ordering::Relaxed);
            RCLICK_ITEM.store(-2, Ordering::Relaxed);
            let lp = ((pad.y as u16 as isize) << 16) | (pad.x as u16 as isize);
            SendMessageW(list, WM_RBUTTONDOWN, 2, lp);
            SendMessageW(list, WM_RBUTTONUP, 0, lp);
            assert_eq!(RCLICK_COUNT.load(Ordering::Relaxed), 1);
            assert_eq!(RCLICK_ITEM.load(Ordering::Relaxed), 1);
            let still_sel: Vec<usize> = (0..3).filter(|&i| SendMessageW(list, LVM_GETITEMSTATE, i, LVIS_SELECTED as isize) != 0).collect();
            assert_eq!(still_sel, vec![0, 1], "multi-selection must remain intact on right-click");

            // 3. Genuine empty background below all cards still returns None / HTTRANSPARENT.
            let empty = POINT { x: cr.right - 10, y: cr.bottom - 10 };
            assert_eq!(grid_item_at(list, cr, empty), None);
            let mut escr = empty;
            ClientToScreen(list, &mut escr);
            let enc = SendMessageW(list, WM_NCHITTEST, 0, ((escr.y as u16 as isize) << 16) | (escr.x as u16 as isize));
            assert_eq!(enc, HTTRANSPARENT as isize);

            ST.with_borrow_mut(|s| { s.main_list = ptr::null_mut(); s.list = ptr::null_mut(); s.thumbs = false; });
            DestroyWindow(host);
            ImageList_Destroy(il);
        }
    }
}
