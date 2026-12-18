pub fn spawn_path_monitor() {
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| {
        #[cfg(target_os = "macos")]
        imp::start();
    });
}

#[cfg(target_os = "macos")]
mod imp {
    use std::ffi::{c_char, c_void};

    use block2::{Block, RcBlock};

    #[link(name = "Network", kind = "framework")]
    unsafe extern "C" {
        fn nw_path_monitor_create() -> *mut c_void;
        fn nw_path_monitor_set_update_handler(
            monitor: *mut c_void,
            handler: &Block<dyn Fn(*mut c_void)>,
        );
        fn nw_path_monitor_set_queue(monitor: *mut c_void, queue: *mut c_void);
        fn nw_path_monitor_start(monitor: *mut c_void);
        fn nw_path_get_status(path: *mut c_void) -> i32;
    }

    unsafe extern "C" {
        fn dispatch_queue_create(label: *const c_char, attr: *mut c_void) -> *mut c_void;
    }

    const NW_PATH_STATUS_SATISFIED: i32 = 1;
    const NW_PATH_STATUS_UNSATISFIED: i32 = 2;

    pub(super) fn start() {
        unsafe {
            let monitor = nw_path_monitor_create();
            if monitor.is_null() {
                tracing::warn!("net_path: NWPathMonitor unavailable");
                return;
            }
            let handler = RcBlock::new(|path: *mut c_void| {
                let status = unsafe { nw_path_get_status(path) };
                crate::wake::set_path_satisfied(status == NW_PATH_STATUS_SATISFIED);
                let online = status != NW_PATH_STATUS_UNSATISFIED;
                crate::wake::set_path_online(online);
                if online {
                    crate::wake::notify_online();
                }
            });
            let queue = dispatch_queue_create(c"zeron.net-path".as_ptr(), std::ptr::null_mut());
            nw_path_monitor_set_queue(monitor, queue);
            nw_path_monitor_set_update_handler(monitor, &handler);
            nw_path_monitor_start(monitor);
            std::mem::forget(handler);
        }
    }
}
