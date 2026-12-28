#![allow(unsafe_op_in_unsafe_fn)]
//! Right-click context menus for tabs and the address bar pill / breadcrumbs.
use super::*;
use crate::{menu, wm::WM_UI};
use winrust_common::t;

/// Handles `WM_RBUTTONUP` on the chrome bar: tab context menu, address-bar/breadcrumb menu,
/// or the folder background menu on empty toolbar space.
pub(super) unsafe fn handle_rclick(h: HWND, l: &Layout, x: i32, y: i32) {
    let k = hit(l, x, y);
    let root = GetParent(h);
    if (TAB..CRUMB).contains(&k) {
        let idx = if k >= CLOSE { (k - CLOSE) as usize } else { (k - TAB) as usize };
        let count = l.tabs.len();
        let mut at = POINT { x, y };
        ClientToScreen(h, &mut at);
        let m = CreatePopupMenu();
        menu::item(m, 1, "\u{E8C8}", t!("Дублировать вкладку", "Duplicate tab", ja: "タブを複製", zh: "复制标签页", tw: "複製分頁", ko: "탭 복제", de: "Tab duplizieren", fr: "Dupliquer l’onglet", es: "Duplicar pestaña"), false);
        if count > 1 {
            menu::item(m, 2, "\u{E8A7}", t!("Переместить в новое окно", "Move tab to new window", ja: "タブを新しいウィンドウに移動", zh: "移至新窗口", tw: "移至新視窗", ko: "새 창으로 탭 이동", de: "Tab in neues Fenster verschieben", fr: "Déplacer l’onglet dans une nouvelle fenêtre", es: "Mover pestaña a una ventana nueva"), false);
            menu::sep(m);
            menu::item(m, 3, "\u{E711}", t!("Закрыть вкладку\tCtrl+W", "Close tab\tCtrl+W", ja: "タブを閉じる\tCtrl+W", zh: "关闭标签页\tCtrl+W", tw: "關閉分頁\tCtrl+W", ko: "탭 닫기\tCtrl+W", de: "Tab schließen\tCtrl+W", fr: "Fermer l’onglet\tCtrl+W", es: "Cerrar pestaña\tCtrl+W"), false);
            menu::item(m, 4, "\u{E894}", t!("Закрыть другие вкладки", "Close other tabs", ja: "他のタブを閉じる", zh: "关闭其他标签页", tw: "關閉其他分頁", ko: "다른 탭 닫기", de: "Andere Tabs schließen", fr: "Fermer les autres onglets", es: "Cerrar otras pestañas"), false);
            if idx + 1 < count {
                menu::item(m, 5, "\u{E72A}", t!("Закрыть вкладки справа", "Close tabs to the right", ja: "右側のタブを閉じる", zh: "关闭右侧标签页", tw: "關閉右側分頁", ko: "오른쪽 탭 닫기", de: "Tabs rechts schließen", fr: "Fermer les onglets à droite", es: "Cerrar pestañas a la derecha"), false);
            }
        }
        if crate::has_closed_tabs() {
            menu::sep(m);
            menu::item(m, 6, "\u{E7A7}", t!("Открыть закрытую вкладку\tCtrl+Shift+T", "Reopen closed tab\tCtrl+Shift+T", ja: "閉じたタブを再度開く\tCtrl+Shift+T", zh: "重新打开关闭的标签页\tCtrl+Shift+T", tw: "重新開啟已關閉的分頁\tCtrl+Shift+T", ko: "닫은 탭 다시 열기\tCtrl+Shift+T", de: "Geschlossenen Tab wieder öffnen\tCtrl+Shift+T", fr: "Rouvrir l’onglet fermé\tCtrl+Shift+T", es: "Volver a abrir pestaña cerrada\tCtrl+Shift+T"), false);
        }
        match menu::track_at(root, m, Some(at)) {
            1 => { PostMessageW(root, WM_UI, 31, idx as isize); }
            2 => { PostMessageW(root, WM_UI, 28, idx as isize); }
            3 => { PostMessageW(root, WM_UI, 2, idx as isize); }
            4 => { PostMessageW(root, WM_UI, 32, idx as isize); }
            5 => { PostMessageW(root, WM_UI, 33, idx as isize); }
            6 => { PostMessageW(root, WM_UI, 34, 0); }
            _ => {}
        }
        return;
    }
    if inside(&l.pill, x, y) && !searching() {
        let target = crumb_at(x, y).and_then(crumb_path).unwrap_or_else(crate::cur_dir);
        let mut at = POINT { x, y };
        ClientToScreen(h, &mut at);
        let m = CreatePopupMenu();
        let addr = crate::address_text(&target);
        if !addr.is_empty() {
            menu::item(m, 1, "\u{E8C8}", t!("Копировать адрес", "Copy address", ja: "アドレスをコピー", zh: "复制地址", tw: "複製位址", ko: "주소 복사", de: "Adresse kopieren", fr: "Copier l’adresse", es: "Copiar dirección"), false);
        }
        menu::item(m, 2, "\u{E70F}", t!("Изменить адрес", "Edit address", ja: "アドレスの編集", zh: "编辑地址", tw: "編輯位址", ko: "주소 편집", de: "Adresse bearbeiten", fr: "Modifier l’adresse", es: "Editar dirección"), false);
        if !target.as_os_str().is_empty() {
            menu::sep(m);
            menu::item(m, 3, "\u{E8A9}", t!("Открыть в новой вкладке", "Open in new tab", ja: "新しいタブで開く", zh: "在新标签页中打开", tw: "在新分頁中開啟", ko: "새 탭에서 열기", de: "In neuem Tab öffnen", fr: "Ouvrir dans un nouvel onglet", es: "Abrir en una nueva pestaña"), false);
        }
        match menu::track_at(root, m, Some(at)) {
            1 => { let _ = crate::sh::clip_text(root, &addr); }
            2 => { crate::edits::address_focus(); }
            3 => { crate::tab_open(target); }
            _ => {}
        }
        return;
    }
    if y >= sc(40) && k == NONE && !inside(&l.pill, x, y) {
        PostMessageW(root, WM_UI, 23, 0);
    }
}
