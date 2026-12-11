//! The native dialogs: the crash prompt, "Copy log" and its clipboard holder. Left out of a
//! build that only sends (the stripped server build), which has no desktop to show them on.

use std::path::Path;

use crate::{send, symbols};

const EMAIL: &str = "support@sestudio.org";

const SEND: &str = "Send report";
const COPY: &str = "Copy log";
const CONTINUE: &str = "Continue";
// Kept clear of the standard IDOK(1)/IDCANCEL(2)/... so a dismissed dialog (IDCANCEL) is never ours.
const ID_SEND: i32 = 100;
const ID_COPY: i32 = 101;
const ID_CONTINUE: i32 = 102;

/// The detached Linux clipboard daemon copy_log spawns: resolve the log and hold it on the
/// selection until another app takes over, then exit (see copy_log for why it must outlive us).
#[cfg(target_os = "linux")]
pub fn clipboard_hold(log_path: &Path) {
    let raw = crate::read_log(log_path).unwrap_or_default();
    let text = String::from_utf8_lossy(&symbols::annotate_log(raw)).into_owned();
    if let Ok(mut cb) = arboard::Clipboard::new() {
        use arboard::SetExtLinux;
        let _ = cb.set().wait().text(text);
    }
}

pub fn report(log_path: &Path) {
    match ask_main(log_path) {
        Choice::Send => match send(log_path) {
            Ok(()) => note(rfd::MessageLevel::Info, "Report sent", "Thanks - it really helps."),
            // A FRESH dialog, and NEVER show the error text: it can contain the webhook URL.
            Err(_) => {
                if let Choice::Copy = ask_send_failed(log_path) {
                    copy_log(log_path);
                }
            }
        },
        Choice::Copy => copy_log(log_path),
        Choice::Continue => {}
    }
}

enum Choice {
    Send,
    Copy,
    Continue,
}

const HEADING: &str = "Porthole closed unexpectedly last time";

fn ask_main(log_path: &Path) -> Choice {
    let content = format!(
        "Send the anonymized crash report to the developer - it helps fix what went \
         wrong. Or send it yourself: copy the log and email it to {EMAIL}.\n\n\
         Your log:\n{}",
        log_path.display()
    );
    match dialog(HEADING, &content, &[(ID_SEND, SEND), (ID_COPY, COPY), (ID_CONTINUE, CONTINUE)]) {
        ID_SEND => Choice::Send,
        ID_COPY => Choice::Copy,
        _ => Choice::Continue,
    }
}

fn ask_send_failed(log_path: &Path) -> Choice {
    let content = format!(
        "Please check your internet connection - our service may also be blocked or \
         unavailable in your region.\n\n\
         You can still send it yourself: copy the log and email it to {EMAIL}.\n\n\
         Your log:\n{}",
        log_path.display()
    );
    match dialog("Couldn't send the report", &content, &[(ID_COPY, COPY), (ID_CONTINUE, CONTINUE)]) {
        ID_COPY => Choice::Copy,
        _ => Choice::Continue,
    }
}

fn dialog(heading: &str, content: &str, buttons: &[(i32, &str)]) -> i32 {
    #[cfg(windows)]
    if let Some(id) = td(heading, content, buttons) {
        return id;
    }
    rfd_dialog(heading, content, buttons)
}

#[cfg(windows)]
fn td(heading: &str, content: &str, buttons: &[(i32, &str)]) -> Option<i32> {
    use windows_sys::Win32::UI::Controls::{
        TASKDIALOG_BUTTON, TASKDIALOGCONFIG, TaskDialogIndirect, TDF_ALLOW_DIALOG_CANCELLATION,
        TD_INFORMATION_ICON,
    };
    let title = wide("Porthole");
    let heading_w = wide(heading);
    let content_w = wide(content);
    let labels: Vec<Vec<u16>> = buttons.iter().map(|(_, l)| wide(l)).collect();
    let tbuttons: Vec<TASKDIALOG_BUTTON> = buttons
        .iter()
        .zip(&labels)
        .map(|((id, _), w)| TASKDIALOG_BUTTON { nButtonID: *id, pszButtonText: w.as_ptr() })
        .collect();
    // SAFETY: a zeroed config is valid; the fields point at the wide strings/buttons
    // above, which outlive this blocking call.
    let mut config: TASKDIALOGCONFIG = unsafe { core::mem::zeroed() };
    config.cbSize = core::mem::size_of::<TASKDIALOGCONFIG>() as u32;
    config.dwFlags = TDF_ALLOW_DIALOG_CANCELLATION;
    config.pszWindowTitle = title.as_ptr();
    config.Anonymous1.pszMainIcon = TD_INFORMATION_ICON;
    config.pszMainInstruction = heading_w.as_ptr();
    config.pszContent = content_w.as_ptr();
    config.cButtons = tbuttons.len() as u32;
    config.pButtons = tbuttons.as_ptr();
    config.nDefaultButton = buttons.first().map_or(ID_CONTINUE, |b| b.0);
    let mut pressed = 0i32;
    // SAFETY: config fully initialized; out-param receives the pressed id.
    let hr = unsafe {
        TaskDialogIndirect(&config, &mut pressed, core::ptr::null_mut(), core::ptr::null_mut())
    };
    if hr != 0 {
        return None;
    }
    Some(if buttons.iter().any(|(id, _)| *id == pressed) { pressed } else { ID_CONTINUE })
}

#[cfg(windows)]
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn rfd_dialog(heading: &str, content: &str, buttons: &[(i32, &str)]) -> i32 {
    let desc = format!("{heading}\n\n{content}");
    let base = || {
        rfd::MessageDialog::new()
            .set_level(rfd::MessageLevel::Info)
            .set_title("Porthole")
            .set_description(&desc)
    };
    let result = match buttons {
        [a, b, c] => base()
            .set_buttons(rfd::MessageButtons::YesNoCancelCustom(
                a.1.to_owned(),
                b.1.to_owned(),
                c.1.to_owned(),
            ))
            .show(),
        [a, b] => base()
            .set_buttons(rfd::MessageButtons::OkCancelCustom(a.1.to_owned(), b.1.to_owned()))
            .show(),
        _ => base().set_buttons(rfd::MessageButtons::Ok).show(),
    };
    match result {
        rfd::MessageDialogResult::Custom(l) => {
            buttons.iter().find(|(_, lbl)| *lbl == l).map_or(ID_CONTINUE, |(id, _)| *id)
        }
        rfd::MessageDialogResult::Yes | rfd::MessageDialogResult::Ok => buttons[0].0,
        rfd::MessageDialogResult::No => buttons.get(1).map_or(ID_CONTINUE, |b| b.0),
        _ => ID_CONTINUE,
    }
}

fn copy_log(log_path: &Path) {
    // Linux: a Wayland/X11 selection is owned by a LIVE client, so copying here and exiting would
    // clear it. Serve it from a DETACHED child (its own process group) that outlives us instead.
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::process::CommandExt;
        if let Ok(exe) = std::env::current_exe() {
            let spawned = std::process::Command::new(exe)
                .arg("--clipboard-hold")
                .arg(log_path)
                .process_group(0)
                .spawn()
                .is_ok();
            if spawned {
                note(
                    rfd::MessageLevel::Info,
                    "Log copied",
                    &format!("Paste it to {EMAIL} or in our Discord."),
                );
                return;
            }
        }
    }
    let raw = crate::read_log(log_path).unwrap_or_default();
    let text = String::from_utf8_lossy(&symbols::annotate_log(raw)).into_owned();
    let copied = arboard::Clipboard::new().and_then(|mut c| c.set_text(text)).is_ok();
    if !copied {
        let _ = open::that(log_path.parent().unwrap_or(log_path));
        return;
    }
    #[cfg(not(windows))]
    note(rfd::MessageLevel::Info, "Log copied", &format!("Paste it to {EMAIL} or in our Discord."));
}

fn note(level: rfd::MessageLevel, title: &str, body: &str) {
    rfd::MessageDialog::new()
        .set_level(level)
        .set_title(title)
        .set_description(body)
        .set_buttons(rfd::MessageButtons::Ok)
        .show();
}
