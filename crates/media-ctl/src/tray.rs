use async_channel::Sender;
use ksni::menu::StandardItem;
use ksni::{Category, Icon, MenuItem, Tray, TrayMethods};
use media_gpui_overlay::OverlayCommand;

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
        "Media Overlay".into()
    }

    fn icon_name(&self) -> String {
        "media-overlay-symbolic".into()
    }

    fn icon_pixmap(&self) -> Vec<Icon> {
        [
            (22, &include_bytes!("../../../assets/tray-22.argb")[..]),
            (32, &include_bytes!("../../../assets/tray-32.argb")[..]),
            (64, &include_bytes!("../../../assets/tray-64.argb")[..]),
        ]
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

/// Spawns the tray on a background thread; failures (no tray host) are non-fatal.
pub fn spawn_tray(tx: Sender<OverlayCommand>) {
    std::thread::spawn(move || {
        async_io::block_on(async move {
            match (OverlayTray { tx }).spawn().await {
                Ok(_handle) => std::future::pending::<()>().await,
                Err(err) => eprintln!("[media-ctl] tray unavailable: {err}"),
            }
        });
    });
}
