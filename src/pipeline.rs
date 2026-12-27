use crate::replay::BattleReplayParser;
use crate::state::BattleStateRecord;
use anyhow::{Context, Result, bail};
use arrow_array::builder::BinaryBuilder;
use arrow_array::{ArrayRef, FixedSizeListArray, Float32Array, RecordBatch};
use arrow_ipc::writer::FileWriter;
use arrow_schema::{DataType, Field, Schema};
use rayon::prelude::*;
use reqwest::Client;
use serde_json::Value;
use std::fmt::Write as _;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::Arc;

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
        if data.len() != vector.len() {
            bail!("expected {} embeddings, got {}", vector.len(), data.len());
        }

        let mut seen = vec![false; vector.len()];
        for item in data {
            let index = item["index"].as_u64().context("missing index")? as usize;
            let embedding = item["embedding"].as_array().context("missing embedding")?;
            let output = vector.get_mut(index).context("invalid embedding index")?;
            if seen[index] || embedding.len() != output.len() {
                bail!("invalid embedding for index {index}");
            }
            for (src, dst) in embedding.iter().zip(output.iter_mut()) {
                *dst = src.as_f64().context("invalid embedding value")? as f32;
            }
            seen[index] = true;
        }
        if seen.iter().any(|s| !s) {
            bail!("missing embeddings in response");
        }
        Ok(())
    }
}

fn parse_files(files: &[PathBuf]) -> Result<Vec<BattleStateRecord>> {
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
    Ok(parsed.into_iter().flatten().collect())
}

pub async fn build_embeddings(dataset_dir: &Path, output_dir: &Path) -> Result<()> {
    let mut files = Vec::new();
    let mut entries = tokio::fs::read_dir(dataset_dir).await?;
    while let Some(entry) = entries.next_entry().await? {
        let path = entry.path();
        if path.extension().is_some_and(|x| x == "txt") {
            files.push(path);
        }
    }
    files.sort();
    if files.is_empty() {
        bail!("no replay files in {}", dataset_dir.display());
    }
    tokio::fs::create_dir_all(output_dir).await?;

    let client = EmbeddingClient::new();
    let item_field = Arc::new(Field::new("item", DataType::Float32, false));
    let schema = Arc::new(Schema::new(vec![
        Field::new(
            "embedding",
            DataType::FixedSizeList(item_field.clone(), 1024),
            false,
        ),
        Field::new("record", DataType::Binary, false),
    ]));
    let mut texts = vec![String::new(); 128];
    let mut codec = bitcode::Buffer::new();

    for (i, chunk) in files.chunks(512).enumerate() {
        let out_path = output_dir.join(format!("chunk-{i:05}.arrow"));
        if tokio::fs::try_exists(&out_path).await? {
            continue;
        }

        let chunk = chunk.to_vec();
        let records = tokio::task::spawn_blocking(move || parse_files(&chunk))
            .await
            .context("parse task failed")??;

        let tmp_path = out_path.with_extension("arrow.tmp");
        let mut writer = FileWriter::try_new_buffered(File::create(&tmp_path)?, &schema)?;

        for batch in records.chunks(128) {
            if texts.len() < batch.len() {
                texts.resize_with(batch.len(), String::new);
            }
            for (slot, record) in texts.iter_mut().zip(batch.iter()) {
                slot.clear();
                write!(slot, "{record}")?;
            }
            let mut flat = vec![0f32; batch.len() * 1024];
            let mut vectors: Vec<&mut [f32]> = flat.chunks_mut(1024).collect();
            client.request(&texts[..batch.len()], &mut vectors).await?;
            drop(vectors);

            let mut builder = BinaryBuilder::with_capacity(batch.len(), batch.len() * 256);
            for record in batch {
                builder.append_value(codec.encode(record));
            }
            let embeddings = FixedSizeListArray::new(
                item_field.clone(),
                1024,
                Arc::new(Float32Array::from(flat)),
                None,
            );
            let batch = RecordBatch::try_new(
                schema.clone(),
                vec![
                    Arc::new(embeddings) as ArrayRef,
                    Arc::new(builder.finish()) as ArrayRef,
                ],
            )?;
            writer.write(&batch)?;
        }

        writer.finish()?;
        drop(writer);
        tokio::fs::rename(&tmp_path, &out_path).await?;
    }
    Ok(())
}
