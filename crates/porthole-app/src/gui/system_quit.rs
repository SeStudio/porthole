//! Cmd+Q, the Dock's Quit and logging out end the app through AppKit's terminate:, which calls
//! exit() right after posting this notification and never comes back to the window's own quit.
//! exit() tears down Steam's locks under its still running network thread, which aborts with
//! "mutex lock failed: Invalid argument".

use std::ptr::NonNull;

use block2::RcBlock;
use objc2_app_kit::NSApplicationWillTerminateNotification;
use objc2_foundation::{NSNotification, NSNotificationCenter};

pub(super) fn install() {
    let block = RcBlock::new(|_: NonNull<NSNotification>| {
        crate::logbook::line("quit requested by the system");
        if !super::shut_down_steam(super::QUIT_WAIT) {
            crate::logbook::line("steam did not shut down in time, exiting without teardown");
            // SAFETY: skips the C++ teardown that would race Steam's thread; the log is written unbuffered.
            unsafe { libc::_exit(0) };
        }
    });
    // SAFETY: a nil queue runs the block on the posting thread (the main thread) before exit().
    let observer = unsafe {
        NSNotificationCenter::defaultCenter().addObserverForName_object_queue_usingBlock(
            Some(NSApplicationWillTerminateNotification),
            None,
            None,
            &block,
        )
    };
    // Lives as long as the process.
    std::mem::forget(observer);
}
