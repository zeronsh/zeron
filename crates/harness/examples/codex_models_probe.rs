use zeron_harness::{CodexHarness, Harness};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let harness = CodexHarness::new();
    let context = harness.model_context()?.expect("Codex context");
    println!("binary: {}", context.binary_path.display());
    println!(
        "version: {}",
        context.binary_version.as_deref().unwrap_or("unknown")
    );
    let catalog = harness.model_catalog(true).await?;
    println!("source: {}", catalog.source);
    for model in &catalog.models {
        println!("{}", model.id);
    }
    println!("models: {}", catalog.models.len());
    Ok(())
}
