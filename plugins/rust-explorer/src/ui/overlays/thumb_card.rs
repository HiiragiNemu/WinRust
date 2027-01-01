//! Custom rounded thumbnail cards (`LV_VIEW_ICON`) with real clickable marquee gutters between items
//! and seamless untruncated expanded labels for focused selected items (beyond ComCtl32's 6-line cap).
#![allow(unsafe_op_in_unsafe_fn)]
use super::*;

thread_local! {
    /// Previous expanded selected thumbnail card rect painted beyond the 2-line cell bounds, so changing
    /// selection, focus, hover, or scroll cleanly invalidates the extended area with zero ghost pixels.
    static LAST_EXPANDED: Cell<Option<(isize, RECT)>> = const { Cell::new(None) };
}

/// Invalidates any previously painted expanded thumbnail label overlay on `list`.
pub(crate) unsafe fn invalidate_expanded_label(list: HWND) {
    if let Some((prev_hwnd, prev_rect)) = LAST_EXPANDED.get()
        && prev_hwnd == list as isize
    {
        LAST_EXPANDED.set(None);
        InvalidateRect(list, &prev_rect, 0);
    }
}

/// Repaints the active expanded card (if any) when hover enters or leaves it so the whole card shifts tint uniformly.
pub(crate) unsafe fn invalidate_expanded_if_needed(list: HWND) {
    if let Some((prev_hwnd, prev_rect)) = LAST_EXPANDED.get()
        && prev_hwnd == list as isize
    {
        InvalidateRect(list, &prev_rect, 0);
    }
}

/// Paints a single `LV_VIEW_ICON` thumbnail card inside `thumb_card_rect(bounds)`, leaving real empty
/// `grid_gap_x` gutters between adjacent cards for effortless marquee drag-selection. Returns `Some(CDRF_SKIPDEFAULT)`
/// when handled, or `None` to fall back to native painting (e.g. Small Icons, List view, or desktop).
pub(crate) unsafe fn draw_thumb_item(list: HWND, cd: &NMLVCUSTOMDRAW, grouped: bool) -> Option<LRESULT> {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetFocus;
    if desk() || drive_tiles::on(list) { return None; }
    if SendMessageW(list, LVM_GETVIEW, 0, 0) as u32 != LV_VIEW_ICON { return None; }
    let i = cd.nmcd.dwItemSpec;
    let main = GetParent(list);
    let item_info = ST.with(|c| {
        let mut st = c.try_borrow_mut().ok()?;
        if !st.thumbs || viewmode::compact_icon() || (this_pc(&st.dir) && !searching()) { return None; }
        let full_paths = searching() || is_home(&st.dir);
        let State { dir, rows, labels, himl, ghiml, .. } = &mut *st;
        let n = rows.len();
        let r = rows.get_mut(i)?;
        if r.hdr { return None; }
        let no_thumbs = icons_only::on();
        if !no_thumbs {
            crate::handlers::ask_picture(main, dir, r, i);
            if matches!(r.thumb, -2 | -1) { crate::handlers::look_soon(list, i); }
        }
        let target_himl = if grouped { *ghiml } else { *himl };
        let img = if !no_thumbs && r.thumb >= 0 {
            Some(r.thumb)
        } else {
            None
        };
        let fallback = img.is_none().then(|| (r.icon, r.dir, (r.icon < 0).then(|| (dir.clone(), r.name.clone(), r.dir))));
        let full = display_label(&r.name, false, full_paths, r.dir);
        if labels.len() != n { labels.resize(n, String::new()); }
        let cached_short = labels[i].clone();
        let clip_state = if crate::clipcue::any() {
            crate::clipcue::state(&crate::exact::row_path(dir, &r.name))
        } else {
            crate::clipcue::NONE
        };
        Some((target_himl, img, fallback, full, cached_short, clip_state))
    })?;
    let (target_himl, img_opt, fallback, full, mut short_label, clip_state) = item_info;
    let img = match img_opt {
        Some(idx) => idx,
        None => {
            let Some((cached, is_dir, fetch)) = fallback else { return Some(CDRF_SKIPDEFAULT as isize) };
            let sys = match fetch {
                Some((dir, name, is_dir)) => icon_soon(main, &dir, i, &name, is_dir),
                None => cached,
            };
            thumbicons::thumb_icon(main, target_himl, grouped, sys, is_dir, Some(i)).unwrap_or(I_IMAGENONE)
        }
    };

    let dc = cd.nmcd.hdc;
    let mut bounds = RECT { left: LVIR_BOUNDS as i32, ..std::mem::zeroed() };
    let mut icon_rc = RECT { left: LVIR_ICON as i32, ..std::mem::zeroed() };
    let mut label_rc = RECT { left: LVIR_LABEL as i32, ..std::mem::zeroed() };
    if SendMessageW(list, LVM_GETITEMRECT, i, &mut bounds as *mut _ as isize) == 0
        || SendMessageW(list, LVM_GETITEMRECT, i, &mut icon_rc as *mut _ as isize) == 0
    {
        return None;
    }
    let has_label_rc = SendMessageW(list, LVM_GETITEMRECT, i, &mut label_rc as *mut _ as isize) != 0;
    let base = listbg();
    fill_rect_solid(dc, &bounds, base);

    let card = thumb_card_rect(bounds);
    let state = SendMessageW(list, LVM_GETITEMSTATE, i, (LVIS_SELECTED | LVIS_DROPHILITED) as isize) as u32;
    let sel = state & (LVIS_SELECTED | LVIS_DROPHILITED) != 0;
    let hot = ROWHOT.get() == i as isize;
    let focus = GetFocus() == list || crate::sh::menu_active_for(main as _);
    let (bg, border) = thumb_card_colors(sel, hot, focus, clip_state == crate::clipcue::COPY);
    paint_rounded_card(dc, card, bg, border);

    if target_himl != 0 && img >= 0 {
        let (mut iw, mut ih) = (0, 0);
        if ImageList_GetIconSize(target_himl as _, &mut iw, &mut ih) != 0 && iw > 0 && ih > 0 {
            let ix = icon_rc.left + ((icon_rc.right - icon_rc.left) - iw) / 2;
            let iy = icon_rc.top + ((icon_rc.bottom - icon_rc.top) - ih) / 2;
            if clip_state == crate::clipcue::CUT {
                draw_dimmed(target_himl, img, dc, ix, iy, iw, ih);
            } else {
                ImageList_Draw(target_himl as _, img, dc, ix, iy, ILD_TRANSPARENT);
            }
        }
    }

    if EDIT_ROW.get() != i as isize && !full.is_empty() {
        let pad_x = sc(4);
        let top = if has_label_rc { label_rc.top } else { icon_rc.bottom + sc(3) };
        let text_left = card.left + pad_x;
        let text_right = (card.right - pad_x).max(text_left + 1);
        let saved = SaveDC(dc);
        if saved != 0 {
            SelectObject(dc, SendMessageW(list, WM_GETFONT, 0, 0) as HGDIOBJ);
            let mut tm: TEXTMETRICW = std::mem::zeroed();
            GetTextMetricsW(dc, &mut tm);
            let line_h = (tm.tmHeight + tm.tmExternalLeading).max(1);
            if short_label.is_empty() {
                let (fitted, _) = fit_label_edit(dc, &full, text_right - text_left, line_h);
                short_label = fitted.clone();
                let _ = ST.with(|c| c.try_borrow_mut().map(|mut st| {
                    if let Some(slot) = st.labels.get_mut(i) { *slot = fitted; }
                }));
            }
            let max_h = line_h * 2 + sc(2);
            let bottom = (top + max_h).min(card.bottom - sc(1)).max(top + line_h);
            let mut tr = rc(text_left, top, text_right, bottom);
            SetBkMode(dc, TRANSPARENT as i32);
            SetTextColor(dc, crate::clipcue::ink(pal().text, bg, clip_state));
            let short_w = w(&short_label);
            DrawTextW(dc, short_w.as_ptr(), -1, &mut tr, DT_NOPREFIX | DT_CENTER | DT_WORDBREAK | DT_EDITCONTROL);
            RestoreDC(dc, saved);
        }
    }
    Some(CDRF_SKIPDEFAULT as isize)
}

unsafe fn paint_rounded_card(dc: HDC, card: RECT, bg: u32, border: Option<u32>) {
    let rad = sc(6);
    if let Some(bc) = border {
        fill(dc, card, bc, rad);
        let inner = rc(card.left + 1, card.top + 1, card.right - 1, card.bottom - 1);
        if non_empty_rect(inner) { fill(dc, inner, bg, (rad - 1).max(2)); }
    } else if bg != listbg() {
        fill(dc, card, bg, rad);
    }
}

/// Geometry plan for extending a focused, selected thumbnail's label beyond its 2-line card bounds.
#[derive(Clone, Copy)]
pub(crate) struct ExpandedLabelPlan {
    pub(crate) card: RECT,
    pub(crate) patch: RECT,
    pub(crate) text: RECT,
    pub(crate) clipped: bool,
}

/// Computes whether and how to extend a focused, selected thumbnail card when its full wrapped text height
/// `needed_h` needs at least one more line than the card's native 2-line label box.
pub(crate) fn expanded_label_plan(
    card: RECT,
    label_top: i32,
    two_line_h: i32,
    needed_h: i32,
    line_h: i32,
    pad_x: i32,
    max_bottom: i32,
) -> Option<ExpandedLabelPlan> {
    if !non_empty_rect(card) || needed_h <= 0 || line_h <= 0 {
        return None;
    }
    let threshold = (line_h / 2).max(4);
    if needed_h <= two_line_h + threshold {
        return None;
    }
    if max_bottom <= label_top + two_line_h {
        return None;
    }
    let desired_bottom = label_top + needed_h + 6;
    let expanded_bottom = desired_bottom.min(max_bottom).max(card.bottom);
    let clipped = desired_bottom > max_bottom;
    let exp_card = rc(card.left, card.top, card.right, expanded_bottom);
    let patch_top = (label_top - 2).max(card.top);
    let patch = rc(card.left, patch_top, card.right, expanded_bottom);
    let text_left = card.left + pad_x;
    let text_right = (card.right - pad_x).max(text_left + 1);
    let text = rc(text_left, label_top, text_right, (expanded_bottom - 3).max(label_top + 1));
    Some(ExpandedLabelPlan { card: exp_card, patch, text, clipped })
}

/// Seamlessly extends the focused, selected thumbnail card downward on `CDDS_POSTPAINT` when the complete
/// filename exceeds 2 lines (including >6 lines that ComCtl32 natively truncated, and remaining expanded
/// behind off-thread shell context menus), using the exact same `thumb_card_colors` for zero color seam.
pub(crate) unsafe fn draw_expanded_selected_label(list: HWND, dc: HDC, cr: RECT, clip: RECT, grouped: bool) {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetFocus;
    if desk() || EDIT_ROW.get() >= 0 || drive_tiles::on(list) { return; }
    if SendMessageW(list, LVM_GETVIEW, 0, 0) as u32 != LV_VIEW_ICON { return; }
    let main = GetParent(list);
    let focused = GetFocus() == list || crate::sh::menu_active_for(main as _);
    if !focused { return; }
    let item = SendMessageW(list, LVM_GETNEXTITEM, usize::MAX, (LVNI_FOCUSED | LVNI_SELECTED) as isize);
    let Ok(i) = usize::try_from(item) else { return };
    let info = ST.with(|c| c.try_borrow().ok().and_then(|st| {
        if !st.thumbs || viewmode::compact_icon() || (this_pc(&st.dir) && !searching()) { return None; }
        let r = st.rows.get(i).filter(|r| !r.hdr)?;
        let full_paths = searching() || is_home(&st.dir);
        let full = display_label(&r.name, false, full_paths, r.dir);
        let clip_state = if crate::clipcue::any() {
            crate::clipcue::state(&crate::exact::row_path(&st.dir, &r.name))
        } else {
            crate::clipcue::NONE
        };
        Some((full, clip_state))
    }));
    let Some((full, clip_state)) = info else { return };
    if full.is_empty() { return; }

    let mut bounds = RECT { left: LVIR_BOUNDS as i32, ..std::mem::zeroed() };
    let mut icon_rc = RECT { left: LVIR_ICON as i32, ..std::mem::zeroed() };
    let mut label_rc = RECT { left: LVIR_LABEL as i32, ..std::mem::zeroed() };
    if SendMessageW(list, LVM_GETITEMRECT, i, &mut bounds as *mut _ as isize) == 0
        || SendMessageW(list, LVM_GETITEMRECT, i, &mut icon_rc as *mut _ as isize) == 0
    {
        return;
    }
    if !rects_intersect(bounds, cr) { return; }
    let label_top = if SendMessageW(list, LVM_GETITEMRECT, i, &mut label_rc as *mut _ as isize) != 0 {
        label_rc.top
    } else {
        icon_rc.bottom + sc(3)
    };
    let card = thumb_card_rect(bounds);
    let pad_x = sc(4);
    let text_w = (card.right - card.left - pad_x * 2).max(1);

    let saved_measure = SaveDC(dc);
    if saved_measure == 0 { return; }
    SelectObject(dc, SendMessageW(list, WM_GETFONT, 0, 0) as HGDIOBJ);
    let mut tm: TEXTMETRICW = std::mem::zeroed();
    GetTextMetricsW(dc, &mut tm);
    let line_h = (tm.tmHeight + tm.tmExternalLeading).max(1);
    let full_w = w(&full);
    let mut tr = rc(0, 0, text_w, 0);
    DrawTextW(dc, full_w.as_ptr(), -1, &mut tr, DT_CALCRECT | DT_NOPREFIX | DT_CENTER | DT_WORDBREAK | DT_EDITCONTROL);
    let needed_h = tr.bottom - tr.top;
    RestoreDC(dc, saved_measure);

    let two_line_h = line_h * 2;
    let mut max_bottom = cr.bottom - sc(2);
    if grouped && let Some(next_top) = next_heading_top_after(list, label_top) {
        max_bottom = max_bottom.min(next_top - sc(2));
    }
    let Some(plan) = expanded_label_plan(card, label_top, two_line_h, needed_h, line_h, pad_x, max_bottom) else {
        return;
    };
    LAST_EXPANDED.set(Some((list as isize, plan.card)));
    if !rects_intersect(plan.patch, clip) { return; }

    let saved = SaveDC(dc);
    if saved == 0 { return; }
    let eff_clip = rc(
        plan.patch.left.max(cr.left),
        plan.patch.top.max(cr.top),
        plan.patch.right.min(cr.right),
        plan.patch.bottom.min(cr.bottom),
    );
    if !non_empty_rect(eff_clip) {
        RestoreDC(dc, saved);
        return;
    }
    IntersectClipRect(dc, eff_clip.left, eff_clip.top, eff_clip.right, eff_clip.bottom);
    fill_rect_solid(dc, &plan.patch, listbg());
    let hot = ROWHOT.get() == i as isize;
    let (bg, border) = thumb_card_colors(true, hot, true, clip_state == crate::clipcue::COPY);
    paint_rounded_card(dc, plan.card, bg, border);
    SelectObject(dc, SendMessageW(list, WM_GETFONT, 0, 0) as HGDIOBJ);
    SetBkMode(dc, TRANSPARENT as i32);
    SetTextColor(dc, crate::clipcue::ink(pal().text, bg, clip_state));
    let mut text_rc = plan.text;
    let mut flags = DT_NOPREFIX | DT_CENTER | DT_WORDBREAK | DT_EDITCONTROL;
    if plan.clipped { flags |= DT_END_ELLIPSIS; }
    DrawTextW(dc, full_w.as_ptr(), -1, &mut text_rc, flags);
    RestoreDC(dc, saved);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expanded_label_plan_skips_two_line_names_and_extends_long_names_without_six_line_cap() {
        let card = rc(108, 20, 232, 210);
        let label_top = 130;
        let line_h = 36;
        let two_line_h = 72;
        // 1-line or 2-line name (like "2025-09-30 (11)") must NEVER trigger expanded overlay.
        assert!(expanded_label_plan(card, label_top, two_line_h, 36, line_h, 4, 600).is_none());
        assert!(expanded_label_plan(card, label_top, two_line_h, 72, line_h, 4, 600).is_none());
        assert!(expanded_label_plan(card, label_top, two_line_h, 76, line_h, 4, 600).is_none());
        // 8-line long filename (288 px) extends smoothly past ComCtl32's 6-line cap.
        let plan = expanded_label_plan(card, label_top, two_line_h, 288, line_h, 4, 600).expect("must expand");
        assert!(!plan.clipped);
        assert_eq!(plan.card.left, card.left);
        assert_eq!(plan.card.right, card.right);
        assert_eq!(plan.card.top, card.top);
        assert_eq!(plan.card.bottom, label_top + 288 + 6);
        assert_eq!(plan.patch.top, label_top - 2, "thumbnail above label stays untouched");
        // Clamped by viewport bottom or following group heading -> enables ellipsis cleanly.
        let clamped = expanded_label_plan(card, label_top, two_line_h, 288, line_h, 4, 300).expect("clamped");
        assert!(clamped.clipped);
        assert_eq!(clamped.card.bottom, 300);
        // No room past 2-line box -> defers cleanly.
        assert!(expanded_label_plan(card, label_top, two_line_h, 288, line_h, 4, 195).is_none());
    }
}
