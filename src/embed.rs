use crate::replay::BattleReplayParser;
use crate::state::BattleStateRecord;
use anyhow::{Context, Result, bail};
use rayon::prelude::*;
use reqwest::Client;
use serde_json::Value;
use std::path::PathBuf;

pub struct EmbeddingClient(Client);
pub const VECTOR_DIM: usize = 1024;
impl EmbeddingClient {
    pub fn new() -> Self {
        EmbeddingClient(Client::new())
    }
    pub async fn request(&self, text: &[String], vector: &mut [&mut [f32]]) -> Result<()> {
        if vector.iter().any(|v| v.len() != VECTOR_DIM) {
            bail!("expected {} dim embeddings", VECTOR_DIM);
        }
        let json = serde_json::json!({
            "model": "text-embedding-qwen3-embedding-0.6b",
            "input": text
        });

        let response: Value = self
            .0
            .post("http://127.0.0.1:8888/v1/embeddings")
            .json(&json)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;

        let Some(data) = response["data"].as_array() else {
            let body: String = response.to_string();
            bail!("missing embedding data, response: {body}");
        };
        if data.len() != vector.len() {
            bail!("expected {} embeddings, got {}", vector.len(), data.len());
        }

        let mut is_ok = vec![false; vector.len()];
        for item in data {
            let index = item["index"].as_u64().context("missing index")? as usize;
            let embedding = item["embedding"].as_array().context("missing embedding")?;
            let output = vector.get_mut(index).context("invalid embedding index")?;
            if is_ok[index] || embedding.len() != output.len() {
                bail!("invalid embedding for index {index}");
            }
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

pub fn parse_logs(files: &[PathBuf]) -> Result<Vec<BattleStateRecord>> {
    let parsed: Vec<Vec<BattleStateRecord>> = files
        .par_iter()
        .map(|path| -> Result<Vec<BattleStateRecord>> {
            let text = std::fs::read_to_string(path)?;
            let mut parser = BattleReplayParser::new();
            for line in text.lines() {
                parser.parse_line(line)?;
            }
            parser.finalize()
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(parsed.into_par_iter().flatten().collect())
}
