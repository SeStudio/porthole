use std::sync::Arc;

use iced::widget::{button, column, container, row, text};
use iced::{Element, Task};

use super::{
    i18n::tr,
    release_update::{self, Download, Release},
};

#[derive(Debug, Clone)]
pub enum Action {
    Check,
    Checked(Option<Release>),
    Download,
    Downloaded(Result<Arc<Download>, String>),
    Releases,
    Install,
    Installed(Result<(), String>),
    Later,
}

#[derive(Default)]
pub(super) struct Updater {
    release: Option<Release>,
    dismissed: Option<String>,
    automatic: bool,
    stage: Stage,
    error: Option<String>,
}

#[derive(Default)]
enum Stage {
    #[default]
    Offered,
    Downloading,
    Ready(Arc<Download>),
    Installing(Arc<Download>),
}

impl Updater {
    pub fn check() -> Task<Action> {
        Task::perform(
            async {
                match tokio::task::spawn_blocking(release_update::check).await {
                    Ok(Ok(release)) => release,
                    Ok(Err(error)) => {
                        crate::logbook::line(&format!("release check: {error}"));
                        None
                    }
                    Err(_) => None,
                }
            },
            Action::Checked,
        )
    }

    pub fn update(&mut self, action: Action) -> Task<Action> {
        match action {
            Action::Check if matches!(self.stage, Stage::Offered) => return Self::check(),
            Action::Checked(Some(release))
                if matches!(self.stage, Stage::Offered)
                    && self.dismissed.as_ref() != Some(&release.version) =>
            {
                self.automatic = can_install();
                self.release = Some(release);
            }
            Action::Download if matches!(self.stage, Stage::Offered) => {
                let Some(release) = self.release.clone() else {
                    return Task::none();
                };
                self.error = None;
                self.stage = Stage::Downloading;
                return Task::perform(
                    async move {
                        tokio::task::spawn_blocking(move || release.download())
                            .await
                            .map_err(|e| e.to_string())?
                    },
                    Action::Downloaded,
                );
            }
            Action::Downloaded(result) => match result {
                Ok(path) => self.stage = Stage::Ready(path),
                Err(message) => {
                    self.stage = Stage::Offered;
                    self.error = Some(message);
                }
            },
            Action::Releases => {
                self.error =
                    open::that_detached("https://github.com/SeStudio/porthole/releases/latest")
                        .err()
                        .map(|e| e.to_string());
            }
            Action::Install => {
                if let (Stage::Ready(path), Some(release)) = (&self.stage, &self.release) {
                    let path = path.clone();
                    let version = release.version.clone();
                    self.stage = Stage::Installing(path.clone());
                    self.error = None;
                    return Task::perform(
                        async move {
                            let result =
                                tokio::task::spawn_blocking(move || install(&path.path, &version))
                                    .await
                                    .map_err(|e| e.to_string())?;
                            result.map_err(|e| e.to_string())
                        },
                        Action::Installed,
                    );
                }
            }

            Action::Installed(Err(message)) => {
                if let Stage::Installing(path) = &self.stage {
                    self.stage = Stage::Ready(path.clone());
                }
                self.error = Some(message);
            }
            Action::Later if !matches!(self.stage, Stage::Downloading | Stage::Installing(_)) => {
                self.dismissed = self.release.take().map(|r| r.version);
                self.error = None;
                self.stage = Stage::Offered;
            }
            _ => {}
        }
        Task::none()
    }

    pub fn banner(&self) -> Option<Element<'_, Action>> {
        let release = self.release.as_ref()?;
        let title = match self.stage {
            Stage::Ready(..) => tr("update_ready").to_owned(),
            Stage::Installing(_) => tr("update_installing").to_owned(),
            _ => tr("update_available").replace("{version}", &release.version),
        };
        let mut content = column![text(title).size(16)].spacing(4);
        let mut buttons = row![].spacing(8);
        match &self.stage {
            Stage::Offered => {
                let action = if self.automatic || !release.can_download() {
                    button(tr("update_download"))
                        .on_press_maybe(release.can_download().then_some(Action::Download))
                } else {
                    button("GitHub Releases").on_press(Action::Releases)
                };
                buttons = buttons.push(action);
            }
            Stage::Downloading => content = content.push(text(tr("update_downloading"))),
            Stage::Ready(_) => {
                buttons = buttons.push(button(tr("update_restart")).on_press(Action::Install))
            }
            Stage::Installing(_) => {}
        }
        if !matches!(self.stage, Stage::Downloading | Stage::Installing(_)) {
            buttons = buttons.push(button(tr("update_later")).on_press(Action::Later));
        }
        if let Some(error) = &self.error {
            content = content.push(text(tr("update_failed").replace("{error}", error)));
        }
        Some(container(content.push(buttons.wrap())).padding(8).into())
    }
}

fn can_install() -> bool {
    #[cfg(all(target_os = "linux", feature = "addons"))]
    return super::portable_update::can_install();
    #[cfg(target_os = "macos")]
    return super::mac_update::can_install();
    #[cfg(windows)]
    return super::windows_update::can_install();
    #[cfg(not(any(
        windows,
        target_os = "macos",
        all(target_os = "linux", feature = "addons")
    )))]
    false
}

fn install(_path: &std::path::Path, _version: &str) -> std::io::Result<()> {
    #[cfg(all(target_os = "linux", feature = "addons"))]
    return restart_after_exit(super::portable_update::install_for_restart(
        _path, _version,
    )?);
    #[cfg(target_os = "macos")]
    return restart_after_exit(super::mac_update::install_for_restart(_path, _version)?);
    #[cfg(windows)]
    return super::windows_update::install(_path, _version);
    #[cfg(not(any(
        windows,
        target_os = "macos",
        all(target_os = "linux", feature = "addons")
    )))]
    Err(std::io::Error::other("Unsupported installation"))
}

#[cfg(any(target_os = "macos", all(target_os = "linux", feature = "addons")))]
fn restart_after_exit(launcher: std::path::PathBuf) -> std::io::Result<()> {
    use std::process::{ChildStdin, Command, Stdio};
    static EXIT_PIPE: std::sync::OnceLock<ChildStdin> = std::sync::OnceLock::new();
    // Closing the parent's pipe at exit releases the launcher after GUI and Steam shutdown.
    let mut child = Command::new("/bin/sh")
        .args(["-c", r#"IFS= read -r _; exec "$@""#, "porthole-restart"])
        .arg(launcher)
        .args(std::env::args_os().skip(1))
        .env_remove("PORTHOLE_TEST_UPDATE")
        .stdin(Stdio::piped())
        .spawn()?;
    EXIT_PIPE
        .set(child.stdin.take().unwrap())
        .map_err(|_| std::io::Error::other("A restart is already pending"))
}
