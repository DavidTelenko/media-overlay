use async_channel::Sender;
use media_gpui_overlay::OverlayCommand;

const TRAY_TITLE: &str = "Media Overlay";
#[cfg(target_os = "linux")]
const TRAY_ICON_22: &[u8] = include_bytes!("../../../assets/tray-22.argb");
const TRAY_ICON_32: &[u8] = include_bytes!("../../../assets/tray-32.argb");
#[cfg(target_os = "linux")]
const TRAY_ICON_64: &[u8] = include_bytes!("../../../assets/tray-64.argb");

/// Converts network-byte-order ARGB (`[A, R, G, B]`) pixels into little-endian BGRA
/// (`[B, G, R, A]`) suitable for a 32-bit Windows DIB icon.
#[cfg_attr(not(windows), allow(dead_code))]
fn argb_to_bgra(argb: &[u8]) -> Vec<u8> {
    let mut bgra = Vec::with_capacity(argb.len());
    for &[a, r, g, b] in argb.as_chunks::<4>().0 {
        bgra.extend_from_slice(&[b, g, r, a]);
    }
    bgra
}

/// Encodes a tooltip string into a null-terminated UTF-16 buffer for `NOTIFYICONDATAW::szTip`.
#[cfg_attr(not(windows), allow(dead_code))]
fn encode_wide_tip<const N: usize>(text: &str) -> [u16; N] {
    let mut buf = [0u16; N];
    if N == 0 {
        return buf;
    }
    for (slot, unit) in buf[..N - 1].iter_mut().zip(text.encode_utf16()) {
        *slot = unit;
    }
    buf
}

/// Spawns the system tray icon on a background thread; failures (no tray host) are non-fatal.
pub fn spawn_tray(tx: Sender<OverlayCommand>) {
    #[cfg(target_os = "linux")]
    linux::spawn_tray(tx);

    #[cfg(windows)]
    windows_impl::spawn_tray(tx);
}

#[cfg(target_os = "linux")]
mod linux {
    use async_channel::Sender;
    use ksni::menu::StandardItem;
    use ksni::{Category, Icon, MenuItem, Tray, TrayMethods};
    use media_gpui_overlay::OverlayCommand;

    use super::{TRAY_ICON_22, TRAY_ICON_32, TRAY_ICON_64, TRAY_TITLE};

    struct OverlayTray {
        tx: Sender<OverlayCommand>,
    }

    fn menu_entry(
        label: &str,
        icon: &str,
        action: impl Fn(&mut OverlayTray) + Send + 'static,
    ) -> MenuItem<OverlayTray> {
        StandardItem {
            label: label.into(),
            icon_name: icon.into(),
            activate: Box::new(action),
            ..Default::default()
        }
        .into()
    }

    fn send(tray: &OverlayTray, cmd: OverlayCommand) {
        let _ = tray.tx.try_send(cmd);
    }

    impl Tray for OverlayTray {
        fn id(&self) -> String {
            "media-ctl".into()
        }

        fn title(&self) -> String {
            TRAY_TITLE.into()
        }

        fn icon_name(&self) -> String {
            "media-overlay-symbolic".into()
        }

        fn icon_pixmap(&self) -> Vec<Icon> {
            [(22, TRAY_ICON_22), (32, TRAY_ICON_32), (64, TRAY_ICON_64)]
                .into_iter()
                .map(|(size, data)| Icon {
                    width: size,
                    height: size,
                    data: data.to_vec(),
                })
                .collect()
        }

        fn category(&self) -> Category {
            Category::ApplicationStatus
        }

        fn activate(&mut self, _x: i32, _y: i32) {
            send(self, OverlayCommand::ToggleOverlay);
        }

        fn menu(&self) -> Vec<MenuItem<Self>> {
            vec![
                menu_entry("Show overlay", "view-list-symbolic", |t| {
                    send(t, OverlayCommand::ShowOverlay)
                }),
                menu_entry("Play / Pause", "media-playback-start-symbolic", |t| {
                    send(t, OverlayCommand::PlayPause)
                }),
                MenuItem::Separator,
                menu_entry("Quit", "application-exit-symbolic", |_| {
                    std::process::exit(0)
                }),
            ]
        }
    }

    pub(super) fn spawn_tray(tx: Sender<OverlayCommand>) {
        std::thread::spawn(move || {
            async_io::block_on(async move {
                match (OverlayTray { tx }).spawn().await {
                    Ok(_handle) => std::future::pending::<()>().await,
                    Err(err) => eprintln!("[media-ctl] tray unavailable: {err}"),
                }
            });
        });
    }
}

#[cfg(windows)]
mod windows_impl {
    use std::cell::RefCell;

    use async_channel::Sender;
    use media_gpui_overlay::OverlayCommand;
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
    use windows::Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateBitmap, CreateDIBSection, DIB_RGB_COLORS,
        DeleteObject, HGDIOBJ,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::Shell::{
        NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW, Shell_NotifyIconW,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        AppendMenuW, CreateIconIndirect, CreatePopupMenu, CreateWindowExW, DefWindowProcW,
        DestroyIcon, DestroyMenu, DestroyWindow, DispatchMessageW, GetCursorPos, GetMessageW,
        HICON, ICONINFO, IDI_APPLICATION, LoadIconW, MF_SEPARATOR, MF_STRING, MSG, PostMessageW,
        PostQuitMessage, RegisterClassExW, RegisterWindowMessageW, SetForegroundWindow,
        TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu, TranslateMessage, WM_APP,
        WM_CONTEXTMENU, WM_DESTROY, WM_LBUTTONDBLCLK, WM_LBUTTONUP, WM_NULL, WM_RBUTTONUP,
        WNDCLASSEXW, WS_EX_TOOLWINDOW, WS_OVERLAPPED,
    };
    use windows::core::{PCWSTR, w};

    use super::{TRAY_ICON_32, TRAY_TITLE, argb_to_bgra, encode_wide_tip};

    const WM_TRAY_CALLBACK: u32 = WM_APP + 1;
    const TRAY_ICON_ID: u32 = 1;
    const MENU_SHOW: usize = 1001;
    const MENU_PLAY_PAUSE: usize = 1002;
    const MENU_QUIT: usize = 1003;

    struct TrayThreadState {
        tx: Sender<OverlayCommand>,
        nid: NOTIFYICONDATAW,
        taskbar_created_msg: u32,
        owns_icon: bool,
    }

    thread_local! {
        static TRAY_STATE: RefCell<Option<TrayThreadState>> = const { RefCell::new(None) };
    }

    fn create_icon_from_argb(argb: &[u8], size: i32) -> Option<HICON> {
        let bgra = argb_to_bgra(argb);
        if bgra.len() != (size as usize) * (size as usize) * 4 {
            return None;
        }

        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size,
                biHeight: -size, // top-down DIB
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };

        unsafe {
            let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
            let color_bmp =
                CreateDIBSection(None, &bmi, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
            if bits.is_null() {
                let _ = DeleteObject(HGDIOBJ(color_bmp.0));
                return None;
            }
            std::ptr::copy_nonoverlapping(bgra.as_ptr(), bits.cast::<u8>(), bgra.len());

            let mask_bmp = CreateBitmap(size, size, 1, 1, None);
            if mask_bmp.is_invalid() {
                let _ = DeleteObject(HGDIOBJ(color_bmp.0));
                return None;
            }

            let info = ICONINFO {
                fIcon: true.into(),
                xHotspot: 0,
                yHotspot: 0,
                hbmMask: mask_bmp,
                hbmColor: color_bmp,
            };
            let icon = CreateIconIndirect(&info).ok();
            let _ = DeleteObject(HGDIOBJ(color_bmp.0));
            let _ = DeleteObject(HGDIOBJ(mask_bmp.0));
            icon
        }
    }

    fn show_context_menu(hwnd: HWND) {
        let selected = unsafe {
            let Ok(menu) = CreatePopupMenu() else {
                return;
            };
            let _ = AppendMenuW(menu, MF_STRING, MENU_SHOW, w!("Show overlay"));
            let _ = AppendMenuW(menu, MF_STRING, MENU_PLAY_PAUSE, w!("Play / Pause"));
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(menu, MF_STRING, MENU_QUIT, w!("Quit"));

            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let _ = SetForegroundWindow(hwnd);
            let cmd = TrackPopupMenu(
                menu,
                TPM_RIGHTBUTTON | TPM_NONOTIFY | TPM_RETURNCMD,
                pt.x,
                pt.y,
                None,
                hwnd,
                None,
            );
            let _ = DestroyMenu(menu);
            let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
            cmd.0 as usize
        };

        match selected {
            MENU_SHOW => {
                TRAY_STATE.with(|cell| {
                    if let Some(st) = cell.borrow().as_ref() {
                        let _ = st.tx.try_send(OverlayCommand::ShowOverlay);
                    }
                });
            }
            MENU_PLAY_PAUSE => {
                TRAY_STATE.with(|cell| {
                    if let Some(st) = cell.borrow().as_ref() {
                        let _ = st.tx.try_send(OverlayCommand::PlayPause);
                    }
                });
            }
            MENU_QUIT => {
                remove_tray_icon();
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
                std::process::exit(0);
            }
            _ => {}
        }
    }

    fn remove_tray_icon() {
        TRAY_STATE.with(|cell| {
            if let Some(st) = cell.borrow_mut().take() {
                unsafe {
                    let _ = Shell_NotifyIconW(NIM_DELETE, &st.nid);
                    if st.owns_icon && !st.nid.hIcon.is_invalid() {
                        let _ = DestroyIcon(st.nid.hIcon);
                    }
                }
            }
        });
    }

    unsafe extern "system" fn tray_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        let taskbar_created = TRAY_STATE.with(|cell| {
            cell.borrow()
                .as_ref()
                .map(|st| st.taskbar_created_msg)
                .unwrap_or(0)
        });
        if taskbar_created != 0 && msg == taskbar_created {
            TRAY_STATE.with(|cell| {
                if let Some(st) = cell.borrow().as_ref() {
                    unsafe {
                        let _ = Shell_NotifyIconW(NIM_ADD, &st.nid);
                    }
                }
            });
            return LRESULT(0);
        }

        match msg {
            WM_TRAY_CALLBACK => {
                let event = (lparam.0 as u32) & 0xffff;
                match event {
                    WM_LBUTTONUP | WM_LBUTTONDBLCLK => {
                        TRAY_STATE.with(|cell| {
                            if let Some(st) = cell.borrow().as_ref() {
                                let _ = st.tx.try_send(OverlayCommand::ToggleOverlay);
                            }
                        });
                    }
                    WM_RBUTTONUP | WM_CONTEXTMENU => {
                        show_context_menu(hwnd);
                    }
                    _ => {}
                }
                LRESULT(0)
            }
            WM_DESTROY => {
                remove_tray_icon();
                unsafe { PostQuitMessage(0) };
                LRESULT(0)
            }
            _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
        }
    }

    pub(super) fn spawn_tray(tx: Sender<OverlayCommand>) {
        let _ = std::thread::Builder::new()
            .name("media-ctl-tray".into())
            .spawn(move || {
                unsafe {
                    let Ok(hmodule) = GetModuleHandleW(None) else {
                        eprintln!("[media-ctl] tray unavailable: failed to get module handle");
                        return;
                    };
                    let class_name = w!("MediaCtlTrayWindow");
                    let wc = WNDCLASSEXW {
                        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                        lpfnWndProc: Some(tray_wnd_proc),
                        hInstance: hmodule.into(),
                        lpszClassName: class_name,
                        ..Default::default()
                    };
                    let _ = RegisterClassExW(&wc);

                    let Ok(hwnd) = CreateWindowExW(
                        WS_EX_TOOLWINDOW,
                        class_name,
                        w!("Media Overlay Tray"),
                        WS_OVERLAPPED,
                        0,
                        0,
                        0,
                        0,
                        None,
                        None,
                        Some(hmodule.into()),
                        None,
                    ) else {
                        eprintln!("[media-ctl] tray unavailable: failed to create tray window");
                        return;
                    };

                    let (hicon, owns_icon) = match create_icon_from_argb(TRAY_ICON_32, 32) {
                        Some(icon) => (icon, true),
                        None => (
                            LoadIconW(None, IDI_APPLICATION).unwrap_or_default(),
                            false,
                        ),
                    };

                    let nid = NOTIFYICONDATAW {
                        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
                        hWnd: hwnd,
                        uID: TRAY_ICON_ID,
                        uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
                        uCallbackMessage: WM_TRAY_CALLBACK,
                        hIcon: hicon,
                        szTip: encode_wide_tip(TRAY_TITLE),
                        ..Default::default()
                    };

                    let taskbar_created_msg = RegisterWindowMessageW(w!("TaskbarCreated"));
                    TRAY_STATE.with(|cell| {
                        *cell.borrow_mut() = Some(TrayThreadState {
                            tx,
                            nid,
                            taskbar_created_msg,
                            owns_icon,
                        });
                    });

                    if !Shell_NotifyIconW(NIM_ADD, &nid).as_bool() {
                        eprintln!("[media-ctl] tray unavailable: Shell_NotifyIconW failed");
                        remove_tray_icon();
                        let _ = DestroyWindow(hwnd);
                        return;
                    }

                    let mut msg = MSG::default();
                    while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                        let _ = TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                    remove_tray_icon();
                }
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn argb_to_bgra_reorders_each_pixel_without_data_loss() {
        let input = [0xff, 0x11, 0x22, 0x33, 0x80, 0xaa, 0xbb, 0xcc];
        assert_eq!(
            argb_to_bgra(&input),
            vec![0x33, 0x22, 0x11, 0xff, 0xcc, 0xbb, 0xaa, 0x80]
        );
        // Embedded 32x32 tray asset has exact 32*32*4 bytes.
        assert_eq!(TRAY_ICON_32.len(), 32 * 32 * 4);
        assert_eq!(argb_to_bgra(TRAY_ICON_32).len(), 32 * 32 * 4);
    }

    #[test]
    fn encode_wide_tip_null_terminates_and_truncates_safely() {
        let buf = encode_wide_tip::<128>(TRAY_TITLE);
        let decoded: Vec<u16> = buf.into_iter().take_while(|&c| c != 0).collect();
        assert_eq!(String::from_utf16(&decoded).unwrap(), TRAY_TITLE);
        assert_eq!(buf[127], 0);

        let truncated = encode_wide_tip::<5>("Media Overlay");
        assert_eq!(truncated[4], 0);
        let short: Vec<u16> = truncated.into_iter().take_while(|&c| c != 0).collect();
        assert_eq!(String::from_utf16(&short).unwrap(), "Medi");
    }
}
