use gpui::Window;

/// Win32 `WS_EX_TOOLWINDOW` extended style flag (hides window from taskbar & Alt+Tab).
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(crate) const WS_EX_TOOLWINDOW_BIT: i32 = 0x0000_0080;
/// Win32 `WS_EX_APPWINDOW` extended style flag (forces window onto taskbar).
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(crate) const WS_EX_APPWINDOW_BIT: i32 = 0x0004_0000;

/// Computes the Win32 `GWL_EXSTYLE` value that forces a window to behave as a tool window
/// excluded from the taskbar and Alt+Tab switcher.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(crate) const fn tool_window_ex_style(current_ex_style: i32) -> i32 {
    (current_ex_style | WS_EX_TOOLWINDOW_BIT) & !WS_EX_APPWINDOW_BIT
}

/// Clamps the advertised `org_kde_plasma_shell` global version to the max version we bind.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) const fn plasma_shell_bind_version(advertised_version: u32) -> u32 {
    if advertised_version > 8 {
        8
    } else {
        advertised_version
    }
}

/// Returns whether a bound `org_kde_plasma_shell` version supports `set_skip_taskbar`.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) const fn plasma_shell_supports_skip_taskbar(version: u32) -> bool {
    version >= 2
}

/// Returns whether a bound `org_kde_plasma_shell` version supports `set_skip_switcher`.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) const fn plasma_shell_supports_skip_switcher(version: u32) -> bool {
    version >= 5
}

/// Holds platform-level resources that keep overlay and keeper windows out of the taskbar
/// and window switcher on Linux (Wayland) and Windows (Win32).
pub(crate) struct OverlayWindowGuard {
    #[cfg(target_os = "linux")]
    inner: Option<linux::WaylandTaskbarGuard>,
    #[cfg(target_os = "windows")]
    inner: Option<windows_impl::Win32TaskbarGuard>,
}

impl OverlayWindowGuard {
    /// Attaches platform taskbar/switcher suppression to `window`.
    /// When `is_keeper` is true, also hides the invisible pre-warmed keeper window.
    pub(crate) fn attach(window: &Window, is_keeper: bool) -> Self {
        #[cfg(target_os = "linux")]
        {
            Self {
                inner: linux::WaylandTaskbarGuard::attach(window, is_keeper),
            }
        }
        #[cfg(target_os = "windows")]
        {
            Self {
                inner: windows_impl::Win32TaskbarGuard::attach(window, is_keeper),
            }
        }
        #[cfg(not(any(target_os = "linux", target_os = "windows")))]
        {
            let _ = (window, is_keeper);
            Self {}
        }
    }

    /// Re-asserts taskbar suppression after focus/placement changes (no-op where not needed).
    pub(crate) fn ensure_taskbar_hidden(&self) {
        #[cfg(target_os = "windows")]
        if let Some(inner) = &self.inner {
            inner.reapply();
        }
    }

    /// Releases protocol objects (e.g. `org_kde_plasma_surface`) prior to destroying the
    /// underlying window surface.
    pub(crate) fn release(&mut self) {
        #[cfg(target_os = "linux")]
        if let Some(mut inner) = self.inner.take() {
            inner.release();
        }
        #[cfg(target_os = "windows")]
        {
            self.inner = None;
        }
    }
}

impl Drop for OverlayWindowGuard {
    fn drop(&mut self) {
        self.release();
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};
    use wayland_backend::client::ObjectId;
    use wayland_backend::sys::client::Backend;
    use wayland_client::protocol::{wl_compositor, wl_region, wl_registry, wl_surface};
    use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, delegate_noop};
    use wayland_protocols_plasma::plasma_shell::client::{
        org_kde_plasma_shell, org_kde_plasma_surface,
    };

    use super::{
        plasma_shell_bind_version, plasma_shell_supports_skip_switcher,
        plasma_shell_supports_skip_taskbar,
    };

    struct RegistryState {
        compositor: Option<wl_compositor::WlCompositor>,
        plasma_shell: Option<(org_kde_plasma_shell::OrgKdePlasmaShell, u32)>,
    }

    impl Dispatch<wl_registry::WlRegistry, ()> for RegistryState {
        fn event(
            state: &mut Self,
            registry: &wl_registry::WlRegistry,
            event: wl_registry::Event,
            _: &(),
            _: &Connection,
            qh: &QueueHandle<Self>,
        ) {
            if let wl_registry::Event::Global {
                name,
                interface,
                version,
            } = event
            {
                if interface == wl_compositor::WlCompositor::interface().name
                    && state.compositor.is_none()
                {
                    let comp = registry.bind::<wl_compositor::WlCompositor, _, _>(name, 1, qh, ());
                    state.compositor = Some(comp);
                } else if interface == org_kde_plasma_shell::OrgKdePlasmaShell::interface().name
                    && state.plasma_shell.is_none()
                {
                    let bind_version = plasma_shell_bind_version(version);
                    let shell = registry.bind::<org_kde_plasma_shell::OrgKdePlasmaShell, _, _>(
                        name,
                        bind_version,
                        qh,
                        (),
                    );
                    state.plasma_shell = Some((shell, bind_version));
                }
            }
        }
    }

    delegate_noop!(RegistryState: ignore wl_compositor::WlCompositor);
    delegate_noop!(RegistryState: ignore wl_region::WlRegion);
    delegate_noop!(RegistryState: ignore org_kde_plasma_shell::OrgKdePlasmaShell);
    delegate_noop!(RegistryState: ignore org_kde_plasma_surface::OrgKdePlasmaSurface);

    pub(super) struct WaylandTaskbarGuard {
        conn: Connection,
        plasma_surface: Option<org_kde_plasma_surface::OrgKdePlasmaSurface>,
    }

    impl WaylandTaskbarGuard {
        pub(super) fn attach(window: &gpui::Window, is_keeper: bool) -> Option<Self> {
            let display_handle = HasDisplayHandle::display_handle(window).ok()?;
            let window_handle = HasWindowHandle::window_handle(window).ok()?;

            let (display_ptr, surface_ptr) = match (display_handle.as_raw(), window_handle.as_raw())
            {
                (RawDisplayHandle::Wayland(display), RawWindowHandle::Wayland(surface)) => {
                    (display.display.as_ptr(), surface.surface.as_ptr())
                }
                _ => return None,
            };

            // SAFETY: Both pointers come directly from the live GPUI WaylandWindow for the
            // duration of this call. `Backend::from_foreign_display` creates its own private
            // event queue and does not take ownership of or disconnect GPUI's `wl_display`.
            let backend = unsafe { Backend::from_foreign_display(display_ptr.cast()) };
            let conn = Connection::from_backend(backend);

            // SAFETY: `surface_ptr` is GPUI's live `wl_surface` proxy on the same display.
            let surface_id =
                unsafe { ObjectId::from_ptr(wl_surface::WlSurface::interface(), surface_ptr.cast()) }
                    .ok()?;
            let surface = wl_surface::WlSurface::from_id(&conn, surface_id).ok()?;

            let mut event_queue = conn.new_event_queue::<RegistryState>();
            let qh = event_queue.handle();
            let mut state = RegistryState {
                compositor: None,
                plasma_shell: None,
            };
            let _registry = conn.display().get_registry(&qh, ());

            let plasma_surface = if event_queue.roundtrip(&mut state).is_ok() {
                // Keep the 1x1 transparent keeper click-through without detaching its buffer
                // (unmapping a GPUI-managed xdg_surface via attach(None) violates xdg-shell
                // when GPUI presents subsequent frames without a new configure cycle).
                if is_keeper
                    && let Some(compositor) = &state.compositor
                {
                    let empty_region = compositor.create_region(&qh, ());
                    surface.set_input_region(Some(&empty_region));
                    empty_region.destroy();
                }
                let ps = state.plasma_shell.map(|(shell, ver)| {
                    let ps = shell.get_surface(&surface, &qh, ());
                    if plasma_shell_supports_skip_taskbar(ver) {
                        ps.set_skip_taskbar(1);
                    }
                    if plasma_shell_supports_skip_switcher(ver) {
                        ps.set_skip_switcher(1);
                    }
                    ps
                });
                let _ = conn.flush();
                ps
            } else {
                None
            };

            Some(Self {
                conn,
                plasma_surface,
            })
        }

        pub(super) fn release(&mut self) {
            if let Some(ps) = self.plasma_surface.take() {
                ps.destroy();
                let _ = self.conn.flush();
            }
        }
    }
}

#[cfg(target_os = "windows")]
mod windows_impl {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
    use windows::Win32::UI::Shell::{ITaskbarList, TaskbarList};
    use windows::Win32::UI::WindowsAndMessaging::{
        GWL_EXSTYLE, GetWindowLongW, SW_HIDE, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE,
        SWP_NOSIZE, SWP_NOZORDER, SetWindowLongW, SetWindowPos, ShowWindow,
    };

    use super::tool_window_ex_style;

    pub(super) struct Win32TaskbarGuard {
        hwnd: HWND,
        is_keeper: bool,
    }

    impl Win32TaskbarGuard {
        pub(super) fn attach(window: &gpui::Window, is_keeper: bool) -> Option<Self> {
            let handle = HasWindowHandle::window_handle(window).ok()?;
            let RawWindowHandle::Win32(win32) = handle.as_raw() else {
                return None;
            };
            let hwnd = HWND(win32.hwnd.get() as *mut core::ffi::c_void);
            let guard = Self { hwnd, is_keeper };
            guard.reapply();
            Some(guard)
        }

        pub(super) fn reapply(&self) {
            unsafe {
                let current = GetWindowLongW(self.hwnd, GWL_EXSTYLE);
                let updated = tool_window_ex_style(current);
                if updated != current {
                    SetWindowLongW(self.hwnd, GWL_EXSTYLE, updated);
                    let _ = SetWindowPos(
                        self.hwnd,
                        None,
                        0,
                        0,
                        0,
                        0,
                        SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
                    );
                }

                if let Ok(taskbar) =
                    CoCreateInstance::<_, ITaskbarList>(&TaskbarList, None, CLSCTX_INPROC_SERVER)
                    && taskbar.HrInit().is_ok()
                {
                    let _ = taskbar.DeleteTab(self.hwnd);
                }

                if self.is_keeper {
                    let _ = ShowWindow(self.hwnd, SW_HIDE);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_window_ex_style_sets_toolwindow_and_clears_appwindow() {
        assert_eq!(tool_window_ex_style(0), WS_EX_TOOLWINDOW_BIT);
        assert_eq!(
            tool_window_ex_style(WS_EX_APPWINDOW_BIT),
            WS_EX_TOOLWINDOW_BIT
        );
        // Preserves unrelated extended styles (e.g. WS_EX_NOREDIRECTIONBITMAP = 0x0020_0000).
        let existing = 0x0020_0000 | WS_EX_APPWINDOW_BIT;
        assert_eq!(
            tool_window_ex_style(existing),
            0x0020_0000 | WS_EX_TOOLWINDOW_BIT
        );
        // Idempotent when already configured.
        let already = 0x0020_0000 | WS_EX_TOOLWINDOW_BIT;
        assert_eq!(tool_window_ex_style(already), already);
    }

    #[test]
    fn plasma_shell_version_caps_and_gates_requests() {
        assert_eq!(plasma_shell_bind_version(1), 1);
        assert_eq!(plasma_shell_bind_version(5), 5);
        assert_eq!(plasma_shell_bind_version(8), 8);
        assert_eq!(plasma_shell_bind_version(12), 8);

        assert!(!plasma_shell_supports_skip_taskbar(1));
        assert!(plasma_shell_supports_skip_taskbar(2));
        assert!(plasma_shell_supports_skip_taskbar(8));

        assert!(!plasma_shell_supports_skip_switcher(4));
        assert!(plasma_shell_supports_skip_switcher(5));
        assert!(plasma_shell_supports_skip_switcher(8));
    }
}
