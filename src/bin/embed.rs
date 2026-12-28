use pocketbrain::pipeline::build_embeddings;
use std::path::Path;
#[tokio::main]
async fn main() -> anyhow::Result<()> {
    build_embeddings(Path::new("dataset"), Path::new("embedding")).await?;
    Ok(())
}
