use std::{cell::RefCell, ffi::c_void, path::{Path, PathBuf}};
use windows::{core::*, Win32::{Foundation::*, System::Com::*, UI::{Shell::{Common::ITEMIDLIST, *}, WindowsAndMessaging::SW_SHOWNORMAL}}};

// ---------- phones, cameras and other portable (MTP) devices ----------
// They are not drives: Windows shows them under This PC through the shell. Their folders get readable paths here
// ("Portable devices\Nothing Phone\Internal storage\DCIM"), mapped to the shell's own items. Their parsing names do not survive
// SHCreateItemFromParsingName on some phones: the storage folder then never opened (#319).

pub const PORTABLE: &str = "Portable devices";

/// A connected portable (MTP/WPD) device shown in the Devices sidebar section and This PC.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PortableDevice {
    pub name: String,
    pub path: PathBuf,
    pub icon: i32,
}

thread_local! {
    pub(super) static ITEMS: RefCell<std::collections::HashMap<PathBuf, IShellItem>> = RefCell::new(std::collections::HashMap::new());
}

pub fn is_portable(p: &PathBuf) -> bool { p.starts_with(PORTABLE) }

/// Result of enumerating a portable (MTP/WPD) folder off the UI thread:
/// display rows plus apartment-safe PIDLs to install into the UI thread's `ITEMS` cache.
pub struct PortableListing {
    pub rows: Vec<(String, bool, Option<u64>)>,
    pub pidls: Vec<(PathBuf, PortablePidl)>,
}

/// Resolve Paste after the menu closes. A portable item is a Shell object, not a directory on disk.
pub fn paste_target<'a>(dir: &'a Path, paths: &'a [PathBuf]) -> Result<&'a Path> {
    use windows::Win32::System::SystemServices::SFGAO_FOLDER;
    let [p] = paths else { return Ok(dir) };
    let folder = if is_portable(p) {
        // The cache is keyed by display path. Two sibling rows can share it; neither can safely be picked by name.
        let name = p.strip_prefix(dir).ok();
        let count = crate::ST.with_borrow(|st| if st.dir != dir { 0 } else {
            st.rows.iter().filter(|r| !r.hdr && Some(Path::new(&r.name)) == name).take(2).count()
        });
        if count != 1 { return Err((if count == 0 { ERROR_NOT_FOUND } else { ERROR_DUP_NAME }).to_hresult().into()); }
        let it = ITEMS.with_borrow(|m| m.get(p).cloned()).ok_or_else(|| Error::from(ERROR_NOT_FOUND.to_hresult()))?;
        unsafe { it.GetAttributes(SFGAO_FOLDER)? }.0 & SFGAO_FOLDER.0 != 0
    } else { p.is_dir() };
    Ok(if folder { p } else { dir })
}

pub(super) unsafe fn name_of(it: &IShellItem, sigdn: SIGDN) -> Option<String> {
    unsafe {
        let p = it.GetDisplayName(sigdn).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const c_void));
        s
    }
}

/// None when the folder cannot be opened (the device is gone) or enumeration was cancelled.
unsafe fn children_while(parent: &IShellItem, live: &impl Fn() -> bool) -> Option<Vec<IShellItem>> { unsafe {
    collect_children_while(|| parent.BindToHandler(None, &BHID_EnumItems).ok(),
                           |en: &mut IEnumShellItems, buf, n| en.Next(buf, Some(n)).is_ok(),
                           live)
} }

fn collect_children_while<E, T>(
    mut open: impl FnMut() -> Option<E>,
    mut next: impl FnMut(&mut E, &mut [Option<T>], &mut u32) -> bool,
    live: &impl Fn() -> bool,
) -> Option<Vec<T>> {
    let mut en = open()?;
    let mut out = vec![];
    let mut width = 32;
    loop {
        if !live() { return None; }
        let mut buf = [const { None }; 32];
        let mut n = 0;
        if !next(&mut en, &mut buf[..width], &mut n) {
            if width == 1 { break; }
            let Some(fresh) = open() else { break };
            // A failed batch can advance the cursor: retry single items from the beginning, never splice two listings.
            en = fresh; width = 1; out.clear(); continue;
        }
        if n == 0 { break; }
        out.extend(buf.into_iter().take(n as usize).flatten()); // include the final partial batch (S_FALSE)
    }
    Some(out)
}

unsafe fn item_icon(it: &IShellItem) -> i32 {
    let Ok(pidl) = (unsafe { SHGetIDListFromObject(it) }) else { return -1; };
    let mut fi: windows_sys::Win32::UI::Shell::SHFILEINFOW = unsafe { std::mem::zeroed() };
    let ok = unsafe {
        windows_sys::Win32::UI::Shell::SHGetFileInfoW(
            pidl as *const u16, 0, &mut fi, size_of::<windows_sys::Win32::UI::Shell::SHFILEINFOW>() as u32,
            windows_sys::Win32::UI::Shell::SHGFI_PIDL
                | windows_sys::Win32::UI::Shell::SHGFI_SYSICONINDEX
                | windows_sys::Win32::UI::Shell::SHGFI_SMALLICON,
        )
    };
    unsafe { CoTaskMemFree(Some(pidl as *const c_void)) };
    if ok != 0 { fi.iIcon } else { -1 }
}

/// Connected portable (MTP/WPD) devices under This PC with their display names, virtual paths and Shell icon indices.
pub fn portable_device_list() -> Vec<PortableDevice> {
    let devices: Vec<PortableDevice> = unsafe { portable_root_items(&|| true).unwrap_or_default() }.into_iter().map(|(shown, it)| {
        let path = PathBuf::from(PORTABLE).join(&shown);
        let icon = unsafe { item_icon(&it) };
        ITEMS.with_borrow_mut(|m| m.insert(path.clone(), it));
        PortableDevice { name: shown, path, icon }
    }).collect();
    ITEMS.with_borrow_mut(|m| {
        m.retain(|k, _| !k.starts_with(PORTABLE) || devices.iter().any(|d| k.starts_with(&d.path)));
    });
    devices
}

const PKEY_SIZE: PROPERTYKEY = PROPERTYKEY { fmtid: GUID::from_u128(0xb725f130_47ef_101a_a5f1_02608c9eebac), pid: 12 }; // System.Size

unsafe fn item_size(it: &IShellItem) -> Option<u64> {
    let it2: IShellItem2 = it.cast().ok()?;
    unsafe { it2.GetUInt64(&PKEY_SIZE).ok() }
}

/// Captures a cached portable directory's PIDL on the UI thread (zero MTP I/O) for background enumeration.
pub fn marshal_portable_dir(dir: &Path) -> Option<PortablePidl> {
    if !is_portable(&dir.to_path_buf()) { return None; }
    let it = ITEMS.with_borrow(|m| m.get(dir).cloned())?;
    unsafe { SHGetIDListFromObject(&it).ok().map(PortablePidl) }
}

/// Installs background-enumerated portable child PIDLs into the UI thread's `ITEMS` cache (zero MTP I/O).
pub fn install_portable_pidls(pidls: Vec<(PathBuf, PortablePidl)>) {
    for (path, pidl) in pidls {
        if let Ok(item) = unsafe { SHCreateItemFromIDList::<IShellItem>(pidl.0) } {
            ITEMS.with_borrow_mut(|m| { m.insert(path, item); });
        }
    }
}

unsafe fn portable_root_items(live: &impl Fn() -> bool) -> Option<Vec<(String, IShellItem)>> {
    use windows::Win32::System::SystemServices::{SFGAO_FILESYSANCESTOR, SFGAO_FILESYSTEM, SFGAO_FOLDER};
    let pc = unsafe { SHGetKnownFolderItem::<IShellItem>(&FOLDERID_ComputerFolder, KF_FLAG_DEFAULT, None).ok()? };
    Some(unsafe { children_while(&pc, live)? }.into_iter().filter_map(|it| {
        let a = unsafe { it.GetAttributes(SFGAO_FOLDER | SFGAO_FILESYSTEM | SFGAO_FILESYSANCESTOR).ok()?.0 };
        if a & SFGAO_FOLDER.0 == 0 || a & (SFGAO_FILESYSTEM.0 | SFGAO_FILESYSANCESTOR.0) != 0 { return None; }
        let parse = unsafe { name_of(&it, SIGDN_DESKTOPABSOLUTEPARSING)? };
        if !parse.contains(r"\\?\") { return None; }
        Some((unsafe { name_of(&it, SIGDN_NORMALDISPLAY)? }, it))
    }).collect())
}

unsafe fn resolve_portable_item(dir: &Path, live: &impl Fn() -> bool) -> Option<IShellItem> {
    let mut parts = dir.strip_prefix(PORTABLE).ok()?.components();
    let dev_name = parts.next()?.as_os_str().to_string_lossy();
    let mut cur = unsafe { portable_root_items(live)? }.into_iter().find(|(n, _)| *n == dev_name)?.1;
    for comp in parts {
        if !live() { return None; }
        let want = comp.as_os_str().to_string_lossy();
        cur = unsafe { children_while(&cur, live)? }.into_iter()
            .find(|c| unsafe { name_of(c, SIGDN_NORMALDISPLAY).as_deref() == Some(want.as_ref()) })?;
    }
    Some(cur)
}

/// Enumerates a portable (MTP/WPD) folder on a background thread so slow USB MTP queries never freeze the UI.
/// Checks `live()` between every 32-item batch so navigating away aborts slow device enumerations promptly.
pub fn read_portable_bg(dir: &Path, dir_pidl: Option<PortablePidl>, live: impl Fn() -> bool) -> Option<PortableListing> {
    struct StaGuard(bool);
    impl Drop for StaGuard { fn drop(&mut self) { if self.0 { unsafe { CoUninitialize() }; } } }
    let _sta = StaGuard(unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok() });
    if dir.as_os_str() == PORTABLE {
        let mut rows = Vec::new();
        let mut pidls = Vec::new();
        for (name, it) in unsafe { portable_root_items(&live)? } {
            if let Ok(pidl) = unsafe { SHGetIDListFromObject(&it) } {
                pidls.push((PathBuf::from(PORTABLE).join(&name), PortablePidl(pidl)));
            }
            rows.push((name, true, None));
        }
        return Some(PortableListing { rows, pidls });
    }
    let resolved = dir_pidl.and_then(|p| unsafe { SHCreateItemFromIDList::<IShellItem>(p.0).ok() });
    let from_scratch = resolved.is_none();
    let it = resolved.or_else(|| unsafe { resolve_portable_item(dir, &live) })?;
    let kids = unsafe { children_while(&it, &live)? };
    let mut rows = Vec::with_capacity(kids.len());
    let mut pidls = Vec::with_capacity(kids.len() + usize::from(from_scratch));
    if from_scratch && let Ok(pidl) = unsafe { SHGetIDListFromObject(&it) } {
        pidls.push((dir.to_path_buf(), PortablePidl(pidl)));
    }
    for c in kids {
        if !live() { return None; }
        let Some(shown) = (unsafe { name_of(&c, SIGDN_NORMALDISPLAY) }) else { continue };
        use windows::Win32::System::SystemServices::SFGAO_FOLDER;
        let folder = unsafe { c.GetAttributes(SFGAO_FOLDER).is_ok_and(|a| a.0 & SFGAO_FOLDER.0 != 0) };
        let size = if folder { None } else { unsafe { item_size(&c) } };
        if let Ok(pidl) = unsafe { SHGetIDListFromObject(&c) } {
            pidls.push((dir.join(&shown), PortablePidl(pidl)));
        }
        rows.push((shown, folder, size));
    }
    Some(PortableListing { rows, pidls })
}

/// The rows of a portable-device folder: (name, is folder, size in bytes when reported). None when the device is gone.
pub fn portable_rows(dir: &PathBuf) -> Option<Vec<(String, bool, Option<u64>)>> {
    let listing = read_portable_bg(dir, marshal_portable_dir(dir), || true)?;
    install_portable_pidls(listing.pidls);
    Some(listing.rows)
}

/// Apartment-agnostic shell item identifier for marshaling cached portable (MTP) items to a background STA worker.
pub struct PortablePidl(*mut ITEMIDLIST);
unsafe impl Send for PortablePidl {}
impl Drop for PortablePidl {
    fn drop(&mut self) {
        if !self.0.is_null() { unsafe { CoTaskMemFree(Some(self.0 as *const c_void)) }; }
    }
}

/// Captures PIDLs on the UI thread for any portable paths in `paths` or `dest` so a background STA worker can bind them.
pub fn marshal_portable(paths: &[PathBuf], dest: &PathBuf) -> Vec<(PathBuf, PortablePidl)> {
    let mut out = Vec::new();
    for p in paths.iter().chain(std::iter::once(dest)) {
        if !is_portable(p) || out.iter().any(|(seen, _)| seen == p) { continue; }
        let Some(it) = ITEMS.with_borrow(|m| m.get(p).cloned()) else { continue };
        if let Ok(pidl) = unsafe { SHGetIDListFromObject(&it) } {
            out.push((p.clone(), PortablePidl(pidl)));
        }
    }
    out
}

/// Keeps worker-thread `IShellItem` entries alive for the duration of a background transfer and drops them before `OleUninitialize`.
pub struct PortableScope(Vec<PathBuf>);
impl Drop for PortableScope {
    fn drop(&mut self) {
        ITEMS.with_borrow_mut(|m| {
            for p in &self.0 { m.remove(p); }
        });
    }
}

/// Registers marshaled portable PIDLs in the calling STA thread's `ITEMS` map.
pub fn enter_portable(pidls: Vec<(PathBuf, PortablePidl)>) -> PortableScope {
    let mut keys = Vec::with_capacity(pidls.len());
    for (path, pidl) in pidls {
        if let Ok(item) = unsafe { SHCreateItemFromIDList::<IShellItem>(pidl.0) } {
            ITEMS.with_borrow_mut(|m| { m.insert(path.clone(), item); });
            keys.push(path);
        }
    }
    PortableScope(keys)
}

/// Opens the Windows Shell Properties dialog for a portable (MTP) device or item.
pub fn portable_properties(h: *mut c_void, p: &PathBuf) -> Result<()> {
    let it = ITEMS.with_borrow(|m| m.get(p).cloned())
        .or_else(|| { portable_device_list(); ITEMS.with_borrow(|m| m.get(p).cloned()) })
        .ok_or_else(Error::empty)?;
    unsafe {
        let pidl = SHGetIDListFromObject(&it)?;
        let mut ei = SHELLEXECUTEINFOW {
            cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_INVOKEIDLIST,
            hwnd: HWND(h),
            lpVerb: w!("properties"),
            lpIDList: pidl as *mut c_void,
            nShow: SW_SHOWNORMAL.0,
            ..Default::default()
        };
        let r = ShellExecuteExW(&mut ei);
        CoTaskMemFree(Some(pidl as *const c_void));
        r
    }
}

/// Opens a file on a device with its default app (the shell copies it out first, as Explorer does).
pub fn open_portable(h: *mut c_void, p: &PathBuf) -> Result<()> {
    let it = ITEMS.with_borrow(|m| m.get(p).cloned()).ok_or(Error::empty())?;
    unsafe {
        let pidl = SHGetIDListFromObject(&it)?;
        let mut ei = SHELLEXECUTEINFOW { cbSize: size_of::<SHELLEXECUTEINFOW>() as u32, fMask: SEE_MASK_IDLIST, hwnd: HWND(h), lpIDList: pidl as *mut c_void, nShow: SW_SHOWNORMAL.0, ..Default::default() };
        let r = ShellExecuteExW(&mut ei);
        CoTaskMemFree(Some(pidl as *const c_void));
        r
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portable_paste_uses_the_shell_item_at_selection() {
        use windows::Win32::System::Ole::{OleInitialize, OleUninitialize};
        unsafe { OleInitialize(None).unwrap() };
        let dir = PathBuf::from(PORTABLE).join("Synthetic paste target");
        let exe = std::env::current_exe().unwrap();
        crate::ST.with_borrow_mut(|st| {
            st.dir = dir.clone();
            st.rows = ["folder", "file"].map(|name| crate::row(name.into(), None)).into();
        });
        for (name, real, folder) in [("folder", exe.parent().unwrap(), true), ("file", exe.as_path(), false)] {
            let key = dir.join(name);
            let object = super::super::fileop::item(&real.to_owned()).unwrap();
            ITEMS.with_borrow_mut(|m| assert!(m.insert(key.clone(), object).is_none()));
            let target = paste_target(&dir, std::slice::from_ref(&key));
            if folder {
                crate::ST.with_borrow_mut(|st| st.rows.push(crate::row(name.into(), None)));
                assert_eq!(paste_target(&dir, std::slice::from_ref(&key)).unwrap_err().code(), ERROR_DUP_NAME.to_hresult());
                drop(crate::ST.with_borrow_mut(|st| st.rows.pop()));
            }
            drop(ITEMS.with_borrow_mut(|m| m.remove(&key)));
            assert_eq!(target.unwrap(), if folder { &key } else { &dir });
            assert_eq!(paste_target(&dir, std::slice::from_ref(&key)).unwrap_err().code(), ERROR_NOT_FOUND.to_hresult());
        }
        crate::ST.with_borrow_mut(|st| { st.rows.clear(); st.dir.clear(); });
        unsafe { OleUninitialize() };
    }

    #[test]
    fn shell_enumeration_keeps_partial_batches_and_restarts_on_failure() {
        for fail_at in [None, Some(1), Some(2)] {
            let mut calls = 0;
            let out = collect_children_while(|| Some(0..65), |input, buf, n| {
                calls += 1;
                if Some(calls) == fail_at { input.next(); return false; }
                for (slot, item) in buf.iter_mut().zip(input) { *slot = Some(item); *n += 1; }
                true
            }, &|| true).unwrap();
            assert_eq!(out, (0..65).collect::<Vec<_>>());
            assert_eq!(calls, fail_at.map_or(4, |failed| failed + 66));
        }
    }

    #[test]
    fn shell_enumeration_aborts_immediately_when_cancelled() {
        let calls = std::cell::Cell::new(0usize);
        let out = collect_children_while(|| Some(0..500), |input, buf, n| {
            calls.set(calls.get() + 1);
            for (slot, item) in buf.iter_mut().zip(input) { *slot = Some(item); *n += 1; }
            true
        }, &|| calls.get() < 2);
        assert!(out.is_none());
        assert_eq!(calls.get(), 2);
    }

    #[test]
    fn item_size_reads_system_size_for_files() {
        use windows::Win32::System::Ole::{OleInitialize, OleUninitialize};
        unsafe { OleInitialize(None).unwrap() };
        let path = std::env::temp_dir().join(format!("winrust-portable-size-{}.bin", std::process::id()));
        std::fs::write(&path, [0u8; 345]).unwrap();
        let got = super::super::fileop::item(&path).ok().and_then(|it| unsafe { item_size(&it) });
        let _ = std::fs::remove_file(&path);
        unsafe { OleUninitialize() };
        assert_eq!(got, Some(345));
    }
}

