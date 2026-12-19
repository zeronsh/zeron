use std::collections::BTreeMap;
use std::sync::OnceLock;
use zgx_script::{ScriptHost, Value};

static FAMILIES: OnceLock<Vec<(String, bool)>> = OnceLock::new();

const BUNDLED: [&str; 2] = ["Geist", "Geist Mono"];

pub fn install(host: &ScriptHost) {
    host.async_action("fonts.list", |_| async {
        let families = match FAMILIES.get() {
            Some(families) => families,
            None => {
                let found = off_thread(installed).await.ok_or("failed")?;
                FAMILIES.get_or_init(|| found)
            }
        };
        Ok(Value::List(
            families
                .iter()
                .map(|(family, mono)| {
                    Value::record([
                        ("family", Value::from(family.as_str())),
                        ("mono", Value::Bool(*mono)),
                    ])
                })
                .collect(),
        ))
    });
}

async fn off_thread<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    let (tx, mut rx) = zgx::task::latest();
    std::thread::spawn(move || {
        tx.send(work());
    });
    rx.recv().await
}

fn installed() -> Vec<(String, bool)> {
    let mut database = fontdb::Database::new();
    database.load_system_fonts();
    let mut families: BTreeMap<String, bool> = BTreeMap::new();
    for face in database.faces() {
        let Some(Some(fixed)) = database.with_face_data(face.id, |data, index| {
            ttf_parser::Face::parse(data, index)
                .ok()
                .filter(|font| font.glyph_index('m').is_some())
                .map(|font| is_fixed_width(&font))
        }) else {
            continue;
        };
        for (name, _) in &face.families {
            families
                .entry(name.clone())
                .and_modify(|all| *all &= fixed)
                .or_insert(fixed);
        }
    }
    listed(families)
}

fn listed(families: BTreeMap<String, bool>) -> Vec<(String, bool)> {
    families
        .into_iter()
        .filter(|(name, _)| !name.is_empty() && !name.starts_with('.') && !BUNDLED.contains(&name.as_str()))
        .collect()
}

const FIXED_WIDTH_TOLERANCE: f32 = 0.01;

fn is_fixed_width(font: &ttf_parser::Face) -> bool {
    let Some(advances) = ['i', 'm', 'W', '0']
        .iter()
        .map(|ch| font.glyph_index(*ch).and_then(|id| font.glyph_hor_advance(id)))
        .collect::<Option<Vec<_>>>()
    else {
        return false;
    };
    let min = advances.iter().copied().min().unwrap_or(0);
    let max = advances.iter().copied().max().unwrap_or(0);
    min > 0 && f32::from(max - min) <= FIXED_WIDTH_TOLERANCE * f32::from(min)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn face(bytes: &[u8]) -> ttf_parser::Face<'_> {
        ttf_parser::Face::parse(bytes, 0).unwrap()
    }

    #[test]
    fn geist_mono_is_fixed_width_and_geist_is_not() {
        assert!(is_fixed_width(&face(include_bytes!("../fonts/GeistMono.ttf"))));
        assert!(is_fixed_width(&face(include_bytes!("../fonts/GeistMono-Medium.ttf"))));
        assert!(!is_fixed_width(&face(include_bytes!("../fonts/Geist.ttf"))));
        assert!(!is_fixed_width(&face(include_bytes!("../fonts/InstrumentSerif-Regular.ttf"))));
    }

    #[test]
    fn the_app_s_own_and_hidden_families_are_left_out() {
        let families = BTreeMap::from([
            ("Geist".to_string(), false),
            ("Geist Mono".to_string(), true),
            (".SF NS".to_string(), false),
            ("Inter".to_string(), false),
            ("JetBrains Mono".to_string(), true),
        ]);
        assert_eq!(
            listed(families),
            vec![("Inter".to_string(), false), ("JetBrains Mono".to_string(), true)]
        );
    }
}
