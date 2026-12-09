use std::any::{Any, TypeId};
use std::collections::{HashMap, HashSet};

struct Entry {
    kind: String,
    rows: Box<dyn Any + Send>,
    dirty: HashSet<String>,
    all: bool,
}

#[derive(Default)]
pub(super) struct RowCache {
    entries: HashMap<(String, TypeId), Entry>,
    versions: HashMap<String, u64>,
    epoch: u64,
}

impl RowCache {
    pub(super) fn touch(&mut self, kind: &str, id: &str) {
        for entry in self.entries.values_mut() {
            if entry.kind == kind && !entry.all {
                entry.dirty.insert(id.to_owned());
            }
        }
        *self.versions.entry(kind.to_owned()).or_default() += 1;
    }

    pub(super) fn touch_all(&mut self) {
        for entry in self.entries.values_mut() {
            entry.all = true;
            entry.dirty.clear();
        }
        self.epoch += 1;
    }

    pub(super) fn version(&self, kind: &str) -> u64 {
        self.epoch + self.versions.get(kind).copied().unwrap_or(0)
    }

    pub(super) fn read<T: Clone + Send + 'static>(
        &mut self,
        kind: &str,
        list: TypeId,
        rebuild: impl FnOnce() -> Vec<(String, T)>,
        refresh: impl FnMut(&str) -> Option<T>,
    ) -> Vec<T> {
        self.read_with(kind, list, rebuild, refresh, |rows| rows.values().cloned().collect())
    }

    /// [`Self::read`], but `pick` takes what it needs from the parsed rows
    /// (by id) instead of a copy of every one.
    pub(super) fn read_with<T: Clone + Send + 'static, O>(
        &mut self,
        kind: &str,
        list: TypeId,
        rebuild: impl FnOnce() -> Vec<(String, T)>,
        mut refresh: impl FnMut(&str) -> Option<T>,
        pick: impl FnOnce(&HashMap<String, T>) -> O,
    ) -> O {
        let key = (kind.to_owned(), list);
        let entry = self.entries.entry(key).or_insert_with(|| Entry {
            kind: kind.to_owned(),
            rows: Box::new(HashMap::<String, T>::new()),
            dirty: HashSet::new(),
            all: true,
        });
        let rows = entry
            .rows
            .downcast_mut::<HashMap<String, T>>()
            .expect("one entry per (kind, type)");
        if entry.all {
            *rows = rebuild().into_iter().collect();
            entry.all = false;
            entry.dirty.clear();
        } else {
            for id in entry.dirty.drain() {
                match refresh(&id) {
                    Some(value) => {
                        rows.insert(id, value);
                    }
                    None => {
                        rows.remove(&id);
                    }
                }
            }
        }
        pick(rows)
    }
}
