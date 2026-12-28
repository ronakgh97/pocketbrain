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
use std::fmt::Write;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::Arc;

struct EmbeddingClient(Client);

const VECTOR_DIM: usize = 1024;

impl EmbeddingClient {
    fn new() -> Self {
        EmbeddingClient(Client::new())
    }
    async fn request(&self, text: &[String], vector: &mut [&mut [f32]]) -> Result<()> {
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

fn parse_logs(files: &[PathBuf]) -> Result<Vec<BattleStateRecord>> {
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

pub async fn build_embeddings(dataset_dir: &Path, output_dir: &Path) -> Result<()> {
    let mut files = Vec::with_capacity(20864);
    let mut entries = tokio::fs::read_dir(dataset_dir).await?;
    while let Some(entry) = entries.next_entry().await? {
        let path = entry.path();
        if path.extension().is_some_and(|x| x == "txt") {
            files.push(path);
        }
    }
    files.sort_unstable();
    if files.is_empty() {
        bail!("no replay files in {}", dataset_dir.display());
    }
    tokio::fs::create_dir_all(output_dir).await?;

    const FILE_CHUNK_SIZE: usize = 4096;
    const WRITE_BATCH_SIZE: usize = 512;

    let client = EmbeddingClient::new();
    let item_field = Arc::new(Field::new("item", DataType::Float32, false));
    let schema = Arc::new(Schema::new(vec![
        Field::new(
            "embedding",
            DataType::FixedSizeList(item_field.clone(), VECTOR_DIM as i32),
            false,
        ),
        Field::new("record", DataType::Binary, false),
    ]));
    let mut texts = vec![String::new(); 4096];
    let mut codec = bitcode::Buffer::new();

    let total_chunks = files.len().div_ceil(FILE_CHUNK_SIZE);
    for (i, chunk_files) in files.chunks(FILE_CHUNK_SIZE).enumerate() {
        let out_path = output_dir.join(format!("chunk-{i:06}.arrow"));
        if tokio::fs::try_exists(&out_path).await? {
            continue;
        }

        let chunks = chunk_files.to_vec();
        let records = tokio::task::spawn_blocking(move || parse_logs(&chunks))
            .await
            .context("parse task failed")??;

        let tmp_path = out_path.with_extension("arrow.tmp");
        let mut writer = FileWriter::try_new_buffered(File::create(&tmp_path)?, &schema)?;
        let total_records = records.len();
        let mut done_records = 0;

        for batch in records.chunks(WRITE_BATCH_SIZE) {
            if texts.len() < batch.len() {
                texts.resize_with(batch.len(), String::new);
            }
            for (slot, record) in texts.iter_mut().zip(batch.iter()) {
                slot.clear();
                write!(slot, "{record}")?;
            }
            let mut flat = vec![0f32; batch.len() * VECTOR_DIM];
            let mut vectors: Vec<&mut [f32]> = flat.chunks_mut(VECTOR_DIM).collect();
            client.request(&texts[..batch.len()], &mut vectors).await?;
            drop(vectors);

            let mut builder = BinaryBuilder::with_capacity(batch.len(), batch.len() * 256);
            for record in batch {
                builder.append_value(codec.encode(record));
            }
            let embeddings = FixedSizeListArray::new(
                item_field.clone(),
                VECTOR_DIM as i32,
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
            done_records += batch.num_rows();
            let pct = done_records as f32 * 100.0 / total_records.max(1) as f32;
            eprint!(
                "\rchunk {}/{} records {}/{} ({pct:.1}%)   ",
                i + 1,
                total_chunks,
                done_records,
                total_records
            );
            std::io::Write::flush(&mut std::io::stdout()).ok();
        }

        writer.finish()?;
        drop(writer);
        tokio::fs::rename(&tmp_path, &out_path).await?;
        eprintln!();
    }
    Ok(())
}
