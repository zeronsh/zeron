use unicode_segmentation::UnicodeSegmentation;
use zgx_script::{ScriptHost, Value};

fn initial(text: &str) -> String {
    text.graphemes(true).next().map(|g| g.to_uppercase()).unwrap_or_default()
}

pub fn install(host: &ScriptHost) {
    host.function("text.initial", |arg| match arg {
        Value::Str(text) => Value::from(initial(&text).as_str()),
        _ => Value::Nil,
    });
}

#[cfg(test)]
mod tests {
    use super::initial;

    #[test]
    fn initial_uppercases_the_first_grapheme() {
        for (text, expected) in [
            ("files", "F"),
            ("日本語", "日"),
            ("école", "É"),
            ("привет", "П"),
            ("αβγ", "Α"),
            ("ßeta", "SS"),
            ("e\u{0301}cole", "E\u{0301}"),
            ("か\u{3099}", "か\u{3099}"),
            ("🇯🇵test", "🇯🇵"),
            ("👨‍👩‍👧‍👦", "👨‍👩‍👧‍👦"),
            ("", ""),
        ] {
            assert_eq!(initial(text), expected, "{text:?}");
        }
    }
}
