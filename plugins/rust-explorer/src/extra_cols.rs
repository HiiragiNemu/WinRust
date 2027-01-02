//! Configurable Details-view columns: toggleable base & extra columns, drag-and-drop column order persistence,
//! and Windows Explorer-style header right-click menu ("Size Column to Fit", "Size All Columns to Fit", checkboxes).
//! Canonical column IDs (`0..=9`) stay stable across sorting and `folders.txt`:
//! 0 = Name, 1 = Date modified, 2 = Type, 3 = Size, 4 = Availability,
//! 5 = Date created, 6 = Length, 7 = Dimensions, 8 = Frame rate, 9 = Total bitrate.

use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
};
use windows_sys::Win32::{
    Foundation::{HWND, POINT},
    Graphics::Gdi::{InvalidateRect, ScreenToClient},
    UI::{Controls::*, WindowsAndMessaging::*},
};
use winrust_common::tr;

use crate::{ST, exact, media_props, menu, put, sort_extra, ui, w};

pub(crate) const COL_NAME: usize = 0;
pub(crate) const COL_MODIFIED: usize = 1;
pub(crate) const COL_TYPE: usize = 2;
pub(crate) const COL_SIZE: usize = 3;
pub(crate) const COL_AVAILABILITY: usize = 4;
pub(crate) const COL_CREATED: usize = sort_extra::CREATED_COL; // 5
pub(crate) const COL_LENGTH: usize = sort_extra::DURATION_COL; // 6
pub(crate) const COL_DIMENSIONS: usize = 7;
pub(crate) const COL_FPS: usize = 8;
pub(crate) const COL_BITRATE: usize = 9;

/// Base columns enabled by default (can be unchecked in the header menu to hide them, like Explorer).
const DEFAULT_BASE_IDS: [usize; 3] = [COL_MODIFIED, COL_TYPE, COL_SIZE];
/// Contextual columns shown automatically only when relevant (cloud items for Availability;
/// >=50% direct audio/video files for Length), and explicitly overridable via `columns.txt`.
const AUTO_IDS: [usize; 2] = [COL_AVAILABILITY, COL_LENGTH];
/// All toggleable columns shown in the Details header context menu.
pub(crate) const TOGGLEABLE_IDS: [usize; 9] = [
    COL_MODIFIED, COL_TYPE, COL_SIZE, COL_AVAILABILITY,
    COL_CREATED, COL_LENGTH, COL_DIMENSIONS, COL_FPS, COL_BITRATE,
];
/// Opt-in / override-enableable columns (`columns.txt` plain key forces them ON).
pub(crate) const EXTRA_IDS: [usize; 6] = [COL_AVAILABILITY, COL_CREATED, COL_LENGTH, COL_DIMENSIONS, COL_FPS, COL_BITRATE];
/// Columns that can be explicitly hidden via `-key` in `columns.txt`.
const HIDEABLE_IDS: [usize; 5] = [COL_MODIFIED, COL_TYPE, COL_SIZE, COL_AVAILABILITY, COL_LENGTH];

/// Row fields passed to `cell_text` when formatting a Details column.
pub(crate) struct CellRow<'a> {
    pub(crate) dir: &'a Path,
    pub(crate) row_idx: usize,
    pub(crate) name: &'a str,
    pub(crate) is_dir: bool,
    pub(crate) size: u64,
    pub(crate) time: u64,
    pub(crate) avail: u8,
    pub(crate) duration: Option<u64>,
}

fn config_file() -> PathBuf { crate::place_file().with_file_name("columns.txt") }
fn order_file() -> PathBuf { crate::place_file().with_file_name("col-order.txt") }

fn col_key(id: usize) -> Option<&'static str> {
    match id {
        COL_NAME => Some("name"),
        COL_MODIFIED => Some("modified"),
        COL_TYPE => Some("type"),
        COL_SIZE => Some("size"),
        COL_AVAILABILITY => Some("availability"),
        COL_CREATED => Some("created"),
        COL_LENGTH => Some("length"),
        COL_DIMENSIONS => Some("dimensions"),
        COL_FPS => Some("fps"),
        COL_BITRATE => Some("bitrate"),
        _ => None,
    }
}

fn parse_key(s: &str) -> Option<usize> {
    match s.trim().to_ascii_lowercase().as_str() {
        "name" => Some(COL_NAME),
        "modified" => Some(COL_MODIFIED),
        "type" => Some(COL_TYPE),
        "size" => Some(COL_SIZE),
        "availability" => Some(COL_AVAILABILITY),
        "created" => Some(COL_CREATED),
        "length" => Some(COL_LENGTH),
        "dimensions" => Some(COL_DIMENSIONS),
        "fps" => Some(COL_FPS),
        "bitrate" => Some(COL_BITRATE),
        _ => None,
    }
}

/// Parses `columns.txt`: plain keys force extra/contextual columns ON (`created`, `fps`, `length`, `availability`, ...),
/// while `-modified`, `-type`, `-size`, `-availability`, `-length` explicitly hide base or contextual auto-columns.
pub(crate) fn parse_columns_config(text: &str) -> (Vec<usize>, Vec<usize>) {
    let (mut extra, mut hidden_base) = (Vec::new(), Vec::new());
    for line in text.lines() {
        let s = line.trim();
        if let Some(rest) = s.strip_prefix('-') {
            if let Some(id) = parse_key(rest)
                && HIDEABLE_IDS.contains(&id)
                && !hidden_base.contains(&id)
            {
                hidden_base.push(id);
            }
        } else if let Some(id) = parse_key(s)
            && EXTRA_IDS.contains(&id)
            && !extra.contains(&id)
        {
            extra.push(id);
        }
    }
    extra.sort_unstable();
    hidden_base.sort_unstable();
    (extra, hidden_base)
}

pub(crate) fn format_columns_config(extra: &[usize], hidden_base: &[usize]) -> String {
    let mut out = String::new();
    for &id in hidden_base {
        if let Some(k) = col_key(id) { out.push('-'); out.push_str(k); out.push('\n'); }
    }
    for &id in extra {
        if let Some(k) = col_key(id) { out.push_str(k); out.push('\n'); }
    }
    out
}

pub(crate) fn parse_order(text: &str) -> Vec<usize> {
    let mut out = Vec::new();
    for line in text.lines() {
        if let Some(id) = parse_key(line)
            && !out.contains(&id)
        {
            out.push(id);
        }
    }
    out
}

pub(crate) fn format_order(ids: &[usize]) -> String {
    let mut out = String::new();
    for &id in ids {
        if let Some(k) = col_key(id) { out.push_str(k); out.push('\n'); }
    }
    out
}

struct ColState {
    extra: Vec<usize>,
    hidden_base: Vec<usize>,
    order: Vec<usize>,
    loaded: bool,
}

static STATE: OnceLock<Mutex<ColState>> = OnceLock::new();

fn state() -> &'static Mutex<ColState> {
    STATE.get_or_init(|| Mutex::new(ColState { extra: Vec::new(), hidden_base: Vec::new(), order: Vec::new(), loaded: false }))
}

fn ensure_loaded(st: &mut ColState) {
    if st.loaded { return; }
    st.loaded = true;
    if cfg!(test) { return; }
    if let Ok(text) = fs::read_to_string(config_file()) {
        let (extra, hidden_base) = parse_columns_config(&text);
        st.extra = extra;
        st.hidden_base = hidden_base;
    }
    if let Ok(text) = fs::read_to_string(order_file()) {
        st.order = parse_order(&text);
    }
}

struct SyncedCols {
    list: isize,
    drives: bool,
    recent: bool,
    cols: Vec<usize>,
    order: Vec<i32>,
}

thread_local! {
    static AUTO_AVAIL: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static AUTO_LENGTH: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static LAST_SYNC: std::cell::RefCell<Option<SyncedCols>> = const { std::cell::RefCell::new(None) };
}

/// True when at least one direct non-header item in the current folder carries a Cloud Files availability state.
pub(crate) fn has_cloud_availability<'a>(rows: impl Iterator<Item = &'a crate::Row>) -> bool {
    rows.into_iter().any(|r| !r.hdr && r.avail != crate::availability::NONE)
}

/// True when direct audio/video files make up at least 50% of all direct non-header entries
/// (subdirectories + direct files, without recursing into subdirectories) in the current folder.
pub(crate) fn is_media_majority<'a>(rows: impl Iterator<Item = &'a crate::Row>) -> bool {
    let (mut total, mut media) = (0usize, 0usize);
    for r in rows {
        if r.hdr { continue; }
        total += 1;
        if !r.dir {
            let p = Path::new(&r.name);
            if media_props::is_audio(p) || media_props::is_video(p) {
                media += 1;
            }
        }
    }
    total > 0 && media > 0 && media * 2 >= total
}

/// Updates contextual auto-column flags (`Availability` for cloud folders, `Length` for >=50% direct media folders)
/// from the active folder's direct rows without holding `ST` across paints.
pub(crate) fn update_auto_flags(dir: &Path, rows: &[crate::Row], hidden: &[Vec<crate::Row>]) {
    if crate::this_pc(dir) || crate::is_home(dir) || crate::is_network(dir) {
        AUTO_AVAIL.set(false);
        AUTO_LENGTH.set(false);
        return;
    }
    let all = || rows.iter().chain(hidden.iter().flatten());
    AUTO_AVAIL.set(has_cloud_availability(all()));
    AUTO_LENGTH.set(is_media_majority(all()));
}

/// Clears cached `sync_listview_columns` snapshot (used when a column setting or order changes explicitly).
pub(crate) fn invalidate_sync_cache() {
    LAST_SYNC.with_borrow_mut(|s| *s = None);
}

fn resolve_active_cols(extra: &[usize], hidden_base: &[usize], auto_avail: bool, auto_length: bool) -> Vec<usize> {
    let mut cols = vec![COL_NAME];
    for &id in &DEFAULT_BASE_IDS {
        if !hidden_base.contains(&id) { cols.push(id); }
    }
    let show_auto = |id: usize, auto: bool| {
        extra.contains(&id) || (auto && !hidden_base.contains(&id))
    };
    if show_auto(COL_AVAILABILITY, auto_avail) { cols.push(COL_AVAILABILITY); }
    for &id in &[COL_CREATED, COL_LENGTH, COL_DIMENSIONS, COL_FPS, COL_BITRATE] {
        let on = if id == COL_LENGTH { show_auto(COL_LENGTH, auto_length) } else { extra.contains(&id) };
        if on { cols.push(id); }
    }
    cols
}

/// Enabled extra column IDs (for Sort menu: includes active auto-Length when in a media folder).
pub(crate) fn enabled_extra() -> Vec<usize> {
    if cfg!(test) { return Vec::new(); }
    let active = active_cols(false);
    [COL_CREATED, COL_LENGTH, COL_DIMENSIONS, COL_FPS, COL_BITRATE]
        .into_iter()
        .filter(|id| active.contains(id))
        .collect()
}

/// Active column IDs in ListView subitem order: `[0, 1, 2, 3, 4]` on This PC, or Name + active columns in folders.
pub(crate) fn active_cols(drives: bool) -> Vec<usize> {
    if drives || cfg!(test) {
        return vec![COL_NAME, COL_MODIFIED, COL_TYPE, COL_SIZE, COL_AVAILABILITY];
    }
    let mut g = state().lock().unwrap_or_else(|e| e.into_inner());
    ensure_loaded(&mut g);
    resolve_active_cols(&g.extra, &g.hidden_base, AUTO_AVAIL.get(), AUTO_LENGTH.get())
}

/// Canonical column ID for ListView subitem `sub`.
pub(crate) fn id_at(sub: usize, drives: bool) -> usize {
    active_cols(drives).get(sub).copied().unwrap_or(sub)
}

/// True when `col_id` is right-aligned in Details view.
pub(crate) fn right_aligned(col_id: usize) -> bool {
    matches!(col_id, COL_SIZE | COL_LENGTH | COL_FPS | COL_BITRATE)
}

/// Localized header title for any column ID `0..=9`.
pub(crate) fn title(col_id: usize) -> &'static str {
    match col_id {
        COL_NAME => tr!("rust_explorer.name_3"),
        COL_MODIFIED => tr!("rust_explorer.date_modified_4"),
        COL_TYPE => tr!("rust_explorer.type_3"),
        COL_SIZE => tr!("rust_explorer.size_3"),
        COL_AVAILABILITY => crate::availability::label(),
        COL_CREATED => sort_extra::created_label(),
        COL_LENGTH => sort_extra::duration_label(),
        COL_DIMENSIONS => tr!("rust_explorer.col_dimensions"),
        COL_FPS => tr!("rust_explorer.col_frame_rate"),
        COL_BITRATE => tr!("rust_explorer.col_total_bitrate"),
        _ => "",
    }
}

/// Short status-bar sort label for column ID `0..=9`.
pub(crate) fn status_label(col_id: usize) -> &'static str {
    match col_id {
        COL_NAME => tr!("rust_explorer.name_3"),
        COL_MODIFIED => tr!("rust_explorer.date"),
        COL_TYPE => tr!("rust_explorer.type_3"),
        COL_SIZE => tr!("rust_explorer.size_3"),
        _ => title(col_id),
    }
}

/// Default initial width (in logical DIP) for any column.
pub(crate) fn default_width_dip(col_id: usize) -> i32 {
    match col_id {
        COL_NAME => 360,
        COL_MODIFIED => 160,
        COL_TYPE => 140,
        COL_SIZE => 96,
        COL_AVAILABILITY => 150,
        COL_CREATED => 148,
        COL_LENGTH => 84,
        COL_DIMENSIONS => 104,
        COL_FPS => 88,
        COL_BITRATE => 104,
        _ => 100,
    }
}

/// Representative localized width sample string so columns are wide enough even before async metadata finishes loading.
pub(crate) fn sample_text(col_id: usize) -> String {
    match col_id {
        COL_CREATED => "2026-12-28 23:59".to_string(),
        COL_LENGTH => "00:00:00".to_string(),
        COL_DIMENSIONS => media_props::format_dims(3840, 2160),
        COL_FPS => media_props::format_fps(60_000),
        COL_BITRATE => media_props::format_bitrate(99_999_000),
        _ => String::new(),
    }
}

/// Formats the cell text for extra column `col_id` (`5..=9`). Uses `Row.duration` first for Length
/// and queues async metadata loading if not cached yet.
pub(crate) fn cell_text(main_hwnd: isize, row: &CellRow<'_>, col_id: usize, days: Option<&ui::Days>) -> String {
    let full = exact::row_path(row.dir, row.name);
    if col_id == COL_CREATED {
        let ct = media_props::created_of(&full, false);
        if ct == 0 { return String::new(); }
        let s = crate::date_text(ct);
        return match days {
            Some(d) => ui::friendly_date_in(s, d),
            None => ui::friendly_date(ct),
        };
    }
    if row.is_dir || row.size == crate::SIZE_UNKNOWN { return String::new(); }
    if col_id == COL_LENGTH
        && let Some(dur) = row.duration.filter(|&d| d > 0) {
        return media_props::format_duration(dur);
    }
    if let Some(meta) = media_props::get_cached(&full, row.size, row.time) {
        return match col_id {
            COL_DIMENSIONS => meta.dims().map_or_else(String::new, |(w, h)| media_props::format_dims(w, h)),
            COL_LENGTH => meta.duration_100ns.filter(|&d| d > 0).map_or_else(String::new, media_props::format_duration),
            COL_FPS => meta.fps_milli.filter(|&f| f > 0).map_or_else(String::new, media_props::format_fps),
            COL_BITRATE => meta.effective_total_bitrate().map_or_else(String::new, media_props::format_bitrate),
            _ => String::new(),
        };
    }
    if main_hwnd != 0
        && row.avail != crate::availability::ONLINE
        && media_props::is_media_file(&full)
        && crate::zipx::split_zip(row.dir).is_none()
        && !crate::sh::is_portable(&row.dir.to_path_buf())
        && !row.dir.to_string_lossy().starts_with(r"\\")
    {
        media_props::request_async(main_hwnd, row.row_idx, full, row.size, row.time);
    }
    String::new()
}

fn toggle_in_state(extra: &mut Vec<usize>, hidden_base: &mut Vec<usize>, col_id: usize, auto_avail: bool, auto_length: bool) -> bool {
    if !TOGGLEABLE_IDS.contains(&col_id) { return false; }
    if DEFAULT_BASE_IDS.contains(&col_id) {
        if let Some(pos) = hidden_base.iter().position(|&c| c == col_id) {
            hidden_base.remove(pos);
        } else {
            hidden_base.push(col_id);
            hidden_base.sort_unstable();
        }
        return true;
    }
    if AUTO_IDS.contains(&col_id) {
        let auto_on = if col_id == COL_AVAILABILITY { auto_avail } else { auto_length };
        let currently_on = extra.contains(&col_id) || (auto_on && !hidden_base.contains(&col_id));
        extra.retain(|&c| c != col_id);
        hidden_base.retain(|&c| c != col_id);
        if currently_on {
            if auto_on {
                hidden_base.push(col_id);
                hidden_base.sort_unstable();
            }
        } else if !auto_on {
            extra.push(col_id);
            extra.sort_unstable();
        }
        return true;
    }
    if let Some(pos) = extra.iter().position(|&c| c == col_id) {
        extra.remove(pos);
    } else {
        extra.push(col_id);
        extra.sort_unstable();
    }
    true
}

/// Toggles any non-Name column (`1..=9`) and persists the selection to `%APPDATA%\rust-explorer\columns.txt`.
pub(crate) fn toggle(col_id: usize) -> bool {
    if !TOGGLEABLE_IDS.contains(&col_id) { return false; }
    let (extra, hidden_base) = {
        let mut g = state().lock().unwrap_or_else(|e| e.into_inner());
        let st = &mut *g;
        ensure_loaded(st);
        if !toggle_in_state(&mut st.extra, &mut st.hidden_base, col_id, AUTO_AVAIL.get(), AUTO_LENGTH.get()) {
            return false;
        }
        (st.extra.clone(), st.hidden_base.clone())
    };
    invalidate_sync_cache();
    let f = config_file();
    if let Some(p) = f.parent() { let _ = fs::create_dir_all(p); }
    let _ = fs::write(&f, format_columns_config(&extra, &hidden_base));
    true
}

/// Returns the current visual display order (`order[visual_pos] = subitem_index`) of `list`.
pub(crate) unsafe fn column_order_array(list: HWND, ncols: usize) -> Vec<usize> {
    if list.is_null() || ncols == 0 { return Vec::new(); }
    let mut raw = vec![0i32; ncols];
    let ok = put(list, LVM_GETCOLUMNORDERARRAY, ncols, raw.as_mut_ptr() as isize) != 0;
    if ok && raw.iter().all(|&v| v >= 0 && (v as usize) < ncols) {
        let mut seen = vec![false; ncols];
        if raw.iter().all(|&v| !std::mem::replace(&mut seen[v as usize], true)) {
            return raw.into_iter().map(|v| v as usize).collect();
        }
    }
    (0..ncols).collect()
}

fn visual_order_for(active: &[usize], saved_ids: &[usize]) -> Vec<i32> {
    let mut order: Vec<i32> = Vec::with_capacity(active.len());
    for &cid in saved_ids {
        if let Some(sub) = active.iter().position(|&c| c == cid) {
            order.push(sub as i32);
        }
    }
    for sub in 0..active.len() {
        let v = sub as i32;
        if !order.contains(&v) { order.push(v); }
    }
    order
}

/// Persists the current header drag-and-drop visual order to `col-order.txt` and repaints the list.
pub(crate) unsafe fn on_column_reordered(h: HWND) {
    let list = ST.with_borrow(|st| st.main_list);
    if list.is_null() { return; }
    let drives = ST.with_borrow(|st| crate::this_pc(&st.dir)) && !ui::searching();
    if !drives {
        let active = active_cols(false);
        let vis = unsafe { column_order_array(list, active.len()) };
        let ids: Vec<usize> = vis.into_iter().filter_map(|sub| active.get(sub).copied()).collect();
        if !ids.is_empty() {
            {
                let mut g = state().lock().unwrap_or_else(|e| e.into_inner());
                ensure_loaded(&mut g);
                g.order = ids.clone();
            }
            let f = order_file();
            if let Some(p) = f.parent() { let _ = fs::create_dir_all(p); }
            let _ = fs::write(&f, format_order(&ids));
            invalidate_sync_cache();
        }
    }
    unsafe { InvalidateRect(list, std::ptr::null(), 0); }
    let _ = h;
}

fn has_custom_order() -> bool {
    let mut g = state().lock().unwrap_or_else(|e| e.into_inner());
    ensure_loaded(&mut g);
    !g.order.is_empty()
}

unsafe fn reset_column_order(list: HWND) {
    {
        let mut g = state().lock().unwrap_or_else(|e| e.into_inner());
        ensure_loaded(&mut g);
        g.order.clear();
    }
    let _ = fs::remove_file(order_file());
    invalidate_sync_cache();
    let active = active_cols(false);
    let mut order: Vec<i32> = (0..active.len() as i32).collect();
    put(list, LVM_SETCOLUMNORDERARRAY, order.len(), order.as_mut_ptr() as isize);
    unsafe { InvalidateRect(list, std::ptr::null(), 0); }
}

/// Synchronizes `SysListView32` columns beyond Name (`1..`) to match `active_cols(drives)` and applies saved order.
/// Skips completely when the active column set, labels, and visual order already match `list` so reloads never
/// flash column order or reset measured widths back to `default_width_dip`.
pub(crate) unsafe fn sync_listview_columns(list: HWND, drives: bool) {
    if list.is_null() { return; }
    let hdr = put(list, LVM_GETHEADER, 0, 0) as HWND;
    if hdr.is_null() { return; }
    let cur_count = put(hdr, HDM_GETITEMCOUNT, 0, 0).max(0) as usize;
    let want = active_cols(drives);
    let recent = ui::recent();
    let saved_order = if drives {
        Vec::new()
    } else {
        let mut g = state().lock().unwrap_or_else(|e| e.into_inner());
        ensure_loaded(&mut g);
        g.order.clone()
    };
    let want_order = if drives { (0..want.len() as i32).collect() } else { visual_order_for(&want, &saved_order) };
    let unchanged = LAST_SYNC.with_borrow(|last| {
        last.as_ref().is_some_and(|s| {
            s.list == list as isize && s.drives == drives && s.recent == recent
                && s.cols == want && s.order == want_order && cur_count == want.len()
        })
    });
    if unchanged { return; }

    let prev_cols = LAST_SYNC.with_borrow(|last| {
        last.as_ref().filter(|s| s.list == list as isize).map(|s| s.cols.clone()).unwrap_or_default()
    });
    put(list, WM_SETREDRAW, 0, 0);
    if cur_count > 0 {
        let mut identity: Vec<i32> = (0..cur_count as i32).collect();
        put(list, LVM_SETCOLUMNORDERARRAY, identity.len(), identity.as_mut_ptr() as isize);
    }
    for idx in (want.len()..cur_count).rev() {
        put(list, LVM_DELETECOLUMN, idx, 0);
    }
    for (idx, &cid) in want.iter().enumerate().skip(1) {
        let label = if drives {
            match cid {
                COL_MODIFIED => ui::free_label(),
                COL_SIZE => tr!("rust_explorer.capacity"),
                COL_AVAILABILITY => crate::availability::header(true),
                _ => title(cid),
            }
        } else if cid == COL_MODIFIED && recent {
            crate::finding::opened_label()
        } else {
            title(cid)
        };
        let mut text = w(label);
        let same_slot = idx < cur_count && prev_cols.get(idx) == Some(&cid);
        let col = LVCOLUMNW {
            mask: if same_slot { LVCF_TEXT | LVCF_FMT } else { LVCF_TEXT | LVCF_WIDTH | LVCF_FMT },
            fmt: if right_aligned(cid) { LVCFMT_RIGHT } else { LVCFMT_LEFT },
            cx: ui::sc(default_width_dip(cid)),
            pszText: text.as_mut_ptr(),
            ..Default::default()
        };
        if idx < cur_count {
            put(list, LVM_SETCOLUMNW, idx, &col as *const _ as isize);
        } else {
            put(list, LVM_INSERTCOLUMNW, idx, &col as *const _ as isize);
        }
    }
    if !drives {
        let mut order = want_order.clone();
        put(list, LVM_SETCOLUMNORDERARRAY, order.len(), order.as_mut_ptr() as isize);
    }
    put(list, WM_SETREDRAW, 1, 0);
    LAST_SYNC.with_borrow_mut(|s| {
        *s = Some(SyncedCols { list: list as isize, drives, recent, cols: want, order: want_order });
    });
}

/// Shows the Windows Explorer-style Details header context menu:
/// Size Column to Fit, Size All Columns to Fit, Fit Columns to Window, column checkboxes, and Reset column order.
pub(crate) unsafe fn show_header_menu(hdr: HWND, screen_pt: POINT) {
    let list = unsafe { GetParent(hdr) };
    let main = unsafe { GetParent(list) };
    if list.is_null() || main.is_null() { return; }
    let drives = ST.with_borrow(|st| crate::this_pc(&st.dir)) && !ui::searching();
    let mut client_pt = screen_pt;
    unsafe { ScreenToClient(hdr, &mut client_pt); }
    let mut ht: HDHITTESTINFO = unsafe { std::mem::zeroed() };
    ht.pt = client_pt;
    put(hdr, HDM_HITTEST, 0, &mut ht as *mut _ as isize);
    let clicked_sub = usize::try_from(ht.iItem).ok();

    const ID_FIT_ONE: usize = 100;
    const ID_FIT_ALL: usize = 101;
    const ID_RESET_ORDER: usize = 102;
    const ID_FIT_WINDOW: usize = 103;

    let active = active_cols(drives);
    let custom_order = !drives && has_custom_order();
    let fitted_active = ui::fitted::active();
    let picked = unsafe {
        let m = CreatePopupMenu();
        if let Some(sub) = clicked_sub && let Some(&cid) = active.get(sub) {
            let col_name = if drives {
                match cid {
                    COL_MODIFIED => ui::free_label(),
                    COL_SIZE => tr!("rust_explorer.capacity"),
                    _ => title(cid),
                }
            } else {
                title(cid)
            };
            menu::item(m, ID_FIT_ONE, "\u{E9A6}", &format!("{} ({col_name})", tr!("rust_explorer.size_column_to_fit")), false);
        }
        menu::item(m, ID_FIT_ALL, "\u{E90C}", tr!("rust_explorer.size_all_columns_to_fit"), false);
        if fitted_active {
            menu::item(m, ID_FIT_WINDOW, "\u{E73F}", tr!("rust_explorer.fit_columns_to_window"), false);
        }
        if !drives {
            menu::sep(m);
            for (i, &cid) in TOGGLEABLE_IDS.iter().enumerate() {
                menu::item(m, i + 1, "", title(cid), active.contains(&cid));
            }
            if custom_order {
                menu::sep(m);
                menu::item(m, ID_RESET_ORDER, "\u{E72C}", tr!("rust_explorer.reset_column_order"), false);
            }
        }
        menu::track_at(main, m, Some(screen_pt)) as usize
    };
    match picked {
        ID_FIT_ONE => if let Some(sub) = clicked_sub { unsafe { ui::auto_fit_column(list, sub); } }
        ID_FIT_ALL => unsafe { ui::auto_fit_all_columns(list); }
        ID_FIT_WINDOW => unsafe { ui::fit_all_to_window(list); }
        ID_RESET_ORDER => unsafe { reset_column_order(list); }
        id if id >= 1 => {
            if let Some(&cid) = TOGGLEABLE_IDS.get(id - 1)
                && toggle(cid)
            {
                unsafe {
                    sync_listview_columns(list, false);
                    ui::measure_columns(list, false);
                    InvalidateRect(list, std::ptr::null(), 0);
                }
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_formats_extra_and_hidden_base_columns() {
        let (extra, hidden) = parse_columns_config("-size\n-availability\nfps\ncreated\njunk\n-TYPE\nFPS\nbitrate\n");
        assert_eq!(extra, vec![COL_CREATED, COL_FPS, COL_BITRATE]);
        assert_eq!(hidden, vec![COL_TYPE, COL_SIZE, COL_AVAILABILITY]);
        assert_eq!(format_columns_config(&extra, &hidden), "-type\n-size\n-availability\ncreated\nfps\nbitrate\n");
    }

    #[test]
    fn visual_order_places_saved_columns_first_and_appends_new_ones() {
        let active = [COL_NAME, COL_MODIFIED, COL_TYPE, COL_SIZE, COL_AVAILABILITY, COL_FPS];
        let saved = [COL_MODIFIED, COL_SIZE, COL_NAME];
        assert_eq!(visual_order_for(&active, &saved), vec![1, 3, 0, 2, 4, 5]);
    }

    #[test]
    fn alignment_and_titles_cover_all_columns() {
        assert!(right_aligned(COL_SIZE) && right_aligned(COL_LENGTH) && right_aligned(COL_FPS) && right_aligned(COL_BITRATE));
        assert!(!right_aligned(COL_NAME) && !right_aligned(COL_MODIFIED) && !right_aligned(COL_AVAILABILITY) && !right_aligned(COL_CREATED) && !right_aligned(COL_DIMENSIONS));
        for id in 0..=9 {
            assert!(!title(id).is_empty(), "col {id} missing title");
            assert!(!status_label(id).is_empty(), "col {id} missing status label");
        }
    }

    #[test]
    fn cell_text_does_not_reborrow_st_when_called_from_getdispinfo() {
        ST.with_borrow_mut(|_guard| {
            let row = CellRow { dir: Path::new(r"C:\Videos"), row_idx: 0, name: "clip.mp4", is_dir: false, size: 12_345, time: 99, avail: 0, duration: Some(90 * 10_000_000) };
            assert_eq!(cell_text(0, &row, COL_LENGTH, None), "00:01:30");
            let mtp_row = CellRow { dir: Path::new(r"Portable devices\Phone\Music"), row_idx: 0, name: "song.flac", is_dir: false, size: 12_345, time: 99, avail: 0, duration: None };
            assert_eq!(cell_text(1, &mtp_row, COL_LENGTH, None), "");
            let zip_row = CellRow { dir: Path::new(r"C:\archive.zip\sub"), row_idx: 0, name: "clip.mp4", is_dir: false, size: 12_345, time: 99, avail: 0, duration: None };
            assert_eq!(cell_text(1, &zip_row, COL_FPS, None), "");
        });
    }

    #[test]
    fn availability_is_off_for_local_folders_and_auto_on_for_cloud_folders() {
        let mk = |name: &str, dir: bool, avail: u8| crate::Row {
            avail, display_date: None, name: name.into(), dir, size: 100, time: 1, created: 0, duration: None, icon: -1, thumb: -2, hdr: false, grp: 0,
        };
        let local = [mk("Album 1", true, 0), mk("song.flac", false, 0)];
        assert!(!has_cloud_availability(local.iter()));
        assert_eq!(resolve_active_cols(&[], &[], false, false), vec![COL_NAME, COL_MODIFIED, COL_TYPE, COL_SIZE]);

        let cloud = [mk("Album 1", true, 0), mk("cloud.txt", false, crate::availability::ONLINE)];
        assert!(has_cloud_availability(cloud.iter()));
        assert_eq!(resolve_active_cols(&[], &[], true, false), vec![COL_NAME, COL_MODIFIED, COL_TYPE, COL_SIZE, COL_AVAILABILITY]);
    }

    #[test]
    fn length_auto_column_requires_at_least_half_direct_media_entries() {
        let mk = |name: &str, dir: bool| crate::Row {
            avail: 0, display_date: None, name: name.into(), dir, size: 100, time: 1, created: 0, duration: None, icon: -1, thumb: -2, hdr: false, grp: 0,
        };
        let mostly_dirs = [mk("Dir1", true), mk("Dir2", true), mk("Dir3", true), mk("song.mp3", false)];
        assert!(!is_media_majority(mostly_dirs.iter()));
        let half_media = [mk("Dir1", true), mk("song.flac", false)];
        assert!(is_media_majority(half_media.iter()));
    }
}
