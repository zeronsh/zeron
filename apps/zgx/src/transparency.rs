use zgx_desktop::WindowContext;
use zgx_script::{ScriptHost, Value};

pub fn install(cx: &mut WindowContext, host: &ScriptHost) {
    host.shared("system.popups_blur", !cfg!(windows));
    let shared = host.shared("system.reduced_transparency", false);
    #[cfg(windows)]
    {
        shared.set(Value::Bool(windows::reduced()));
        let (tell, mut heard) = zgx::task::latest::<bool>();
        std::thread::spawn(move || windows::watch(|reduced| tell.send(reduced)));
        cx.tasks.spawn(async move {
            while let Some(reduced) = heard.recv().await {
                shared.set(Value::Bool(reduced));
            }
        });
    }
    #[cfg(not(windows))]
    let _ = (cx, shared, Value::Nil);
}

#[cfg(windows)]
mod windows {
    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_NOTIFY, KEY_QUERY_VALUE, REG_NOTIFY_CHANGE_LAST_SET, RRF_RT_REG_DWORD, RegCloseKey, RegGetValueW,
        RegNotifyChangeKeyValue, RegOpenKeyExW,
    };

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    const KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";
    const VALUE: &str = "EnableTransparency";

    fn read(key: HKEY) -> bool {
        let value = wide(VALUE);
        let mut data: u32 = 1;
        let mut size = std::mem::size_of::<u32>() as u32;
        let status = unsafe { RegGetValueW(key, std::ptr::null(), value.as_ptr(), RRF_RT_REG_DWORD, std::ptr::null_mut(), (&mut data as *mut u32).cast(), &mut size) };
        status == ERROR_SUCCESS && data == 0
    }

    pub fn reduced() -> bool {
        let path = wide(KEY);
        let mut key: HKEY = std::ptr::null_mut();
        if unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, path.as_ptr(), 0, KEY_QUERY_VALUE, &mut key) } != ERROR_SUCCESS {
            return false;
        }
        let off = read(key);
        unsafe { RegCloseKey(key) };
        off
    }

    pub fn watch(tell: impl Fn(bool) -> bool) {
        let path = wide(KEY);
        let mut key: HKEY = std::ptr::null_mut();
        if unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, path.as_ptr(), 0, KEY_QUERY_VALUE | KEY_NOTIFY, &mut key) } != ERROR_SUCCESS {
            return;
        }
        let mut was = read(key);
        loop {
            if unsafe { RegNotifyChangeKeyValue(key, 0, REG_NOTIFY_CHANGE_LAST_SET, std::ptr::null_mut(), 0) } != ERROR_SUCCESS {
                break;
            }
            let now = read(key);
            if now != was {
                was = now;
                if !tell(now) {
                    break;
                }
            }
        }
        unsafe { RegCloseKey(key) };
    }
}
