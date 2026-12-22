// Lane 03: design-lab/companions.rs on synthetic projects (tests/companions_test.sh).
// Only what the picked design file names explicitly is read, from its own asset
// folders, never through a link, and within the size limits.
#[cfg(all(test, target_os = "linux"))]
mod tests {
    include!("../saved_names.rs");
    use super::design_companions::project;
    use base64::Engine as _;
    use std::fs;
    use std::os::unix::fs::symlink;
    use std::path::{Path, PathBuf};

    fn dir(name: &str) -> PathBuf {
        let base = std::env::var_os("COMPANIONS_TEST_DIR").map(PathBuf::from).expect("COMPANIONS_TEST_DIR");
        let d = base.join(format!("design-assets-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }
    fn put(path: &Path, bytes: &[u8]) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }
    fn b64(bytes: &[u8]) -> String {
        base64::engine::general_purpose::STANDARD.encode(bytes)
    }
    fn found(path: &Path) -> Vec<(String, String)> {
        project(path).expect("the project reads").1
    }
    fn urls(list: &[(String, String)]) -> Vec<&str> {
        list.iter().map(|(u, _)| u.as_str()).collect()
    }
    const TTF: &[u8] = b"\x00\x01\x00\x00font bytes";

    #[test]
    fn document_fonts_under_fonts_are_read_as_base64() {
        let d = dir("fonts");
        put(&d.join("fonts/Inter-Regular.ttf"), TTF);
        put(&d.join("fonts/Inter-Bold.OTF"), b"OTTObold");
        put(&d.join("fonts/Family.ttc"), b"ttcfcoll");
        put(&d.join("fonts/Old.woff"), b"wOFFold");
        put(&d.join("fonts/Web.woff2"), b"wOF2web");
        put(&d.join("fonts/unlisted.ttf"), TTF);
        put(&d.join("images/a.png"), b"\x89PNG");
        let doc = d.join(format!("doc.{DESIGN_FILE_EXT}"));
        put(&doc, br#"{"version":"2.6",
            "fonts":[{"name":"Inter","styles":[
                {"url":"fonts/Inter-Regular.ttf","weight":400},
                {"url":"./fonts/Inter-Bold.OTF","weight":700},
                {"url":"fonts/Family.ttc"},{"url":"fonts/Old.woff"},
                {"url":"fonts/Web.woff2"}]}],
            "children":[{"type":"rectangle","id":"r","fill":{"type":"image","url":"images/a.png"}}]}"#);
        let got = found(&doc);
        assert_eq!(urls(&got), vec!["./fonts/Inter-Bold.OTF", "fonts/Family.ttc", "fonts/Inter-Regular.ttf", "fonts/Old.woff", "images/a.png"]);
        let regular = got.iter().find(|(u, _)| u == "fonts/Inter-Regular.ttf").unwrap();
        assert_eq!(regular.1, b64(TTF), "fonts go as base64, as lane 09's link_assets takes them");
        assert!(!urls(&got).contains(&"fonts/Web.woff2"), "WOFF2 is not a format lane 09 accepts");
        assert!(!urls(&got).contains(&"fonts/unlisted.ttf"), "a font the document does not name is not read");
    }

    #[test]
    fn only_root_font_styles_name_font_files() {
        let d = dir("root-only");
        put(&d.join("fonts/a.ttf"), TTF);
        put(&d.join("fonts/b.ttf"), TTF);
        let doc = d.join(format!("doc.{DESIGN_FILE_EXT}"));
        // a node's own "fonts" and a style url anywhere else are not doc.fonts
        put(&doc, br#"{"version":"2.6","fonts":[{"name":"A","styles":[{"url":"fonts/a.ttf"}]}],
            "children":[{"type":"frame","id":"f","fonts":[{"styles":[{"url":"fonts/b.ttf"}]}],
                "fill":{"type":"image","url":"fonts/b.ttf"}}]}"#);
        assert_eq!(urls(&found(&doc)), vec!["fonts/a.ttf"]);
    }

    #[test]
    fn font_urls_outside_the_fonts_folder_or_through_links_are_refused() {
        let d = dir("refused");
        let outside = dir("refused-outside");
        put(&outside.join("secret.ttf"), b"not yours");
        put(&outside.join("dir/x.ttf"), b"not yours");
        put(&d.join("secret.ttf"), b"beside the project");
        put(&d.join("fonts/.hidden.ttf"), TTF);
        put(&d.join("fonts/sub/deep.ttf"), TTF);
        put(&d.join("images/font.ttf"), TTF);
        symlink(outside.join("secret.ttf"), d.join("fonts/link.ttf")).unwrap();
        fs::create_dir_all(d.join("fonts/dir")).unwrap();
        let doc = d.join(format!("doc.{DESIGN_FILE_EXT}"));
        let urls_in = [
            "../secret.ttf", "fonts/../secret.ttf", "/etc/hostname", "fonts/.hidden.ttf", "fonts/sub/deep.ttf",
            "images/font.ttf", "fonts/link.ttf", "fonts/dir", "fonts/", "fonts/C:x.ttf", "https://cdn.example/f.ttf",
            "font:doc-abc", "fonts/missing.ttf", "fonts\\\\x.ttf",
        ];
        let styles: Vec<String> = urls_in.iter().map(|u| format!(r#"{{"url":"{u}"}}"#)).collect();
        put(&doc, format!(r#"{{"version":"2.6","fonts":[{{"name":"X","styles":[{}]}}],"children":[]}}"#, styles.join(",")).as_bytes());
        assert!(found(&doc).is_empty(), "{:?}", urls(&found(&doc)));
        // the whole fonts folder as a link leads nowhere either
        let e = dir("refused-folder");
        symlink(&outside, e.join("fonts")).unwrap();
        let doc = e.join(format!("doc.{DESIGN_FILE_EXT}"));
        put(&doc, br#"{"version":"2.6","fonts":[{"name":"X","styles":[{"url":"fonts/secret.ttf"}]}],"children":[]}"#);
        assert!(found(&doc).is_empty());
    }

    #[test]
    fn font_reads_are_bounded() {
        let d = dir("bounds");
        put(&d.join("fonts/big.ttf"), &vec![0u8; 10 * 1024 * 1024 + 1]);
        put(&d.join("fonts/fits.ttf"), &vec![0u8; 10 * 1024 * 1024]);
        let mut styles = vec![r#"{"url":"fonts/big.ttf"}"#.to_owned(), r#"{"url":"fonts/fits.ttf"}"#.to_owned()];
        for i in 0..40 {
            put(&d.join(format!("fonts/s{i:02}.ttf")), TTF);
            styles.push(format!(r#"{{"url":"fonts/s{i:02}.ttf"}}"#));
        }
        let doc = d.join(format!("doc.{DESIGN_FILE_EXT}"));
        put(&doc, format!(r#"{{"version":"2.6","fonts":[{{"name":"X","styles":[{}]}}],"children":[]}}"#, styles.join(",")).as_bytes());
        let got = found(&doc);
        assert!(!urls(&got).contains(&"fonts/big.ttf"), "a font over 10 MB is skipped");
        assert!(urls(&got).contains(&"fonts/fits.ttf"));
        assert_eq!(got.len(), 31, "at most 32 styles a family, the oversize one skipped");
        // families are capped too
        let fams: Vec<String> = (0..80).map(|i| format!(r#"{{"name":"F{i}","styles":[{{"url":"fonts/s{:02}.ttf"}}]}}"#, i % 40)).collect();
        put(&doc, format!(r#"{{"version":"2.6","fonts":[{}],"children":[]}}"#, fams.join(",")).as_bytes());
        assert_eq!(found(&doc).len(), 40, "the first 64 families name 40 distinct files");
        // the 32 MB budget across all companions
        for i in 0..4 {
            put(&d.join(format!("fonts/b{i}.ttf")), &vec![1u8; 9 * 1024 * 1024]);
        }
        put(&doc, br#"{"version":"2.6","fonts":[{"name":"B","styles":[{"url":"fonts/b0.ttf"},{"url":"fonts/b1.ttf"},{"url":"fonts/b2.ttf"},{"url":"fonts/b3.ttf"}]}],"children":[]}"#);
        assert_eq!(found(&doc).len(), 3, "the fourth 9 MB font is over the 32 MB budget");
    }

    #[test]
    fn a_linked_document_reads_nothing() {
        let d = dir("doc-link");
        put(&d.join("fonts/a.ttf"), TTF);
        put(&d.join(format!("real.{DESIGN_FILE_EXT}")), br#"{"version":"2.6","fonts":[{"name":"A","styles":[{"url":"fonts/a.ttf"}]}],"children":[]}"#);
        symlink(d.join(format!("real.{DESIGN_FILE_EXT}")), d.join(format!("doc.{DESIGN_FILE_EXT}"))).unwrap();
        assert!(project(&d.join(format!("doc.{DESIGN_FILE_EXT}"))).is_none());
        assert_eq!(urls(&found(&d.join(format!("real.{DESIGN_FILE_EXT}")))), vec!["fonts/a.ttf"]);
    }

    #[test]
    fn unicode_project_folders_and_names_read_nested_paths_do_not() {
        let d = dir("unicode").join("Ünïcode проект").join("глубже");
        fs::create_dir_all(&d).unwrap();
        put(&d.join("fonts/Шрифт Regular.ttf"), TTF);
        put(&d.join("images/фото.png"), b"\x89PNG");
        put(&d.join("fonts/sub/deep.ttf"), TTF);
        put(&d.join("images/sub/deep.png"), b"\x89PNG");
        let doc = d.join("дизайн карта ✓design file");
        put(&doc, "{\"version\":\"2.6\",\"fonts\":[{\"name\":\"Ш\",\"styles\":[{\"url\":\"fonts/Шрифт Regular.ttf\"},{\"url\":\"fonts/sub/deep.ttf\"}]}],\
            \"children\":[{\"type\":\"rectangle\",\"id\":\"r\",\"fill\":{\"type\":\"image\",\"url\":\"images/фото.png\"}},\
            {\"type\":\"rectangle\",\"id\":\"s\",\"fill\":{\"type\":\"image\",\"url\":\"images/sub/deep.png\"}}]}".as_bytes());
        assert_eq!(urls(&found(&doc)), vec!["fonts/Шрифт Regular.ttf", "images/фото.png"]);
    }

    // ── version 2.0.2's flat `fonts` (one entry per face) beside the earlier grouped form ──

    #[test]
    fn flat_file_fonts_name_their_files_with_weight_pairs_italic_and_axes() {
        let d = dir("flat");
        for f in ["Brand-VF.ttf", "Brand-Italic.otf", "Brand-Bold.ttf", "Mono.ttc", "Old.ttf", "unlisted.ttf"] {
            put(&d.join("fonts").join(f), TTF);
        }
        let doc = d.join(format!("doc.{DESIGN_FILE_EXT}"));
        put(&doc, br#"{"version":"2.10","fonts":[
            {"name":"Brand","url":"fonts/Brand-VF.ttf","weight":[100,900],"axes":[{"tag":"wght","start":100,"end":900}]},
            {"name":"Brand","url":"./fonts/Brand-Italic.otf","style":"italic"},
            {"name":"Brand","url":"fonts/Brand-Bold.ttf","weight":700},
            {"name":"Mono","url":"fonts/Mono.ttc"},
            {"name":"Old","styles":[{"url":"fonts/Old.ttf","weight":400,"italic":false,"bundle":false}]}],
            "children":[]}"#);
        let got = found(&doc);
        assert_eq!(urls(&got), vec!["./fonts/Brand-Italic.otf", "fonts/Brand-Bold.ttf", "fonts/Brand-VF.ttf", "fonts/Mono.ttc", "fonts/Old.ttf"]);
        assert_eq!(got.iter().find(|(u, _)| u == "fonts/Brand-VF.ttf").unwrap().1, b64(TTF), "base64, as lane 09's link_assets takes it");
        assert!(!urls(&got).contains(&"fonts/unlisted.ttf"), "a font no entry names is not read");
    }

    #[test]
    fn mixed_malformed_duplicate_and_conflicting_font_entries() {
        let d = dir("mixed");
        for f in ["flat.ttf", "grouped.ttf", "dup.ttf", "both-url.ttf", "both-styles.ttf", "noname.ttf", "badname.ttf", "numurl.ttf", "node.ttf", "fill.ttf"] {
            put(&d.join("fonts").join(f), TTF);
        }
        let doc = d.join(format!("doc.{DESIGN_FILE_EXT}"));
        put(&doc, br#"{"version":"2.10","fonts":[
            {"name":"A","url":"fonts/flat.ttf"},
            {"name":"A","styles":[{"url":"fonts/grouped.ttf"},{"url":"fonts/dup.ttf"}]},
            {"name":"B","url":"fonts/dup.ttf","weight":700},
            {"name":"C","url":"fonts/both-url.ttf","styles":[{"url":"fonts/both-styles.ttf"}]},
            {"url":"fonts/noname.ttf"},
            {"name":7,"url":"fonts/badname.ttf"},
            {"name":"D","url":12,"styles":[{"url":"fonts/numurl.ttf"}]},
            {"name":"E","url":null},
            {"name":"F","styles":"fonts/flat.ttf"},
            {"name":"G","url":"fonts/flat.ttf","weight":"heavy","style":3,"axes":"x"},
            null, 3, "fonts/noname.ttf", [{"name":"H","url":"fonts/noname.ttf"}]],
            "children":[{"type":"frame","id":"f","fonts":[{"name":"N","url":"fonts/node.ttf"}],
                "fill":{"type":"image","url":"fonts/fill.ttf"}}]}"#);
        // a flat face and grouped styles both count; a url named twice is read once; an entry
        // with a url string is a face (its styles ignored), as lane 09 reads it; no name, no file
        assert_eq!(urls(&found(&doc)), vec!["fonts/both-url.ttf", "fonts/dup.ttf", "fonts/flat.ttf", "fonts/grouped.ttf", "fonts/numurl.ttf"]);
        // a `fonts` that is not a list names nothing
        put(&doc, br#"{"version":"2.10","fonts":{"name":"A","url":"fonts/flat.ttf"},"children":[]}"#);
        assert!(found(&doc).is_empty());
        put(&doc, br#"{"version":"2.10","fonts":{"0":{"name":"A","url":"fonts/flat.ttf"}},"children":[]}"#);
        assert!(found(&doc).is_empty());
    }

    #[test]
    fn flat_font_urls_meet_the_same_path_and_type_checks() {
        let d = dir("flat-escape");
        let outside = dir("flat-escape-outside");
        put(&outside.join("secret.ttf"), TTF);
        put(&d.join("secret.ttf"), TTF);
        put(&d.join("fonts/.hidden.ttf"), TTF);
        put(&d.join("fonts/sub/deep.ttf"), TTF);
        put(&d.join("fonts/Web.woff2"), b"wOF2web");
        put(&d.join("images/font.ttf"), TTF);
        symlink(outside.join("secret.ttf"), d.join("fonts/link.ttf")).unwrap();
        fs::create_dir_all(d.join("fonts/dir.ttf")).unwrap();
        let bad = [
            "../secret.ttf", "fonts/../secret.ttf", "/etc/hostname", "fonts/.hidden.ttf", "fonts/sub/deep.ttf",
            "images/font.ttf", "fonts/link.ttf", "fonts/dir.ttf", "fonts/", "fonts/C:x.ttf", "https://cdn.example/f.ttf",
            "font:doc-abc", "fonts/missing.ttf", "fonts\\\\x.ttf", "fonts/Web.woff2", "fonts/x\\u0007.ttf",
        ];
        let entries: Vec<String> = bad.iter().map(|u| format!(r#"{{"name":"X","url":"{u}","weight":[100,900],"style":"italic"}}"#)).collect();
        let doc = d.join(format!("doc.{DESIGN_FILE_EXT}"));
        put(&doc, format!(r#"{{"version":"2.10","fonts":[{}],"children":[]}}"#, entries.join(",")).as_bytes());
        assert!(found(&doc).is_empty(), "{:?}", urls(&found(&doc)));
        // the whole fonts folder as a link leads nowhere either
        let e = dir("flat-escape-folder");
        symlink(&outside, e.join("fonts")).unwrap();
        put(&e.join(format!("doc.{DESIGN_FILE_EXT}")), br#"{"version":"2.10","fonts":[{"name":"X","url":"fonts/secret.ttf"}],"children":[]}"#);
        assert!(found(&e.join(format!("doc.{DESIGN_FILE_EXT}"))).is_empty());
    }

    #[test]
    fn flat_and_grouped_faces_share_the_family_and_entry_bounds() {
        let d = dir("flat-bounds");
        for i in 0..80 {
            put(&d.join(format!("fonts/s{i:02}.ttf")), TTF);
        }
        let doc = d.join(format!("doc.{DESIGN_FILE_EXT}"));
        // 40 flat faces of one family: 32
        let flat: Vec<String> = (0..40).map(|i| format!(r#"{{"name":"X","url":"fonts/s{i:02}.ttf"}}"#)).collect();
        put(&doc, format!(r#"{{"version":"2.10","fonts":[{}],"children":[]}}"#, flat.join(",")).as_bytes());
        assert_eq!(found(&doc).len(), 32, "at most 32 faces a family, flat too");
        // one family split across a grouped entry and flat entries shares the 32
        let grouped: Vec<String> = (0..20).map(|i| format!(r#"{{"url":"fonts/s{i:02}.ttf"}}"#)).collect();
        let more: Vec<String> = (20..40).map(|i| format!(r#"{{"name":"X","url":"fonts/s{i:02}.ttf"}}"#)).collect();
        put(&doc, format!(r#"{{"version":"2.10","fonts":[{{"name":"X","styles":[{}]}},{}],"children":[]}}"#, grouped.join(","), more.join(",")).as_bytes());
        assert_eq!(found(&doc).len(), 32, "a family's grouped styles and flat faces share its 32");
        // two grouped entries of one name share it too
        let g2: Vec<String> = (20..40).map(|i| format!(r#"{{"url":"fonts/s{i:02}.ttf"}}"#)).collect();
        put(&doc, format!(r#"{{"version":"2.10","fonts":[{{"name":"X","styles":[{}]}},{{"name":"X","styles":[{}]}}],"children":[]}}"#, grouped.join(","), g2.join(",")).as_bytes());
        assert_eq!(found(&doc).len(), 32);
        // 80 flat families of one face: the first 64
        let fams: Vec<String> = (0..80).map(|i| format!(r#"{{"name":"F{i}","url":"fonts/s{i:02}.ttf"}}"#)).collect();
        put(&doc, format!(r#"{{"version":"2.10","fonts":[{}],"children":[]}}"#, fams.join(",")).as_bytes());
        let got = found(&doc);
        assert_eq!(got.len(), 64, "at most 64 families, flat too");
        assert!(!urls(&got).contains(&"fonts/s64.ttf"));
        // a long list is looked at only up to 4096 entries
        let mut long: Vec<String> = (0..4096).map(|_| r#"{"name":"Z","url":"fonts/s00.ttf"}"#.to_owned()).collect();
        long.push(r#"{"name":"Late","url":"fonts/s01.ttf"}"#.to_owned());
        put(&doc, format!(r#"{{"version":"2.10","fonts":[{}],"children":[]}}"#, long.join(",")).as_bytes());
        assert_eq!(urls(&found(&doc)), vec!["fonts/s00.ttf"], "entries past 4096 are not read");
    }

    #[test]
    fn existing_companions_are_unchanged() {
        let d = dir("existing");
        put(&d.join("images/a.png"), b"\x89PNG");
        put(&d.join("shaders/glow.glsl"), b"void main(){}");
        put(&d.join("scripts/chart.js"), b"export default 1");
        put(&d.join("images/b.svg"), b"<svg/>");
        let doc = d.join(format!("doc.{DESIGN_FILE_EXT}"));
        put(&doc, br#"{"version":"2.6","children":[
            {"type":"rectangle","id":"r","fill":{"type":"image","url":"images/a.png"}},
            {"type":"rectangle","id":"s","fill":{"type":"shader","url":"shaders/glow.glsl"}},
            {"type":"script","id":"c","scriptUri":"scripts/chart.js"},
            {"type":"rectangle","id":"v","fill":{"type":"image","url":"images/b.svg"}}]}"#);
        let got = found(&doc);
        assert_eq!(urls(&got), vec!["images/a.png", "scripts/chart.js", "shaders/glow.glsl"]);
        assert_eq!(got[0].1, b64(b"\x89PNG"));
        assert_eq!(got[1].1, "export default 1");
    }
}
