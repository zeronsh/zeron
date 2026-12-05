use std::sync::OnceLock;

static TRIM: OnceLock<fn()> = OnceLock::new();

pub fn set_trim(trim: fn()) {
    let _ = TRIM.set(trim);
}

pub(crate) fn trim() {
    if let Some(trim) = TRIM.get() {
        trim();
    }
}
