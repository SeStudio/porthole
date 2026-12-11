use iced::Subscription;

use super::Message;

#[cfg(target_os = "linux")]
pub fn subscription() -> Subscription<Message> {
    Subscription::run(linux::tray_worker)
}

#[cfg(windows)]
pub fn subscription() -> Subscription<Message> {
    Subscription::run(windows::tray_worker)
}

#[cfg(not(any(target_os = "linux", windows)))]
pub fn subscription() -> Subscription<Message> {
    Subscription::none()
}

#[cfg(windows)]
mod windows {
    use std::sync::atomic::{AtomicBool, Ordering};

    use iced::futures::{SinkExt, Stream};

    use super::super::Message;

    static STARTED: AtomicBool = AtomicBool::new(false);
    // Set when the icon can't be created, so the worker shows the window rather than strand a start-in-tray launch.
    static TRAY_FAILED: AtomicBool = AtomicBool::new(false);

    pub fn tray_worker() -> impl Stream<Item = Message> {
        use iced::futures::channel::mpsc as iced_mpsc;
        iced::stream::channel(16, |mut output: iced_mpsc::Sender<Message>| async move {
            // tray-icon needs its own thread to own the icon and pump window messages; iced owns the main event loop.
            if !STARTED.swap(true, Ordering::SeqCst) {
                std::thread::spawn(run_tray);
            }
            let menu_rx = tray_icon::menu::MenuEvent::receiver();
            let tray_rx = tray_icon::TrayIconEvent::receiver();
            let mut fallback_shown = false;
            loop {
                while let Ok(event) = menu_rx.try_recv() {
                    let message = match event.id.0.as_str() {
                        "open" => Some(Message::ShowMainWindow),
                        "quit" => {
                            // Arm the watchdog off the UI thread so Quit ends the process even if the UI is wedged.
                            super::super::arm_force_quit();
                            Some(Message::Quit)
                        }
                        _ => None,
                    };
                    if let Some(message) = message
                        && output.send(message).await.is_err()
                    {
                        return;
                    }
                }
                while let Ok(event) = tray_rx.try_recv() {
                    if let tray_icon::TrayIconEvent::DoubleClick { .. } = event
                        && output.send(Message::ShowMainWindow).await.is_err()
                    {
                        return;
                    }
                }
                if TRAY_FAILED.load(Ordering::SeqCst)
                    && !fallback_shown
                {
                    fallback_shown = true;
                    if output.send(Message::ShowMainWindow).await.is_err() {
                        return;
                    }
                }
                tokio::time::sleep(std::time::Duration::from_millis(200)).await;
            }
        })
    }

    fn run_tray() {
        use tray_icon::menu::{Menu, MenuItem, PredefinedMenuItem};
        use tray_icon::{Icon, TrayIconBuilder};
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            DispatchMessageW, GetMessageW, TranslateMessage, MSG,
        };

        let menu = Menu::new();
        let _ = menu.append(&MenuItem::with_id("open", "Open Porthole", true, None));
        let _ = menu.append(&PredefinedMenuItem::separator());
        let _ = menu.append(&MenuItem::with_id("quit", "Quit", true, None));

        let mut builder = TrayIconBuilder::new().with_menu(Box::new(menu)).with_tooltip("Porthole");
        let (pixels, w, h) = super::super::icon::rgba();
        if let Ok(icon) = Icon::from_rgba(pixels, w, h) {
            builder = builder.with_icon(icon);
        }
        // Held for this thread's message loop so the icon persists; a build failure flags the tray and stops.
        let _tray = match builder.build() {
            Ok(tray) => tray,
            Err(_) => {
                TRAY_FAILED.store(true, Ordering::SeqCst);
                super::super::TRAY_DOWN.store(true, Ordering::Relaxed);
                return;
            }
        };

        // Detached for the life of the process: nothing posts WM_QUIT, so GetMessageW blocks here forever, pumping the tray.
        unsafe {
            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use iced::futures::{SinkExt, Stream};
    use ksni::menu::StandardItem;
    use ksni::{MenuItem, Tray, TrayMethods as _};
    use std::sync::atomic::Ordering;
    use std::time::Duration;
    use tokio::sync::mpsc;

    use super::super::{Message, TRAY_DOWN};

    enum TrayEvent {
        Offline,
        Open,
        Quit,
    }

    struct PortholeTray {
        tx: mpsc::UnboundedSender<TrayEvent>,
    }

    impl Tray for PortholeTray {
        fn id(&self) -> String {
            "porthole".into()
        }

        fn title(&self) -> String {
            "Porthole".into()
        }

        fn icon_pixmap(&self) -> Vec<ksni::Icon> {
            // SNI wants ARGB32 in network byte order; our icon decodes as RGBA.
            let (rgba, width, height) = super::super::icon::rgba();
            let mut data = Vec::with_capacity(rgba.len());
            for px in rgba.chunks(4) {
                if let [r, g, b, a] = px {
                    data.extend_from_slice(&[*a, *r, *g, *b]);
                }
            }
            vec![ksni::Icon { width: width as i32, height: height as i32, data }]
        }

        fn activate(&mut self, _x: i32, _y: i32) {
            let _ = self.tx.send(TrayEvent::Open);
        }

        fn watcher_offline(&self, _reason: ksni::OfflineReason) -> bool {
            TRAY_DOWN.store(true, Ordering::Relaxed);
            let _ = self.tx.send(TrayEvent::Offline);
            false
        }

        fn menu(&self) -> Vec<MenuItem<Self>> {
            vec![
                StandardItem {
                    label: "Open Porthole".into(),
                    activate: Box::new(|t: &mut Self| {
                        let _ = t.tx.send(TrayEvent::Open);
                    }),
                    ..Default::default()
                }
                .into(),
                MenuItem::Separator,
                StandardItem {
                    label: "Quit".into(),
                    activate: Box::new(|t: &mut Self| {
                        // Runs on ksni's own thread, so arming the watchdog here still kills the process if the UI is frozen.
                        super::super::arm_force_quit();
                        let _ = t.tx.send(TrayEvent::Quit);
                    }),
                    ..Default::default()
                }
                .into(),
            ]
        }
    }

    pub fn tray_worker() -> impl Stream<Item = Message> {
        use iced::futures::channel::mpsc as iced_mpsc;
        iced::stream::channel(16, |mut output: iced_mpsc::Sender<Message>| async move {
            let sandbox = crate::hostside::contained() || std::path::Path::new("/.flatpak-info").exists();
            let mut reported = false;
            loop {
                let (tx, mut rx) = mpsc::unbounded_channel();
                let tray = PortholeTray { tx };
                match tray.disable_dbus_name(sandbox).spawn().await {
                    Ok(_handle) => {
                        TRAY_DOWN.store(false, Ordering::Relaxed);
                        reported = false;
                        crate::logbook::line("tray: registered with the desktop");
                        while let Some(event) = rx.recv().await {
                            let message = match event {
                                TrayEvent::Offline => break,
                                TrayEvent::Open => Message::ShowMainWindow,
                                TrayEvent::Quit => Message::Quit,
                            };
                            if output.send(message).await.is_err() {
                                return;
                            }
                        }
                    }
                    Err(e) if !reported => crate::logbook::line(&format!("tray: registration failed: {e}")),
                    Err(_) => {}
                }
                TRAY_DOWN.store(true, Ordering::Relaxed);
                if !reported {
                    reported = true;
                    if output.send(Message::ShowMainWindow).await.is_err() {
                        return;
                    }
                }
                tokio::time::sleep(Duration::from_secs(15)).await;
            }
        })
    }
}
