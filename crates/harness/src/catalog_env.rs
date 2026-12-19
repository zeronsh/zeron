use std::collections::{BTreeMap, HashMap};
use std::sync::{OnceLock, PoisonError, RwLock};

use sha2::{Digest, Sha256};
use zeron_proto::HarnessId;

fn table() -> &'static RwLock<HashMap<HarnessId, BTreeMap<String, String>>> {
    static TABLE: OnceLock<RwLock<HashMap<HarnessId, BTreeMap<String, String>>>> = OnceLock::new();
    TABLE.get_or_init(Default::default)
}

pub fn set(harness: HarnessId, env: BTreeMap<String, String>) -> bool {
    let mut table = table().write().unwrap_or_else(PoisonError::into_inner);
    if env.is_empty() {
        return table.remove(&harness).is_some();
    }
    table.insert(harness, env.clone()) != Some(env)
}

pub fn get(harness: HarnessId) -> BTreeMap<String, String> {
    table()
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&harness)
        .cloned()
        .unwrap_or_default()
}

pub(crate) fn hash_into(hash: &mut Sha256, harness: HarnessId) {
    for (key, value) in get(harness) {
        for part in [key.as_bytes(), value.as_bytes()] {
            hash.update((part.len() as u64).to_le_bytes());
            hash.update(part);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_replaces_and_reports_a_change_and_empty_clears() {
        let id = HarnessId::Fx;
        let env = |v: &str| BTreeMap::from([("AI_GATEWAY_API_KEY".to_string(), v.to_string())]);
        assert!(set(id, env("k1")));
        assert!(!set(id, env("k1")));
        assert_eq!(get(id), env("k1"));
        let hash = |id| {
            let mut h = Sha256::new();
            hash_into(&mut h, id);
            h.finalize()
        };
        let first = hash(id);
        assert!(set(id, env("k2")));
        assert_ne!(hash(id), first, "a new key is a new catalog key");
        assert!(set(id, BTreeMap::new()));
        assert!(get(id).is_empty());
        assert!(!set(id, BTreeMap::new()));
    }
}
