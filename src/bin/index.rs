use anyhow::Result;
use anyhow::{Context, bail};
use arrow_array::builder::BinaryBuilder;
use arrow_array::{ArrayRef, FixedSizeListArray, Float32Array, RecordBatch};
use arrow_ipc::writer::FileWriter;
use arrow_schema::{DataType, Field, Schema};
use pocketbrain::embed::{EmbeddingClient, VECTOR_DIM, parse_logs};
use std::fmt::Write;
use std::fs::File;
use std::path::Path;
use std::sync::Arc;

#[tokio::main]
async fn main() -> Result<()> {
    let dataset_dir = Path::new("dataset");
    let output_dir = Path::new("embedding");

    let mut files = Vec::with_capacity(20864); // total logs in dataset/
    let mut entries = tokio::fs::read_dir(dataset_dir).await?;
    while let Some(entry) = entries.next_entry().await? {
        let path = entry.path();
        if path.extension().is_some_and(|x| x == "txt") {
            files.push(path);
        }
    }
    files.sort_unstable(); // files are unique
    if files.is_empty() {
        bail!("no replay files in {}", dataset_dir.display());
    }
    tokio::fs::create_dir_all(output_dir).await?;

    const FILE_CHUNK_SIZE: usize = 2048;
    const EMBED_CHUNK_SIZE: usize = 512;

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
    let mut codec = bitcode::Buffer::new();
    let mut texts = vec![String::new(); EMBED_CHUNK_SIZE];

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
        let total_records = records.len();
        let mut done_records = 0;
        let mut writer = FileWriter::try_new_buffered(File::create(&tmp_path)?, &schema)?;

        for batch in records.chunks(EMBED_CHUNK_SIZE) {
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
                "\rfiles {}/{} records {}/{} ({pct:.1}%)",
                i + 1,
                total_chunks,
                done_records,
                total_records
            );
            std::io::Write::flush(&mut std::io::stderr()).ok();
        }

        writer.finish()?;
        drop(writer);
        tokio::fs::rename(&tmp_path, &out_path).await?;
        eprintln!();
    }
    Ok(())
}
