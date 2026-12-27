use anyhow::{Context, Result};
use reqwest::Client;
use serde_json::Value;

struct EmbeddingClient(Client);

impl EmbeddingClient {
    fn new() -> Self {
        EmbeddingClient(Client::new())
    }

    async fn request(&self, text: &[String], vector: &mut [&mut [f32]]) -> Result<()> {
        let json = serde_json::json!({
            "model": "text-embedding-qwen3-embedding-0.6b",
            "input": text,
            "encoding_format": "float"
        });

        let response: Value = self
            .0
            .post("http://localhost:8000/v1/embeddings")
            .json(&json)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;

        let data = response["data"]
            .as_array()
            .context("missing embedding data")?;

        for item in data {
            let index = item["index"].as_u64().context("missing index")? as usize;
            let embedding = item["embedding"].as_array().context("missing embedding")?;
            let output = vector.get_mut(index).context("invalid embedding index")?;
            for (src, dst) in embedding.iter().zip(output.iter_mut()) {
                *dst = src.as_f64().context("invalid embedding value")? as f32;
            }
        }
        Ok(())
    }
}
