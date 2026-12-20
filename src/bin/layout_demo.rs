//! Windows layout snippet (compiled, standalone demo).
//!
//! SAFETY: this binary can rearrange real monitors. Run it without arguments
//! first. `--set` changes the position of the display whose name contains
//! `<match>` and prints the OS readback; it does NOT auto-restore.
//!
//! This is the starter version of the Display & Layout Manager. Production
//! should use QueryDisplayConfig/SetDisplayConfig (CCD) with DEVMODE fallback,
//! snapshot the topology first, and restore it on disconnect. See Stage 2/3.
//!
//! Build: cargo +stable-x86_64-pc-windows-gnu build --bin layout-demo
//! Usage:
//!   layout-demo.exe
//!   layout-demo.exe --set "Virtual" --x -1080 --y 0
//!   layout-demo.exe --set "DISPLAY4" --x 2560 --y 0

#[cfg(not(windows))]
fn main() {
    eprintln!("layout-demo only supports Windows");
}

#[cfg(windows)]
fn main() {
    if let Err(e) = run() {
        eprintln!("error: {e:#}");
        std::process::exit(1);
    }
}

#[cfg(windows)]
fn run() -> anyhow::Result<()> {
    use anyhow::{Context, anyhow};
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use std::sync::{Mutex, OnceLock};
    use windows::Win32::Foundation::{BOOL, LPARAM, RECT};
    use windows::Win32::Graphics::Gdi::{
        CDS_NORESET, CDS_UPDATEREGISTRY, ChangeDisplaySettingsExW, DEVMODEW,
        DISP_CHANGE_SUCCESSFUL, ENUM_CURRENT_SETTINGS, EnumDisplayMonitors, EnumDisplaySettingsW,
        GetMonitorInfoW, HDC, HMONITOR, MONITORINFOEXW,
    };
    use windows::Win32::Graphics::Gdi::{DM_PELSHEIGHT, DM_PELSWIDTH, DM_POSITION};
    use windows::core::PCWSTR;

    #[derive(Debug, Clone)]
    struct Monitor {
        device: String,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        primary: bool,
    }

    static MONITORS: OnceLock<Mutex<Vec<Monitor>>> = OnceLock::new();

    unsafe extern "system" fn enum_proc(
        hmonitor: HMONITOR,
        _hdc: HDC,
        _rect: *mut RECT,
        _data: LPARAM,
    ) -> BOOL {
        unsafe {
            let mut info = MONITORINFOEXW::default();
            info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
            if GetMonitorInfoW(hmonitor, &mut info.monitorInfo as *mut _).as_bool() {
                let device = OsString::from_wide(&info.szDevice)
                    .to_string_lossy()
                    .trim_end_matches('\0')
                    .to_string();
                if let Some(store) = MONITORS.get() {
                    if let Ok(mut list) = store.lock() {
                        list.push(Monitor {
                            device,
                            x: info.monitorInfo.rcMonitor.left,
                            y: info.monitorInfo.rcMonitor.top,
                            width: info.monitorInfo.rcMonitor.right
                                - info.monitorInfo.rcMonitor.left,
                            height: info.monitorInfo.rcMonitor.bottom
                                - info.monitorInfo.rcMonitor.top,
                            primary: (info.monitorInfo.dwFlags & 1) != 0,
                        });
                    }
                }
            }
        }
        BOOL(1)
    }

    fn enumerate() -> anyhow::Result<Vec<Monitor>> {
        let _ = MONITORS.set(Mutex::new(Vec::new()));
        {
            let mut list = MONITORS.get().unwrap().lock().unwrap();
            list.clear();
        }
        unsafe {
            let ok = EnumDisplayMonitors(None, None, Some(enum_proc), LPARAM(0));
            if !ok.as_bool() {
                return Err(anyhow!("EnumDisplayMonitors failed"));
            }
        }
        let list = MONITORS.get().unwrap().lock().unwrap().clone();
        Ok(list)
    }

    fn wide(s: &str) -> Vec<u16> {
        use std::os::windows::ffi::OsStrExt;
        std::ffi::OsStr::new(s)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    fn current_devmode(device: &str) -> anyhow::Result<DEVMODEW> {
        let w = wide(device);
        let mut dm = DEVMODEW::default();
        dm.dmSize = std::mem::size_of::<DEVMODEW>() as u16;
        unsafe {
            let ok = EnumDisplaySettingsW(PCWSTR(w.as_ptr()), ENUM_CURRENT_SETTINGS, &mut dm);
            if !ok.as_bool() {
                return Err(anyhow!("EnumDisplaySettingsW failed for {device}"));
            }
        }
        Ok(dm)
    }

    /// Move `device` so its top-left is at (x, y). The mode (width/height/
    /// refresh) is kept as currently configured.
    ///
    /// Uses the two-step CDS_UPDATEREGISTRY|CDS_NORESET dance followed by a
    /// final apply with a NULL device name. On failure, check the returned
    /// DISP_CHANGE code (0 = DISP_CHANGE_SUCCESSFUL).
    fn set_position(device: &str, x: i32, y: i32) -> anyhow::Result<()> {
        let mut dm = current_devmode(device)?;
        dm.Anonymous1.Anonymous2.dmPosition.x = x;
        dm.Anonymous1.Anonymous2.dmPosition.y = y;
        dm.dmFields = dm.dmFields | DM_POSITION | DM_PELSWIDTH | DM_PELSHEIGHT;
        let w = wide(device);
        unsafe {
            let r1 = ChangeDisplaySettingsExW(
                PCWSTR(w.as_ptr()),
                Some(&dm as *const DEVMODEW),
                None,
                CDS_UPDATEREGISTRY | CDS_NORESET,
                None,
            );
            if r1 != DISP_CHANGE_SUCCESSFUL {
                return Err(anyhow!("ChangeDisplaySettingsExW(NORESET) returned {r1:?}"));
            }
            let r2 = ChangeDisplaySettingsExW(PCWSTR::null(), None, None, CDS_UPDATEREGISTRY, None);
            if r2 != DISP_CHANGE_SUCCESSFUL {
                return Err(anyhow!(
                    "final ChangeDisplaySettingsExW apply returned {r2:?}"
                ));
            }
        }
        // Let the shell settle, then read back from the OS instead of trusting
        // the call's return value.
        std::thread::sleep(std::time::Duration::from_millis(250));
        let now = enumerate()?;
        let found = now.iter().find(|m| m.device == device);
        match found {
            Some(m) if m.x == x && m.y == y => Ok(()),
            Some(m) => Err(anyhow!(
                "OS readback mismatch for {device}: wanted ({x},{y}), got ({},{})",
                m.x,
                m.y
            )),
            None => Err(anyhow!("display {device} disappeared after apply")),
        }
    }

    let args: Vec<String> = std::env::args().skip(1).collect();
    let monitors = enumerate()?;
    println!("Displays (physical pixels, virtual-desktop coordinates):");
    for m in &monitors {
        println!(
            "  {}  pos=({}, {})  size={}x{}  {}{}",
            m.device,
            m.x,
            m.y,
            m.width,
            m.height,
            if m.primary { "primary" } else { "secondary" },
            if m.device.to_ascii_lowercase().contains("virtual") {
                "  [virtual?]"
            } else {
                ""
            }
        );
    }
    println!("  (Note: rotation and per-monitor DPI are not shown in this starter snippet.)");

    if args.is_empty() {
        println!(
            "\nNo changes made. Use --set <device substring> --x <px> --y <px> to move a display."
        );
        return Ok(());
    }

    let mut target: Option<String> = None;
    let mut x = 0i32;
    let mut y = 0i32;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--set" => {
                i += 1;
                target = args.get(i).cloned();
            }
            "--x" => {
                i += 1;
                x = args
                    .get(i)
                    .ok_or_else(|| anyhow!("--x needs a value"))?
                    .parse::<i32>()
                    .context("parse --x")?;
            }
            "--y" => {
                i += 1;
                y = args
                    .get(i)
                    .ok_or_else(|| anyhow!("--y needs a value"))?
                    .parse::<i32>()
                    .context("parse --y")?;
            }
            other => return Err(anyhow!("unknown argument {other:?}")),
        }
        i += 1;
    }
    let Some(needle) = target else {
        return Err(anyhow!(
            "--set needs a monitor-name substring, e.g. --set Virtual"
        ));
    };
    let Some(found) = monitors.iter().find(|m| {
        m.device
            .to_ascii_lowercase()
            .contains(&needle.to_ascii_lowercase())
    }) else {
        return Err(anyhow!("no display name contains {needle:?}"));
    };

    println!("\nMoving {} to ({x}, {y}) ...", found.device);
    set_position(&found.device, x, y)?;
    println!(
        "Readback OK. Original position was ({}, {}); restore manually or with --set {} --x {} --y {}.",
        found.x, found.y, found.device, found.x, found.y
    );
    Ok(())
}
