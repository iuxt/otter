//! Sparkle and its user driver live on the main thread, like GPUI's App.
use super::*;

unsafe extern "C" {
    fn otter_sparkle_start(version: *const std::ffi::c_char, package: *const std::ffi::c_char, size: u64) -> bool;
    fn otter_sparkle_poll(bytes: &mut u64, cancel: bool) -> i32;
    fn otter_sparkle_finish(proceed: bool) -> bool;
}

pub(super) fn start(release: &Release, cancel: Arc<AtomicBool>, cx: &mut App) {
    let version = std::ffi::CString::new(release.version.to_string()).unwrap();
    let package = std::ffi::CString::new(release.url.as_str()).unwrap();
    if !unsafe { otter_sparkle_start(version.as_ptr(), package.as_ptr(), release.size) } {
        return change(Download::Failed(Error::Install), cx)
    }
    cx.spawn(async move |cx| {
        let mut last = (1, 0);
        loop {
            cx.background_executor().timer(std::time::Duration::from_millis(120)).await;
            let mut written = 0;
            let cancelled = cancel.load(Ordering::Relaxed);
            let phase = unsafe { otter_sparkle_poll(&mut written, cancelled) };
            if last == (phase, written) { continue }
            last = (phase, written);
            let more = cx.update(|cx| match phase {
                1 => { change(Download::Running { written, cancel: cancel.clone() }, cx); true }
                2 | 4 => { change(Download::Installing, cx); true }
                3 => {
                    let proceed = !cancelled && save_windows(cx);
                    let accepted = unsafe { otter_sparkle_finish(proceed) };
                    if accepted { change(Download::Installing, cx); }
                    else { change(Download::Failed(if cancelled { Error::Cancelled } else if proceed { Error::Install } else { Error::Busy }), cx); }
                    accepted
                }
                _ => { change(Download::Failed(if cancelled { Error::Cancelled } else { Error::Install }), cx); false }
            });
            if !more.unwrap_or(false) { break }
        }
    }).detach();
}
