use crate::embed::EmbeddingClient;
use crate::state::{BattleAction, BattleStateQuery};
use anyhow::{anyhow, bail, Context, Result};
use arrow_array::{BinaryArray, FixedSizeListArray, Float32Array, RecordBatch};
use arrow_ipc::reader::FileReader;
use futures_util::stream::{SplitSink, SplitStream};
use futures_util::{SinkExt, StreamExt};
use memmap2::Mmap;
use std::fs::File;
use std::io::Cursor;
use std::path::PathBuf;
use tokio::net::TcpStream;
use tokio_tungstenite::MaybeTlsStream;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::Message;

type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;
type WsSink = SplitSink<Ws, Message>;
type WsSource = SplitStream<Ws>;

pub struct BattleBot {
    username: String,
    read: WsSource,
    write: WsSink,
}
const SERVER: &str = "ws://127.0.0.1:8000/showdown/websocket";

impl BattleBot {
    pub async fn connect(username: String) -> Result<Self> {
        let (ws, _) = connect_async(SERVER).await?;
        let (write, read) = ws.split();

        println!("[{}] connecting to {SERVER}...", username);
        let mut player = BattleBot {
            username,
            read,
            write,
        };
        player
            .send_raw(&format!("|/trn {}", player.username))
            .await?;
        println!("[{}] connected", player.username);
        Ok(player)
    }

    #[allow(unused)]
    async fn send_challenge(&mut self, target: &str, format: &str) -> Result<()> {
        self.send_raw(&format!("|/challenge {target}, {format}"))
            .await
    }

    #[inline]
    async fn accept_challenge(&mut self, challenger: &str) -> Result<()> {
        self.send_raw(&format!("|/accept {challenger}")).await
    }

    #[allow(unused)]
    async fn decline_challenge(&mut self, challenger: &str) -> Result<()> {
        self.send_raw(&format!("|/reject {challenger}")).await
    }

    #[inline]
    async fn choose(&mut self, room: &str, choice: &str, rqid: u32) -> Result<()> {
        self.send_raw(&format!("{room}|/choose {choice}|{rqid}"))
            .await
    }

    #[inline]
    async fn next_message(&mut self) -> Result<String> {
        loop {
            match self.read.next().await {
                Some(Ok(Message::Text(t))) => return Ok(t.to_string()),
                Some(Ok(Message::Close(_))) | None => bail!("connection closed by server"),
                Some(Ok(_)) => continue,
                Some(Err(e)) => return Err(e.into()),
            }
        }
    }

    pub async fn run(&mut self) -> Result<()> {
        let mut current_room = None;
        let mut in_session = false;
        loop {
            let msg = self.next_message().await?;
            let (room, body) = match msg.strip_prefix('>') {
                Some(rest) => rest.split_once('\n').unwrap_or((rest, "")),
                None => ("", msg.as_str()),
            };

            for line in body.lines() {
                let line = line.strip_prefix('|').unwrap_or(line);
                let (rtype, data) = line.split_once('|').unwrap_or((line, ""));

                match rtype {
                    "updateuser" => {
                        println!("[{}] logged in", self.username);
                    }
                    "challstr" => {}
                    "pm" => {
                        let parts: Vec<&str> = data.split('|').collect();
                        if parts.len() >= 3
                            && parts[1] == self.username
                            && parts[2].starts_with("/challenge")
                        {
                            let challenger = parts[0];
                            let format = parts[2]
                                .strip_prefix("/challenge")
                                .unwrap_or("")
                                .split('|')
                                .next()
                                .unwrap_or("")
                                .trim()
                                .to_string();
                            if format.is_empty() {
                                continue;
                            }
                            if !in_session && is_gen5random_format(&format) {
                                in_session = true;
                                println!(
                                    "[{}] accepting challenge from {challenger} ({format})",
                                    self.username
                                );
                                self.accept_challenge(challenger).await?;
                            } else {
                                println!(
                                    "[{}] declining challenge from {challenger} ({format})",
                                    self.username
                                );
                                self.decline_challenge(challenger).await?;
                            }
                        }
                    }
                    "joined" => {
                        if data.starts_with("battle-") {
                            println!("[{}] joined battle room {data}", self.username);
                            in_session = true;
                            current_room = Some(data.to_string());
                        }
                    }
                    "request" => {
                        if current_room.is_none() && room.starts_with("battle-") {
                            in_session = true;
                            current_room = Some(room.to_string());
                        }
                        if let Some(r) = &current_room
                            && r == room
                            && let Err(e) = self.handle_request(room, data).await
                        {
                            eprintln!("[{}] battle request error: {e:?}", self.username);
                        }
                    }
                    "error" => {
                        eprintln!("[{}] server error: {}", self.username, data);
                    }
                    "win" | "tie" | "lose" | "deinit" => {
                        if let Some(r) = &current_room
                            && r == room
                        {
                            in_session = false;
                            current_room = None;
                            println!(
                                "[{}] battle {room} ended: {} {}",
                                self.username, rtype, data
                            );
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    async fn handle_request(&mut self, _room: &str, _data: &str) -> Result<()> {
        todo!()
    }

    async fn send_raw(&mut self, raw: &str) -> Result<()> {
        self.write.send(Message::text(raw)).await?;
        Ok(())
    }
}

#[inline]
fn is_gen5random_format(format: &str) -> bool {
    let f = format.to_lowercase();
    if f.contains("gen5") && f.contains("random") {
        true
    } else {
        false
    }
}

pub struct QueryEngine {
    embeddings: Vec<Mmap>,
    embedding_client: EmbeddingClient,
}

impl QueryEngine {
    pub fn new(embedding_dir: String, embedding_client: EmbeddingClient) -> Result<Self> {
        let mut paths: Vec<PathBuf> = std::fs::read_dir(embedding_dir)?
            .filter_map(|entry| entry.ok().map(|e| e.path()))
            .filter(|path| path.extension().is_some_and(|ext| ext == "arrow"))
            .collect();

        paths.sort_unstable();
        if paths.is_empty() {
            bail!("no Arrow files found");
        }

        let mut files = Vec::with_capacity(paths.len());
        for path in paths {
            let file = File::open(&path)?;
            let mmap = unsafe { Mmap::map(&file)? };
            files.push(mmap);
        }
        Ok(Self {
            embeddings: files,
            embedding_client,
        })
    }

    fn read_chunk(&self, index: usize) -> Result<Vec<RecordBatch>> {
        let mmap = self
            .embeddings
            .get(index)
            .ok_or_else(|| anyhow!("invalid chunk index"))?;

        let reader = FileReader::try_new(Cursor::new(&mmap[..]), None)?;

        reader
            .into_iter()
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.into())
    }

    fn embedding(batch: &RecordBatch) -> Result<&Float32Array> {
        let list = batch
            .column_by_name("embedding")
            .context("missing embedding column")?
            .as_any()
            .downcast_ref::<FixedSizeListArray>()
            .context("invalid embedding column")?;

        list.values()
            .as_any()
            .downcast_ref::<Float32Array>()
            .context("invalid embedding values")
    }

    fn records(batch: &RecordBatch) -> Result<&BinaryArray> {
        batch
            .column_by_name("record")
            .context("missing record column")?
            .as_any()
            .downcast_ref::<BinaryArray>()
            .context("invalid record column")
    }

    pub async fn query(
        &self,
        query: BattleStateQuery,
        legal_actions: Vec<BattleAction>,
        top_k: usize,
    ) -> Result<Vec<BattleAction>> {
        todo!()
    }
}
