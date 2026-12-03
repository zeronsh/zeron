use block::ConcreteBlock;
use core_foundation::base::TCFType;
use core_foundation::url::{CFURL, CFURLRef};
use std::ffi::c_void;
use std::path::Path;
use std::sync::mpsc;
use std::time::Duration;

type SystemSoundId = u32;

const PROPERTY_IS_UI_SOUND: u32 = u32::from_be_bytes(*b"isui");

const WAIT: Duration = Duration::from_secs(10);

#[link(name = "AudioToolbox", kind = "framework")]
unsafe extern "C" {
    fn AudioServicesCreateSystemSoundID(url: CFURLRef, id: *mut SystemSoundId) -> i32;
    fn AudioServicesDisposeSystemSoundID(id: SystemSoundId) -> i32;
    fn AudioServicesSetProperty(
        property: u32,
        specifier_size: u32,
        specifier: *const c_void,
        data_size: u32,
        data: *const c_void,
    ) -> i32;
    fn AudioServicesPlaySystemSoundWithCompletion(id: SystemSoundId, completion: *const c_void);
}

pub struct SystemSound(SystemSoundId);

impl Drop for SystemSound {
    fn drop(&mut self) {
        unsafe {
            AudioServicesDisposeSystemSoundID(self.0);
        }
    }
}

pub fn register(path: &Path) -> Result<SystemSound, String> {
    let url = CFURL::from_path(path, false).ok_or_else(|| format!("no file URL for {}", path.display()))?;
    let mut id: SystemSoundId = 0;
    let status = unsafe { AudioServicesCreateSystemSoundID(url.as_concrete_TypeRef(), &mut id) };
    if status != 0 {
        return Err(format!("the system sound server refused the sound ({status})"));
    }
    let sound = SystemSound(id);
    let ui_sound: u32 = 0;
    unsafe {
        AudioServicesSetProperty(
            PROPERTY_IS_UI_SOUND,
            size_of::<SystemSoundId>() as u32,
            (&raw const sound.0).cast(),
            size_of::<u32>() as u32,
            (&raw const ui_sound).cast(),
        );
    }
    Ok(sound)
}

impl SystemSound {
    pub fn play(&self) -> Result<(), String> {
        let (finished, wait) = mpsc::channel();
        let completion = ConcreteBlock::new(move || {
            let _ = finished.send(());
        })
        .copy();
        unsafe { AudioServicesPlaySystemSoundWithCompletion(self.0, (&raw const *completion).cast()) };
        wait.recv_timeout(WAIT).map_err(|_| "the system sound timed out".to_string())
    }
}

pub fn play_file(path: &Path) -> Result<(), String> {
    register(path)?.play()
}
