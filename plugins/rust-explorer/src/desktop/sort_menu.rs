//! Combined Sort & Group popup menu for the top-right toolbar button.
use crate::*;

const ID_COL_BASE: usize = 10; // + sort column id (0..=4)
const ID_ASC: usize = 30;
const ID_DESC: usize = 31;
const ID_FOLDERS_FIRST: usize = 32;
const ID_APPLY_ALL: usize = 33;
const ID_GROUP_NONE: usize = 40;
const ID_GROUP_DATE: usize = 41;
const ID_GROUP_TYPE: usize = 42;

/// Opens the combined Sort & Group popup anchored under the toolbar button (or at `at` if specified).
#[allow(unsafe_op_in_unsafe_fn)]
pub(crate) unsafe fn sort_group_menu(h: HWND) {
    sort_group_menu_at(h, None);
}

#[allow(unsafe_op_in_unsafe_fn)]
pub(crate) unsafe fn sort_group_menu_at(h: HWND, at: Option<POINT>) {
    let dir = cur_dir();
    let searching = ui::searching();
    let drives = this_pc(&dir) && !searching;
    let portable = sh::is_portable(&dir);
    let (cur_col, cur_asc) = (SORT_COL.load(Relaxed), SORT_ASC.load(Relaxed));
    let cur_grp = group_by(&dir);

    let m = CreatePopupMenu();
    let cols = [
        (0usize, "\u{E8D2}", t!("По имени", "Name", ar: "الاسم", ja: "名前", pt: "Nome", zh: "名称", es: "Nombre", fr: "Nom", tr: "Ad", tw: "名稱", uk: "За назвою", de: "Name", pl: "Nazwa")),
        (1, "\u{E787}", t!("По дате изменения", "Date modified", ar: "تاريخ التعديل", ja: "更新日時", pt: "Data de modificação", zh: "修改日期", es: "Fecha de modificación", de: "Änderungsdatum", fr: "Date de modification", tr: "Değiştirilme tarihi", tw: "修改日期", uk: "За датою зміни", pl: "Data modyfikacji")),
        (2, "\u{E7C3}", t!("По типу", "Type", ar: "النوع", ja: "種類", pt: "Tipo", zh: "类型", es: "Tipo", de: "Typ", fr: "Type", tr: "Tür", tw: "類型", uk: "За типом", pl: "Typ")),
        (3, "\u{E9D9}", t!("По размеру", "Size", ar: "الحجم", ja: "サイズ", pt: "Tamanho", zh: "大小", es: "Tamaño", de: "Größe", fr: "Taille", tr: "Boyut", tw: "大小", uk: "За розміром", pl: "Rozmiar")),
        (4, "\u{E753}", crate::availability::label()),
    ];
    for (c, glyph, lbl) in cols {
        if drives && c == 4 { continue; }
        menu::item(m, ID_COL_BASE + c, glyph, lbl, cur_col == c);
    }
    menu::sep(m);
    menu::item(m, ID_ASC, "\u{E74A}", t!("По возрастанию", "Ascending", ar: "تصاعدي", ja: "昇順", pt: "Crescente", zh: "升序", es: "Ascendente", de: "Aufsteigend", fr: "Croissant", tr: "Artan", tw: "遞增", ko: "오름차순", uk: "За зростанням", pl: "Rosnąco", cs: "Vzestupně"), cur_asc);
    menu::item(m, ID_DESC, "\u{E74B}", t!("По убыванию", "Descending", ar: "تنازلي", ja: "降順", pt: "Decrescente", zh: "降序", es: "Descendente", de: "Absteigend", fr: "Décroissant", tr: "Azalan", tw: "遞減", ko: "내림차순", uk: "За спаданням", pl: "Malejąco", cs: "Sestupně"), !cur_asc);
    menu::item(m, ID_FOLDERS_FIRST, "\u{E8B7}", t!("Папки сверху", "Folders first", ar: "المجلدات أولًا", ja: "フォルダーを先頭に表示", pt: "Pastas primeiro", zh: "文件夹优先", es: "Carpetas primero", de: "Ordner zuerst", fr: "Dossiers en premier", tr: "Önce klasörler", tw: "資料夾優先", ko: "폴더 우선", uk: "Теки зверху", pl: "Najpierw foldery", cs: "Složky nahoře"), !mixed_marker().exists());
    if !searching && !drives {
        menu::item(m, ID_APPLY_ALL, "\u{E8B3}", t!("Так во всех папках", "Use this order in all folders", ar: "استخدام هذا الترتيب في كل المجلدات", ja: "すべてのフォルダーに適用", pt: "Usar esta ordem em todas as pastas", zh: "应用到所有文件夹", cs: "Použít ve všech složkách", es: "Usar este orden en todas las carpetas", de: "Diese Sortierung für alle Ordner", fr: "Utiliser ce tri dans tous les dossiers", tr: "Tüm klasörlerde bu sıralamayı kullan", tw: "套用到所有資料夾", ko: "모든 폴더에 적용", uk: "Так в усіх теках", pl: "Użyj tej kolejności we wszystkich folderach"), false);
    }
    if !searching && !drives && !portable {
        menu::sep(m);
        menu::item(m, ID_GROUP_NONE, "\u{E8FD}", t!("Не группировать", "No grouping", ar: "بلا تجميع", ja: "グループ化しない", pt: "Sem agrupamento", zh: "不分组", cs: "Neseskupovat", es: "Sin agrupación", de: "Keine Gruppierung", fr: "Aucun regroupement", tr: "Gruplama yok", tw: "不分組", ko: "그룹화 안 함", uk: "Без групування", pl: "Bez grupowania"), cur_grp.is_none());
        menu::item(m, ID_GROUP_DATE, "\u{E81C}", t!("Группировать по дате", "Group by date", ar: "تجميع حسب التاريخ", ja: "日付でグループ化", pt: "Agrupar por data", zh: "按日期分组", cs: "Seskupit podle data", es: "Agrupar por fecha", de: "Nach Datum gruppieren", fr: "Grouper par date", tr: "Tarihe göre grupla", tw: "依日期分組", ko: "날짜별 그룹화", uk: "Групувати за датою", pl: "Grupuj według daty"), cur_grp == Some(Group::Date));
        menu::item(m, ID_GROUP_TYPE, "\u{E7C3}", t!("Группировать по типу", "Group by type", ar: "تجميع حسب النوع", ja: "種類でグループ化", pt: "Agrupar por tipo", zh: "按类型分组", cs: "Seskupit podle typu", es: "Agrupar por tipo", de: "Nach Typ gruppieren", fr: "Grouper par type", tr: "Türe göre grupla", tw: "依類型分組", ko: "유형별로 그룹화", uk: "Групувати за типом", pl: "Grupuj według typu"), cur_grp == Some(Group::Type));
    }

    let id = menu::track_at(h, m, at.or_else(ui::sort_menu_anchor)) as usize;
    match id {
        0 => {}
        c if (ID_COL_BASE..=ID_COL_BASE + 4).contains(&c) => {
            let col = c - ID_COL_BASE;
            if searching {
                sort_column(h, ST.with_borrow(|st| st.list), col, cur_asc);
            } else {
                SORT_COL.store(col, Relaxed);
                folders::remember_sort(h, &dir);
                reload_kept(h);
                if col == 3 { calc_dir_folder_sizes(h, true, None); }
            }
        }
        ID_ASC | ID_DESC => {
            let asc = id == ID_ASC;
            if searching {
                sort_column(h, ST.with_borrow(|st| st.list), cur_col, asc);
            } else {
                SORT_ASC.store(asc, Relaxed);
                folders::remember_sort(h, &dir);
                reload_kept(h);
            }
        }
        ID_FOLDERS_FIRST => {
            flip_marker(&mixed_marker());
            if searching {
                sort_column(h, ST.with_borrow(|st| st.list), cur_col, cur_asc);
            } else {
                reload_kept(h);
            }
        }
        ID_APPLY_ALL => {
            folders::sort_everywhere(h);
            reload_kept(h);
        }
        ID_GROUP_NONE => { set_group(&dir, None); reload_kept(h); }
        ID_GROUP_DATE => { set_group(&dir, Some(Group::Date)); reload_kept(h); }
        ID_GROUP_TYPE => { set_group(&dir, Some(Group::Type)); reload_kept(h); }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sort_menu_ids_are_pairwise_disjoint() {
        let mut ids: Vec<usize> = (0..=4).map(|c| ID_COL_BASE + c).collect();
        ids.extend([ID_ASC, ID_DESC, ID_FOLDERS_FIRST, ID_APPLY_ALL, ID_GROUP_NONE, ID_GROUP_DATE, ID_GROUP_TYPE]);
        let set: std::collections::HashSet<usize> = ids.iter().copied().collect();
        assert_eq!(set.len(), ids.len());
    }
}
