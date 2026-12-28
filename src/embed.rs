use anyhow::{Context, Result, bail};
use reqwest::Client;
use serde_json::Value;

pub struct EmbeddingClient {
    model: String,
    url: String,
    api_key: Option<String>,
    client: Client,
}
pub const VECTOR_DIM: usize = 768;
impl EmbeddingClient {
    pub fn new(model: String, url: String, api_key: Option<String>) -> Self {
        Self {
            model,
            url,
            api_key,
            client: Client::new(),
        }
    }
    pub async fn request(&self, text: &[String], vector: &mut [f32]) -> Result<()> {
        if vector.len() != VECTOR_DIM * text.len() {
            bail!(
                "invalid vector length {}, expected {}",
                vector.len(),
                VECTOR_DIM * text.len()
            );
        }
        let json = serde_json::json!({
            "model": self.model,
            "input": text,
        });

        let response: Value = if let Some(api_key) = &self.api_key {
            self.client
                .post(self.url.clone())
                .bearer_auth(api_key.clone())
                .json(&json)
                .send()
                .await?
                .error_for_status()?
                .json()
                .await?
        } else {
            self.client
                .post(self.url.clone())
                .json(&json)
                .send()
                .await?
                .error_for_status()?
                .json()
                .await?
        };

        let Some(data) = response["data"].as_array() else {
            let body: String = response.to_string();
            bail!("missing embedding data, response: {body}");
        };
        if data.len() != text.len() {
            bail!("expected {} embeddings, got {}", text.len(), data.len());
        }

        let mut is_ok = vec![false; text.len()];
        for item in data {
            let index = item["index"].as_u64().context("missing index")? as usize;
            let embedding = item["embedding"].as_array().context("missing embedding")?;

            if index >= text.len() {
                bail!("invalid embedding index {index}");
            }
            if is_ok[index] || embedding.len() != VECTOR_DIM {
                bail!("invalid embedding for index {index}");
            }

            let start = index * VECTOR_DIM;
            let output = &mut vector[start..start + VECTOR_DIM];
            for (src, dst) in embedding.iter().zip(output.iter_mut()) {
                *dst = src.as_f64().context("invalid embedding value")? as f32;
            }
            is_ok[index] = true;
        }
        if is_ok.iter().any(|ok| !ok) {
            bail!("missing embeddings in response");
        }
        Ok(())
    }
}
