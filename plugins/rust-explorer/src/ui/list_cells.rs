#![allow(unsafe_op_in_unsafe_fn)]
//! Subitem cell rendering for Details view columns beyond Name in visual display order.
use super::*;

/// Paints Details columns in visual order `order[pos] = sub` (skipping Name `sub == 0`).
#[allow(clippy::too_many_arguments)]
pub(crate) unsafe fn draw_detail_cells(
    dc: HDC,
    main_hwnd: isize,
    drives: bool,
    row: &crate::extra_cols::CellRow<'_>,
    r: RECT,
    pill: RECT,
    card: u32,
    dim: u32,
    cw: &[i32],
    cols: &[usize],
    order: &[usize],
    vx: &[i32],
) {
    let ncols = order.len();
    for (pos, &sub) in order.iter().enumerate() {
        if sub == 0 || sub >= cw.len() || sub >= cols.len() || cw[sub] <= 0 { continue; }
        let cid = cols[sub];
        let is_last = pos + 1 == ncols;
        let col_r = rc(vx[pos], r.top, vx[pos + 1], r.bottom);
        if RectVisible(dc, &col_r) == 0 { continue; }
        let left_pad = sc(if pos == 0 { CARD_LEFT + 8 } else { CELL_LEFT });
        let cell_r = if is_last && crate::extra_cols::right_aligned(cid) {
            size_cell(RECT { left: vx[pos], right: vx[pos + 1].min(pill.right), ..pill }, cw[sub])
        } else if is_last {
            rc(vx[pos] + left_pad, pill.top, (vx[pos + 1] - sc(10)).min(pill.right - sc(10)), pill.bottom)
        } else {
            rc(vx[pos] + left_pad, pill.top, vx[pos + 1] - sc(CELL_RIGHT), pill.bottom)
        };
        match cid {
            1 => {
                let details = if drives { drive_text(row.name, 1) } else { friendly_date(row.time) };
                text(dc, &details, cell_r, dim, DT_LEFT);
                if let Some(cap) = if drives { drive_info(row.name).and_then(|d| d.2) } else { None } {
                    let (bar_right, mid) = (vx[pos + 1] - sc(10), (pill.top + pill.bottom) / 2);
                    if vx[pos] + sc(20) + label_width(dc, &details) <= bar_right - sc(USAGE_W) {
                        usage_bar(dc, rc(bar_right - sc(USAGE_W), mid - sc(3), bar_right, mid - sc(3) + sc(7)), card, cap);
                    }
                }
            }
            2 => {
                let kind = if drives { drive_text(row.name, 2) } else { type_text(row.name, row.is_dir) };
                text(dc, &kind, cell_r, dim, DT_LEFT | DT_PATH_ELLIPSIS);
            }
            3 => {
                let value = if drives { Some(drive_text(row.name, 3)) } else if row.size != SIZE_UNKNOWN {
                    Some(size_text(row.size))
                } else if row.is_dir { smart::preview(row.name) } else { None };
                if let Some(value) = value {
                    let sr = size_cell(RECT { right: vx[pos + 1].min(pill.right), ..pill }, cw[sub]);
                    text(dc, &value, sr, dim, DT_RIGHT);
                }
            }
            4 => {
                let av = crate::availability::text(row.avail);
                if !av.is_empty() { text(dc, av, rc(vx[pos] + left_pad, pill.top, vx[pos + 1] - sc(CELL_RIGHT), pill.bottom), dim, DT_LEFT | DT_END_ELLIPSIS); }
            }
            _ => {
                let val = crate::extra_cols::cell_text(main_hwnd, row, cid, None);
                if !val.is_empty() {
                    let align = if crate::extra_cols::right_aligned(cid) { DT_RIGHT } else { DT_LEFT };
                    text(dc, &val, cell_r, dim, align);
                }
            }
        }
    }
}
