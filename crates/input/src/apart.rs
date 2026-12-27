//! For checks: a window station of the process's own. It has a clipboard of its own, so the one of the person at the
//! computer is neither read nor changed. Keys cannot be sent from there.

use std::sync::OnceLock;

use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::StationsAndDesktops::{
    CreateDesktopW, CreateWindowStationW, DESKTOP_CONTROL_FLAGS, GetProcessWindowStation, GetUserObjectInformationW, HDESK, SetProcessWindowStation, SetThreadDesktop, UOI_NAME,
};
use windows::core::{Result, w};

const ALL_OF_STATION: u32 = 0x37F;
const ALL_OF_DESKTOP: u32 = 0x1FF;

/// Moves the process (once, for good) and the calling thread there. Every thread with a window or the clipboard calls
/// it before its first one. Panics when it did not work: nothing may then go on to touch the person's clipboard.
pub fn enter() {
    static DESKTOP: OnceLock<isize> = OnceLock::new();
    let desktop = *DESKTOP.get_or_init(|| make().expect("a window station of its own"));
    // SAFETY: a desktop made above, never closed.
    unsafe { SetThreadDesktop(HDESK(desktop as _)) }.expect("the thread goes to its desktop");
    let name = station();
    assert!(!name.is_empty() && name != "WinSta0", "still in the person's window station: {name}");
}

fn make() -> Result<isize> {
    // SAFETY: plain calls; the handles stay open until the process ends.
    unsafe {
        let station = CreateWindowStationW(None, 0, ALL_OF_STATION, None)?;
        SetProcessWindowStation(station)?;
        Ok(CreateDesktopW(w!("movo-check"), None, None, DESKTOP_CONTROL_FLAGS(0), ALL_OF_DESKTOP, None)?.0 as isize)
    }
}

fn station() -> String {
    let mut name = [0u16; 128];
    let mut len = 0;
    // SAFETY: the buffer is ours and its size in bytes is given.
    unsafe {
        let Ok(s) = GetProcessWindowStation() else { return String::new() };
        if GetUserObjectInformationW(HANDLE(s.0), UOI_NAME, Some(name.as_mut_ptr().cast()), size_of_val(&name) as u32, Some(&mut len)).is_err() {
            return String::new();
        }
    }
    String::from_utf16_lossy(&name[..(len as usize / 2).saturating_sub(1)])
}
