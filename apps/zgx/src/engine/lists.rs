use std::{
    cell::RefCell,
    collections::HashMap,
    rc::{Rc, Weak},
};

use serde_json::{Value as Json, json};

use super::rpc::{Rpc, Watch};

pub struct Changes {
    pub changed: Vec<Json>,
    pub removed: Vec<String>,
    pub reordered: bool,
}

pub struct Frame<'a> {
    pub list: &'a Json,
    pub changes: Option<&'a Changes>,
    key: &'static str,
}

impl Frame<'_> {
    pub fn apply_to_list(&self, list: &mut Json, index: &mut Index) {
        match (self.changes, list.as_array_mut()) {
            (Some(changes), Some(rows)) if !changes.reordered => apply_rows(rows, changes, self.key, index),
            _ => {
                *list = self.list.clone();
                index.forget();
            }
        }
    }

    pub fn apply_to_map(&self, map: &mut HashMap<String, Json>) {
        let Some(changes) = self.changes else {
            *map = by_key(self.list, self.key);
            return;
        };
        for key in &changes.removed {
            map.remove(key);
        }
        for row in &changes.changed {
            if let Some(key) = row[self.key].as_str() {
                map.insert(key.to_owned(), row.clone());
            }
        }
    }

    pub fn touched(&self) -> Option<Vec<&str>> {
        let changes = self.changes?;
        Some(
            changes
                .changed
                .iter()
                .filter_map(|row| row[self.key].as_str())
                .chain(changes.removed.iter().map(String::as_str))
                .collect(),
        )
    }
}

#[cfg(test)]
impl<'a> Frame<'a> {
    pub fn for_tests(list: &'a Json, changes: Option<&'a Changes>, key: &'static str) -> Self {
        Frame { list, changes, key }
    }
}

pub fn by_key(list: &Json, key: &str) -> HashMap<String, Json> {
    list.as_array()
        .into_iter()
        .flatten()
        .filter_map(|row| Some((row[key].as_str()?.to_owned(), row.clone())))
        .collect()
}

#[derive(Default)]
pub struct Index {
    at: HashMap<String, usize>,
    made: bool,
}

impl Index {
    pub fn forget(&mut self) {
        self.made = false;
        self.at.clear();
    }

    fn make(&mut self, rows: &[Json], key: &str) {
        self.at.clear();
        self.at.reserve(rows.len());
        for (i, row) in rows.iter().enumerate() {
            if let Some(k) = row[key].as_str() {
                self.at.insert(k.to_owned(), i);
            }
        }
        self.made = true;
        #[cfg(test)]
        work::add(rows.len());
    }

    pub fn ensure(&mut self, rows: &[Json], key: &str) {
        if !self.made {
            self.make(rows, key);
        }
    }

    pub fn find(&mut self, rows: &[Json], key: &str, k: &str) -> Option<usize> {
        if !self.made {
            self.make(rows, key);
        }
        match self.at.get(k) {
            Some(&i) if rows.get(i).is_some_and(|row| row[key].as_str() == Some(k)) => {
                if self.at.len() == rows.len() {
                    return Some(i);
                }
            }
            Some(_) => {}
            None => {
                #[cfg(test)]
                work::add(rows.len());
                if !rows.iter().any(|row| row[key].as_str() == Some(k)) {
                    return None;
                }
            }
        }
        self.make(rows, key);
        self.at.get(k).copied()
    }

    pub fn covers(&self, rows: &[Json]) -> bool {
        self.made && self.at.len() == rows.len()
    }

    fn pushed(&mut self, rows: &[Json], k: &str) {
        if self.made {
            self.at.insert(k.to_owned(), rows.len() - 1);
        }
    }
}

fn apply_rows(rows: &mut Vec<Json>, changes: &Changes, key: &str, index: &mut Index) {
    if !changes.removed.is_empty() {
        rows.retain(|row| !row[key].as_str().is_some_and(|k| changes.removed.iter().any(|r| r == k)));
        index.forget();
    }
    for row in &changes.changed {
        match row[key].as_str() {
            Some(k) => match index.find(rows, key, k) {
                Some(i) => rows[i] = row.clone(),
                None => {
                    rows.push(row.clone());
                    index.pushed(rows, k);
                }
            },
            None => rows.push(row.clone()),
        }
    }
}

#[cfg(test)]
pub(crate) mod work {
    use std::cell::Cell;
    thread_local! {
        static DONE: Cell<usize> = const { Cell::new(0) };
    }
    pub(crate) fn add(n: usize) {
        DONE.with(|d| d.set(d.get() + n));
    }
    pub(crate) fn done() -> usize {
        DONE.with(Cell::get)
    }
}

fn key_of(method: &str) -> &'static str {
    if matches!(method, "WatchSessions" | "WatchProgress") { "chatId" } else { "id" }
}

type Listener = Box<dyn Fn(&Frame)>;

struct List {
    rpc: Rpc,
    method: &'static str,
    key: &'static str,
    list: Option<Rc<Json>>,
    index: Index,
    listeners: Vec<(u64, Rc<Listener>)>,
    _watch: Option<Watch>,
}

thread_local! {
    static LISTS: RefCell<Vec<Rc<RefCell<List>>>> = const { RefCell::new(Vec::new()) };
    static NEXT: std::cell::Cell<u64> = const { std::cell::Cell::new(1) };
}

pub struct Listening {
    list: Weak<RefCell<List>>,
    id: u64,
}

impl Drop for Listening {
    fn drop(&mut self) {
        let Some(list) = self.list.upgrade() else { return };
        let empty = {
            let mut list = list.borrow_mut();
            list.listeners.retain(|(id, _)| *id != self.id);
            list.listeners.is_empty()
        };
        if empty {
            LISTS.with(|lists| lists.borrow_mut().retain(|l| !Rc::ptr_eq(l, &list)));
            list.borrow_mut()._watch.take();
        }
    }
}

pub fn listen(rpc: &Rpc, method: &'static str, on_frame: impl Fn(&Frame) + 'static) -> Listening {
    let id = NEXT.with(|n| {
        let id = n.get();
        n.set(id + 1);
        id
    });
    let listener: Rc<Listener> = Rc::new(Box::new(on_frame));
    LISTS.with(|lists| lists.borrow_mut().retain(|l| !l.borrow().rpc.is_closed()));
    let found = LISTS.with(|lists| lists.borrow().iter().find(|l| l.borrow().method == method && l.borrow().rpc.same(rpc)).cloned());
    let list = match found {
        Some(list) => {
            list.borrow_mut().listeners.push((id, listener.clone()));
            let key = list.borrow().key;
            let now = list.borrow().list.clone();
            if let Some(now) = now {
                listener(&Frame { list: &now, changes: None, key });
            }
            list
        }
        None => {
            let list = Rc::new(RefCell::new(List {
                rpc: rpc.clone(),
                method,
                key: key_of(method),
                list: None,
                index: Index::default(),
                listeners: vec![(id, listener)],
                _watch: None,
            }));
            let weak = Rc::downgrade(&list);
            let watch = rpc.watch(method, json!({ "changes": true }), move |item| {
                if let Some(list) = weak.upgrade() {
                    heard(&list, item);
                }
            });
            list.borrow_mut()._watch = Some(watch);
            LISTS.with(|lists| lists.borrow_mut().push(list.clone()));
            list
        }
    };
    Listening { list: Rc::downgrade(&list), id }
}

fn heard(list: &Rc<RefCell<List>>, item: Json) {
    let key = list.borrow().key;
    let changes = match item {
        Json::Array(_) => {
            let mut l = list.borrow_mut();
            l.list = Some(Rc::new(item));
            l.index.forget();
            None
        }
        Json::Object(mut frame) => {
            let changes = Changes {
                changed: match frame.remove("changed") {
                    Some(Json::Array(rows)) => rows,
                    _ => Vec::new(),
                },
                removed: frame
                    .get("removed")
                    .and_then(Json::as_array)
                    .map(|keys| keys.iter().filter_map(|k| k.as_str().map(str::to_owned)).collect())
                    .unwrap_or_default(),
                reordered: frame.get("order").is_some(),
            };
            let mut l = list.borrow_mut();
            let l = &mut *l;
            let Some(Json::Array(rows)) = l.list.as_mut().map(Rc::make_mut) else { return };
            apply_rows(rows, &changes, key, &mut l.index);
            if let Some(order) = frame.get("order").and_then(Json::as_array) {
                l.index.forget();
                let mut by: HashMap<String, Json> = HashMap::with_capacity(rows.len());
                for row in rows.drain(..) {
                    if let Some(k) = row[key].as_str().map(str::to_owned) {
                        by.insert(k, row);
                    }
                }
                *rows = order.iter().filter_map(|k| by.remove(k.as_str()?)).collect();
            }
            Some(changes)
        }
        _ => return,
    };
    let (now, listeners) = {
        let l = list.borrow();
        (l.list.clone(), l.listeners.iter().map(|(_, f)| f.clone()).collect::<Vec<_>>())
    };
    let Some(now) = now else { return };
    let frame = Frame { list: &now, changes: changes.as_ref(), key };
    for listener in listeners {
        listener(&frame);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame_of(list: &Json, changes: Option<&Changes>) -> Frame<'static> {
        let list: &'static Json = Box::leak(Box::new(list.clone()));
        let changes = changes.map(|c| &*Box::leak(Box::new(Changes { changed: c.changed.clone(), removed: c.removed.clone(), reordered: c.reordered })));
        Frame { list, changes, key: "id" }
    }

    #[test]
    fn a_copy_kept_from_changes_is_the_whole_list() {
        let before = json!([{ "id": "a", "n": 1 }, { "id": "b", "n": 1 }, { "id": "c", "n": 1 }]);
        let after = json!([{ "id": "a", "n": 1 }, { "id": "c", "n": 2 }, { "id": "d", "n": 0 }]);
        let changes = Changes { changed: vec![json!({ "id": "c", "n": 2 }), json!({ "id": "d", "n": 0 })], removed: vec!["b".into()], reordered: false };
        let frame = frame_of(&after, Some(&changes));
        let mut list = before.clone();
        frame.apply_to_list(&mut list, &mut Index::default());
        assert_eq!(list, after);
        let mut map = by_key(&before, "id");
        frame.apply_to_map(&mut map);
        assert_eq!(map, by_key(&after, "id"));
        assert_eq!(frame.touched(), Some(vec!["c", "d", "b"]));
        let reordered = Changes { changed: vec![], removed: vec![], reordered: true };
        let swapped = json!([{ "id": "c", "n": 2 }, { "id": "a", "n": 1 }, { "id": "d", "n": 0 }]);
        frame_of(&swapped, Some(&reordered)).apply_to_list(&mut list, &mut Index::default());
        assert_eq!(list, swapped);
        let whole = frame_of(&before, None);
        assert_eq!(whole.touched(), None);
        whole.apply_to_list(&mut list, &mut Index::default());
        assert_eq!(list, before);
    }

    #[test]
    fn a_change_costs_its_row_not_the_list() {
        let cost = |n: usize| {
            let mut list = Json::Array((0..n).map(|i| json!({ "id": format!("r{i}"), "n": 0 })).collect());
            let mut index = Index::default();
            let first = Changes { changed: vec![json!({ "id": "r1", "n": 1 })], removed: vec![], reordered: false };
            frame_of(&Json::Null, Some(&first)).apply_to_list(&mut list, &mut index);
            let before = work::done();
            for k in 0..50 {
                let row = json!({ "id": format!("r{}", (k * 37) % n), "n": k });
                let changes = Changes { changed: vec![row.clone()], removed: vec![], reordered: false };
                frame_of(&Json::Null, Some(&changes)).apply_to_list(&mut list, &mut index);
                assert_eq!(list[(k * 37) % n], row);
            }
            work::done() - before
        };
        assert_eq!(cost(100), cost(10_000));
        assert_eq!(cost(100), 0);

        let mut list = json!([{ "id": "a", "n": 0 }, { "id": "b", "n": 0 }, { "id": "c", "n": 0 }]);
        let mut index = Index::default();
        let change = |list: &mut Json, index: &mut Index, row: Json| {
            let changes = Changes { changed: vec![row], removed: vec![], reordered: false };
            frame_of(&Json::Null, Some(&changes)).apply_to_list(list, index);
        };
        change(&mut list, &mut index, json!({ "id": "c", "n": 1 }));
        list.as_array_mut().unwrap().remove(0);
        change(&mut list, &mut index, json!({ "id": "c", "n": 2 }));
        assert_eq!(list, json!([{ "id": "b", "n": 0 }, { "id": "c", "n": 2 }]));
        *list.as_array_mut().unwrap() = vec![json!({ "id": "c", "n": 3 }), json!({ "id": "a", "n": 0 })];
        change(&mut list, &mut index, json!({ "id": "a", "n": 1 }));
        change(&mut list, &mut index, json!({ "id": "d", "n": 0 }));
        assert_eq!(list, json!([{ "id": "c", "n": 3 }, { "id": "a", "n": 1 }, { "id": "d", "n": 0 }]));
        let mut list = json!([{ "id": "a", "n": 0 }, { "id": "a", "n": 1 }]);
        change(&mut list, &mut Index::default(), json!({ "id": "a", "n": 2 }));
        assert_eq!(list, json!([{ "id": "a", "n": 0 }, { "id": "a", "n": 2 }]));
    }
}
