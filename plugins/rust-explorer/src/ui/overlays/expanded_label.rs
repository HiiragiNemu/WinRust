//! Expanded selection-card overlay for long thumbnail filenames that exceed ComCtl32's native ~6-line cap.
#![allow(unsafe_op_in_unsafe_fn)]
use super::*;

thread_local! {
    /// Previous expanded selected thumbnail label rect painted beyond ComCtl32's 6-line `LVIR_BOUNDS`, so changing
    /// selection, focus, or scroll cleanly invalidates the extended area and leaves zero ghost pixels.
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

/// Geometry plan for extending a focused, selected thumbnail's label beyond ComCtl32's native ~6-line cap.
#[derive(Clone, Copy)]
pub(crate) struct ExpandedLabelPlan {
    /// Full selection card (`bounds.left..bounds.right`, `bounds.top..expanded_bottom`).
    pub(crate) card: RECT,
    /// Clipped redraw patch covering the label area down to `expanded_bottom` (leaves the thumbnail above untouched).
    pub(crate) patch: RECT,
    /// Inner text rectangle where the full wrapped filename is drawn.
    pub(crate) text: RECT,
    /// True only when the viewport bottom or a following group heading still caps the full text height.
    pub(crate) clipped: bool,
}

/// Computes whether and how to extend a focused, selected icon-view label whose full wrapped text height `needed_h`
/// exceeds ComCtl32's native `LVIR_LABEL` rectangle. Returns `None` when ComCtl32 already fits all lines or when
/// `max_bottom` leaves no room to expand past the native label.
pub(crate) fn expanded_label_plan(
    bounds: RECT,
    label: RECT,
    needed_h: i32,
    pad_x: i32,
    pad_y: i32,
    max_bottom: i32,
) -> Option<ExpandedLabelPlan> {
    if !non_empty_rect(bounds) || !non_empty_rect(label) || needed_h <= 0 {
        return None;
    }
    let native_h = label.bottom - label.top;
    if needed_h + pad_y <= native_h {
        return None;
    }
    if max_bottom <= label.bottom {
        return None;
    }
    let card_left = bounds.left.min(label.left);
    let card_right = bounds.right.max(label.right);
    let desired_bottom = label.top + needed_h + pad_y * 2 + 2;
    let expanded_bottom = desired_bottom.min(max_bottom).max(bounds.bottom);
    let clipped = desired_bottom > max_bottom;
    let card = rc(card_left, bounds.top, card_right, expanded_bottom);
    let patch_top = (label.top - 1).max(bounds.top);
    let patch = rc(card_left, patch_top, card_right, expanded_bottom);
    let text_left = label.left.max(card_left + pad_x);
    let text_right = label.right.min(card_right - pad_x).max(text_left + 1);
    let text = rc(text_left, label.top + pad_y, text_right, (expanded_bottom - pad_y).max(label.top + pad_y + 1));
    Some(ExpandedLabelPlan { card, patch, text, clipped })
}

/// ComCtl32's native `LV_VIEW_ICON` caps an expanded selected item label at ~6 lines and appends `...`, cutting off
/// long filenames (e.g. anime/media releases). When the focused, selected item's full filename wraps taller than
/// ComCtl32's `LVIR_LABEL` box (or when ComCtl32 collapsed it to 2 lines during an off-thread shell context menu),
/// seamlessly extends the themed selection card downward on `CDDS_POSTPAINT` so the complete filename stays visible.
pub(crate) unsafe fn draw_expanded_selected_label(list: HWND, dc: HDC, cr: RECT, clip: RECT, grouped: bool) {
    use windows_sys::Win32::UI::Controls::{CloseThemeData, DrawThemeBackground, OpenThemeData};
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetFocus;
    if desk() || EDIT_ROW.get() >= 0 || drive_tiles::on(list) { return; }
    if SendMessageW(list, LVM_GETVIEW, 0, 0) as u32 != LV_VIEW_ICON { return; }
    let focused = GetFocus() == list || crate::sh::menu_active_for(GetParent(list) as _);
    if !focused { return; }
    let item = SendMessageW(list, LVM_GETNEXTITEM, usize::MAX, (LVNI_FOCUSED | LVNI_SELECTED) as isize);
    let Ok(i) = usize::try_from(item) else { return };
    let info = ST.with(|c| c.try_borrow().ok().and_then(|st| {
        if !st.thumbs || viewmode::compact_icon() || (this_pc(&st.dir) && !searching()) { return None; }
        let r = st.rows.get(i).filter(|r| !r.hdr)?;
        let full_paths = searching() || is_home(&st.dir);
        let full = display_label(&r.name, false, full_paths, r.dir);
        let is_cut = crate::clipcue::any()
            && crate::clipcue::state(&crate::exact::row_path(&st.dir, &r.name)) == crate::clipcue::CUT;
        Some((full, is_cut))
    }));
    let Some((full, is_cut)) = info else { return };
    if full.is_empty() { return; }

    let mut bounds = RECT { left: LVIR_BOUNDS as i32, ..std::mem::zeroed() };
    let mut label = RECT { left: LVIR_LABEL as i32, ..std::mem::zeroed() };
    if SendMessageW(list, LVM_GETITEMRECT, i, &mut bounds as *mut _ as isize) == 0
        || SendMessageW(list, LVM_GETITEMRECT, i, &mut label as *mut _ as isize) == 0
    {
        return;
    }
    if !rects_intersect(bounds, cr) { return; }

    let saved_measure = SaveDC(dc);
    if saved_measure == 0 { return; }
    SelectObject(dc, SendMessageW(list, WM_GETFONT, 0, 0) as HGDIOBJ);
    let pad_x = sc(3);
    let pad_y = sc(2);
    let card_left = bounds.left.min(label.left);
    let card_right = bounds.right.max(label.right);
    let text_left = label.left.max(card_left + pad_x);
    let text_right = label.right.min(card_right - pad_x).max(text_left + 1);
    let full_w = w(&full);
    let mut tr = rc(0, 0, (text_right - text_left).max(1), 0);
    DrawTextW(dc, full_w.as_ptr(), -1, &mut tr, DT_CALCRECT | DT_NOPREFIX | DT_CENTER | DT_WORDBREAK | DT_EDITCONTROL);
    let needed_h = tr.bottom - tr.top;
    RestoreDC(dc, saved_measure);

    let mut max_bottom = cr.bottom - sc(2);
    if grouped && let Some(next_top) = next_heading_top_after(list, label.top) {
        max_bottom = max_bottom.min(next_top - sc(2));
    }
    let Some(plan) = expanded_label_plan(bounds, label, needed_h, pad_x, pad_y, max_bottom) else {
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
    let theme_cls = if winrust_common::style::style().light() {
        w("Explorer::ListView")
    } else {
        w("DarkMode_Explorer::ListView")
    };
    let theme = OpenThemeData(list, theme_cls.as_ptr());
    if theme != 0 {
        let _ = DrawThemeBackground(theme, dc, 1 /* LVP_LISTITEM */, 3 /* LISS_SELECTED */, &plan.card, &plan.patch);
        CloseThemeData(theme);
    } else {
        fill_rect_solid(dc, &plan.patch, card_bg(true, false, true));
    }
    SelectObject(dc, SendMessageW(list, WM_GETFONT, 0, 0) as HGDIOBJ);
    SetBkMode(dc, TRANSPARENT as i32);
    let ink = if is_cut {
        crate::clipcue::ink(pal().text, card_bg(true, false, true), crate::clipcue::CUT)
    } else {
        pal().text
    };
    SetTextColor(dc, ink);
    let mut text_rc = plan.text;
    let mut flags = DT_NOPREFIX | DT_CENTER | DT_WORDBREAK | DT_EDITCONTROL;
    if plan.clipped { flags |= DT_END_ELLIPSIS; }
    DrawTextW(dc, full_w.as_ptr(), -1, &mut text_rc, flags);
    DrawFocusRect(dc, &plan.card);
    RestoreDC(dc, saved);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expanded_label_plan_extends_when_full_text_exceeds_comctl32_six_line_cap() {
        let bounds = rc(100, 20, 240, 250);
        let label = rc(104, 130, 236, 246); // native 6-line height = 116 px
        // Fits inside ComCtl32's native label box -> no overlay needed.
        assert!(expanded_label_plan(bounds, label, 96, 3, 2, 600).is_none());
        // 8-line filename (160 px > 116 px) -> extends downward seamlessly without clipping.
        let plan = expanded_label_plan(bounds, label, 160, 3, 2, 600).expect("must expand beyond 6 lines");
        assert!(!plan.clipped);
        assert_eq!(plan.card.left, bounds.left);
        assert_eq!(plan.card.right, bounds.right);
        assert_eq!(plan.card.top, bounds.top);
        assert_eq!(plan.card.bottom, 130 + 160 + 4 + 2);
        assert!(plan.card.bottom > bounds.bottom);
        assert_eq!(plan.patch.top, label.top - 1, "thumbnail above label stays untouched");
        assert_eq!(plan.patch.bottom, plan.card.bottom);
        // Near viewport bottom or group heading -> clamps cleanly and enables ellipsis.
        let clamped = expanded_label_plan(bounds, label, 160, 3, 2, 270).expect("clamped expansion");
        assert!(clamped.clipped);
        assert_eq!(clamped.card.bottom, 270);
        // Already at/below a group heading boundary -> defers to bounded-label handler.
        assert!(expanded_label_plan(bounds, label, 160, 3, 2, 240).is_none());
    }
}
