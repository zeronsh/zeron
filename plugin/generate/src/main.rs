use zeron_plugin_generate::{Generated, generate, zeron, zgx_src};

fn main() {
    let zgx = zgx_src();
    let zeron = zeron();
    for Generated { path, text } in generate(&zgx, &zeron) {
        let to = zeron.join(path);
        let before = std::fs::read_to_string(&to).unwrap_or_default();
        if before == text {
            println!("{path}: unchanged");
            continue;
        }
        std::fs::write(&to, &text).unwrap_or_else(|e| panic!("write {}: {e}", to.display()));
        println!("{path}: written from {}", zgx.display());
    }
}
