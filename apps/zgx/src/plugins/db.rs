use std::path::PathBuf;

pub use zeron_plugin_db::{call, path_in};

pub fn path(id: &str) -> Option<PathBuf> {
    path_in(&crate::engine::data_dir()?.join("plugins").join(".storage"), id)
}
