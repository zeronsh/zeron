use zeron_harness::{Harness, OpencodeHarness};

#[tokio::main]
async fn main() {
    let start = std::time::Instant::now();
    match OpencodeHarness::new().models().await {
        Ok(models) => {
            for m in &models {
                eprintln!(
                    "{:40} {:28} {:?} {:?}",
                    m.id,
                    m.label,
                    m.description.as_deref().unwrap_or(""),
                    m.reasoning_levels
                );
                eprintln!("  options: {:?}", m.options);
            }
            eprintln!("--- {} models in {:?}", models.len(), start.elapsed());
        }
        Err(e) => {
            eprintln!("discovery failed: {e}");
            std::process::exit(1);
        }
    }
}
