use anyhow::{Result, bail};
use arrow_array::builder::BinaryBuilder;
use arrow_array::{ArrayRef, FixedSizeListArray, Float32Array, RecordBatch};
use arrow_ipc::writer::FileWriter;
use arrow_schema::{DataType, Field, Schema};
use pocketbrain::embed::{EmbeddingClient, VECTOR_DIM};
use pocketbrain::replay::BattleReplayParser;
use pocketbrain::state::BattleStateRecord;
use rayon::iter::ParallelIterator;
use rayon::iter::{IntoParallelIterator, IntoParallelRefIterator};
use std::fs::File;
use std::io::Write;
use std::path::Path;
use std::sync::Arc;

#[tokio::main]
async fn main() -> Result<()> {
    let dataset_dir = Path::new("dataset");
    let output_dir = Path::new("embedding");
    tokio::fs::create_dir_all(output_dir).await?;

    // collect all replay files
    let mut files = Vec::new();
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

    // parse all files at once, before
    let total_record = files
        .par_iter()
        .map(|path| -> Result<Vec<BattleStateRecord>> {
            let text = std::fs::read_to_string(path)?;
            let mut parser = BattleReplayParser::new();
            for line in text.lines() {
                parser.parse_line(line)?;
            }
            parser.finalize()
        })
        .collect::<Result<Vec<Vec<BattleStateRecord>>>>()?
        .into_par_iter()
        .flatten()
        .collect::<Vec<BattleStateRecord>>();

    // setup embedding client and arrow writer
    const FILE_CHUNK_SIZE: usize = 16384 * 4; // record size per arrow file
    const EMBED_CHUNK_SIZE: usize = 512; // record size per embedding and writing

    let client = EmbeddingClient::new(
        "unsloth/embeddinggemma-2-GGUF".to_string(),
        "http://127.0.0.1:8888/v1/embeddings".to_string(),
        None,
    );

    let f32_field = Arc::new(Field::new("float32", DataType::Float32, false));
    let schema = Arc::new(Schema::new(vec![
        Field::new(
            "embedding",
            DataType::FixedSizeList(f32_field.clone(), VECTOR_DIM as i32),
            false,
        ),
        Field::new("record", DataType::Binary, false),
    ]));

    let mut codec = bitcode::Buffer::new();
    let mut texts = Vec::with_capacity(EMBED_CHUNK_SIZE);

    // iter over all records, chunk them into arrow files
    for (i, record_chunk) in total_record.chunks(FILE_CHUNK_SIZE).enumerate() {
        let out_path = output_dir.join(format!("chunk-{i:06}.arrow"));
        if tokio::fs::try_exists(&out_path).await? {
            continue;
        }
        let tmp_path = out_path.with_extension("arrow.tmp");

        let file = File::create(&tmp_path)?;
        let mut writer = FileWriter::try_new_buffered(file, &schema)?;

        let mut done_records = 0;

        // iter over the chunk, embed them in batches, and write to arrow
        for batch in record_chunk.chunks(EMBED_CHUNK_SIZE) {
            for record in batch {
                texts.push(record.state.to_string()); // embed the state, store the record in arrow
            }

            let mut flat_vector = vec![0.0f32; EMBED_CHUNK_SIZE * VECTOR_DIM];
            let output = &mut flat_vector[..batch.len() * VECTOR_DIM];
            client.request(&texts, output).await?;

            let mut builder = BinaryBuilder::with_capacity(batch.len(), batch.len() * 256);
            for record in batch {
                builder.append_value(codec.encode(record)); // store the record in arrow
            }

            let embeddings = FixedSizeListArray::new(
                f32_field.clone(),
                VECTOR_DIM as i32,
                Arc::new(Float32Array::from(output.to_vec())),
                None,
            );

            let arrow_batch = RecordBatch::try_new(
                schema.clone(),
                vec![
                    Arc::new(embeddings) as ArrayRef,
                    Arc::new(builder.finish()) as ArrayRef,
                ],
            )?;

            writer.write(&arrow_batch)?;
            texts.clear();

            done_records += batch.len();
            print!(
                "\rfile {}/{} | {}/{} records ({:.2}%)",
                i + 1,
                total_record.len().div_ceil(FILE_CHUNK_SIZE),
                done_records,
                record_chunk.len(),
                done_records as f64 / record_chunk.len() as f64 * 100.0
            );
            std::io::stdout().flush()?;
        }

        writer.finish()?;
        drop(writer);

        tokio::fs::rename(&tmp_path, &out_path).await?;
    }
    Ok(())
}
