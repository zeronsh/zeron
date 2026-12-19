use std::time::Duration;
use zgx_desktop::WindowContext;

const AFTER: [Duration; 2] = [Duration::from_secs(10), Duration::from_secs(60)];

unsafe extern "C" {
    fn mi_collect(force: bool);
    fn mi_stats_print(out: *mut std::ffi::c_void);
}

thread_local! {
    static INSTALLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub fn install(cx: &mut WindowContext) {
    if INSTALLED.with(|i| i.replace(true)) {
        return;
    }
    if std::env::var("ZERON_ZGX_HEAP_COLLECT").is_ok_and(|v| v == "0") {
        return;
    }
    let stats = std::env::var("ZERON_ZGX_HEAP_STATS").is_ok_and(|v| v == "1");
    cx.tasks.spawn(async move {
        let mut waited = Duration::ZERO;
        for at in AFTER {
            zgx::timer::sleep(at - waited).await;
            waited = at;
            collect(stats);
        }
    });
}

fn collect(stats: bool) {
    if stats {
        eprintln!("zeron-zgx: heap: before collect");
        unsafe { mi_stats_print(std::ptr::null_mut()) };
    }
    unsafe { mi_collect(true) };
    if stats {
        eprintln!("zeron-zgx: heap: after collect");
        unsafe { mi_stats_print(std::ptr::null_mut()) };
    }
}
