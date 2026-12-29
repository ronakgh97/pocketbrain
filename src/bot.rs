use crate::embed::{EmbeddingClient, VECTOR_DIM};
use crate::replay::BattleReplayParser;
use crate::state::{BattleAction, BattleStateQuery, BattleStateRecord};
use anyhow::{anyhow, bail, Context, Result};
use arrow_array::{Array, BinaryArray, FixedSizeListArray, Float32Array, RecordBatch};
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
    engine: QueryEngine,
    parser: Option<BattleReplayParser>,
}
const SERVER: &str = "ws://127.0.0.1:8000/showdown/websocket";

impl BattleBot {
    pub async fn connect(username: String, engine: QueryEngine) -> Result<Self> {
        let (ws, _) = connect_async(SERVER).await?;
        let (write, read) = ws.split();

        println!("[{}] connecting to {SERVER}...", username);
        let mut player = BattleBot {
            username,
            read,
            write,
            engine,
            parser: None,
        };
        player
            .send_raw(&format!("|/trn {}", player.username))
            .await?;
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
    async fn choose(&mut self, room: &str, choice: &str, rqid: Option<u32>) -> Result<()> {
        match rqid {
            Some(rqid) => self.send_raw(&format!("{room}|/choose {choice}|{rqid}")).await,
            None => self.send_raw(&format!("{room}|/choose {choice}")).await,
        }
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
        let mut logged_in = false;
        let mut pending_challenger: Option<String> = None;
        loop {
            let msg = self.next_message().await?;
            let (room, body) = match msg.strip_prefix('>') {
                Some(rest) => rest.split_once('\n').unwrap_or((rest, "")),
                None => ("", msg.as_str()),
            };

            for line in body.lines() {
                let line = line.strip_prefix('|').unwrap_or(line);
                let (rtype, data) = line.split_once('|').unwrap_or((line, ""));

                if room.starts_with("battle-") {
                    let parser = self.parser.get_or_insert_with(BattleReplayParser::new);
                    if let Err(e) = parser.parse_line(line) {
                        eprintln!("[{}] live parse error: {e}", self.username);
                    }
                }

                match rtype {
                    "updateuser" => {
                        let mut fields = data.split('|');
                        let identity = fields.next().unwrap_or("");
                        let named = fields.next() == Some("1");
                        let name = clean_identity(identity);
                        if named && !name.is_empty() {
                            self.username = name.to_string();
                            if !logged_in {
                                logged_in = true;
                                println!("[{}] logged in", self.username);
                            }
                        }
                    }
                    "challstr" => {}
                    "pm" => {
                        let parts: Vec<&str> = data.split('|').collect();
                        if parts.len() >= 3 && parts[2].starts_with("/challenge") {
                            let from = clean_identity(parts[0]);
                            let to = clean_identity(parts[1]);
                            let bot_is_to = to.eq_ignore_ascii_case(&self.username);
                            let bot_is_from = from.eq_ignore_ascii_case(&self.username);
                            if !bot_is_to && !bot_is_from {
                                continue;
                            }

                            let challenger = if bot_is_to {
                                from.to_string()
                            } else {
                                to.to_string()
                            };
                            let format = parts[2]
                                .strip_prefix("/challenge")
                                .unwrap_or("")
                                .split('|')
                                .next()
                                .unwrap_or("")
                                .trim()
                                .to_string();

                            if format.is_empty() {
                                if current_room.is_none()
                                    && pending_challenger
                                        .as_deref()
                                        .is_some_and(|p| p.eq_ignore_ascii_case(&challenger))
                                {
                                    in_session = false;
                                    pending_challenger = None;
                                }
                                continue;
                            }

                            if !bot_is_to {
                                continue;
                            }

                            if !in_session && is_gen5random_format(&format) {
                                in_session = true;
                                pending_challenger = Some(challenger.clone());
                                println!(
                                    "[{}] accepting challenge from {challenger} ({format})",
                                    self.username
                                );
                                self.accept_challenge(&challenger).await?;
                            } else {
                                println!(
                                    "[{}] declining challenge from {challenger} ({format})",
                                    self.username
                                );
                                self.decline_challenge(&challenger).await?;
                            }
                        }
                    }
                    "joined" => {
                        if data.starts_with("battle-") {
                            println!("[{}] joined battle room {data}", self.username);
                            in_session = true;
                            pending_challenger = None;
                            current_room = Some(data.to_string());
                            self.parser = Some(BattleReplayParser::new());
                        }
                    }
                    "request" => {
                        if room.starts_with("battle-") {
                            pending_challenger = None;
                        }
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
                        if room.starts_with("battle-")
                            && (current_room.as_deref() == Some(room)
                                || in_session
                                || pending_challenger.is_some())
                        {
                            in_session = false;
                            pending_challenger = None;
                            current_room = None;
                            self.parser = None;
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

    async fn handle_request(&mut self, room: &str, data: &str) -> Result<()> {
        let request: serde_json::Value = match serde_json::from_str(data) {
            Ok(request) => request,
            Err(e) => {
                eprintln!("[{}] invalid request json: {e}", self.username);
                return self.choose(room, "default", None).await;
            }
        };
        let rqid = request
            .get("rqid")
            .and_then(serde_json::Value::as_u64)
            .map(|v| v as u32);

        if request.get("wait").and_then(serde_json::Value::as_bool) == Some(true) {
            return Ok(());
        }

        let side = request.get("side").context("request missing side")?;
        let side_idx = if side.get("id").and_then(serde_json::Value::as_str) == Some("p2") {
            1usize
        } else {
            0usize
        };
        let pokemon = side
            .get("pokemon")
            .and_then(serde_json::Value::as_array)
            .context("request missing pokemon")?;

        let switch_targets: Vec<BattleAction> = pokemon
            .iter()
            .filter(|p| {
                p.get("active").and_then(serde_json::Value::as_bool) != Some(true)
                    && is_alive(p)
            })
            .filter_map(|p| {
                p.get("ident")
                    .and_then(serde_json::Value::as_str)
                    .map(|ident| BattleAction::Switch(species_name(ident).to_string()))
            })
            .collect();

        let opponent_status = self.parser.as_ref().and_then(|parser| {
            let query = parser.current_query();
            let opponent_team = if side_idx == 0 {
                &query.team2
            } else {
                &query.team1
            };
            opponent_team
                .iter()
                .find(|m| m.is_active)
                .and_then(|m| m.status_effect.clone())
        });

        let mut legal_actions: Vec<BattleAction> = Vec::new();
        let mut active_moves: Vec<(usize, String)> = Vec::new();

        if request.get("forceSwitch").is_some() {
            legal_actions.extend(switch_targets.iter().cloned());
        } else if let Some(active) = request
            .get("active")
            .and_then(serde_json::Value::as_array)
            .and_then(|a| a.first())
        {
            if let Some(moves) = active.get("moves").and_then(serde_json::Value::as_array) {
                for (idx, m) in moves.iter().enumerate() {
                    if m.get("disabled").and_then(serde_json::Value::as_bool) == Some(true) {
                        continue;
                    }
                    if let Some(name) = m.get("move").and_then(serde_json::Value::as_str) {
                        if status_move_blocked(name, opponent_status.as_deref()) {
                            continue;
                        }
                        active_moves.push((idx + 1, name.to_string()));
                        legal_actions.push(BattleAction::Move(name.to_string()));
                    }
                }
            }
            if active.get("trapped").and_then(serde_json::Value::as_bool) != Some(true) {
                legal_actions.extend(switch_targets.iter().cloned());
            }
        } else {
            return self.choose(room, "default", rqid).await;
        }

        if legal_actions.is_empty() {
            return self.choose(room, "default", rqid).await;
        }

        let ranked = if let Some(parser) = self.parser.as_ref() {
            match self
                .engine
                .query(parser.current_query(), legal_actions.clone(), side_idx, 50)
                .await
            {
                Ok(ranked) => ranked,
                Err(e) => {
                    eprintln!("[{}] query failed, using fallback: {e:?}", self.username);
                    Vec::new()
                }
            }
        } else {
            Vec::new()
        };

        if ranked.is_empty() {
            eprintln!(
                "[{}] query returned no legal votes, using fallback",
                self.username
            );
        }

        let chosen = ranked.into_iter().next().or_else(|| legal_actions.first().cloned());
        let Some(chosen) = chosen else {
            return Ok(());
        };

        let choice = match &chosen {
            BattleAction::Move(name) => active_moves
                .iter()
                .find(|(_, m)| m == name)
                .map(|(slot, _)| format!("move {slot}"))
                .unwrap_or_else(|| "default".to_string()),
            BattleAction::Switch(name) => pokemon
                .iter()
                .position(|p| {
                    p.get("ident")
                        .and_then(serde_json::Value::as_str)
                        .is_some_and(|ident| species_name(ident) == name)
                })
                .map(|i| format!("switch {}", i + 1))
                .unwrap_or_else(|| "default".to_string()),
        };

        println!("[{}] {room} choose {choice} ({chosen:?})", self.username);
        self.choose(room, &choice, rqid).await
    }

    async fn send_raw(&mut self, raw: &str) -> Result<()> {
        self.write.send(Message::text(raw)).await?;
        Ok(())
    }
}

fn clean_identity(identity: &str) -> &str {
    let identity = identity.trim_start_matches(|c: char| !c.is_alphanumeric());
    identity.strip_suffix("@!").unwrap_or(identity)
}

fn species_name(ident: &str) -> &str {
    ident.split_once(": ").map(|(_, name)| name).unwrap_or(ident)
}

fn status_move_blocked(move_name: &str, status: Option<&str>) -> bool {
    matches!(
        (move_name, status),
        ("Toxic" | "Poisonpowder", Some("Poisoned" | "Badly Poisoned"))
            | ("Will-O-Wisp", Some("Burned"))
            | ("Thunder Wave" | "Stun Spore", Some("Paralyzed"))
            | ("Spore" | "Sleep Powder" | "Yawn", Some("Asleep"))
    )
}

fn is_alive(pokemon: &serde_json::Value) -> bool {
    pokemon
        .get("condition")
        .and_then(serde_json::Value::as_str)
        .is_some_and(|condition| !condition.contains("fnt"))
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
        side: usize,
        top_k: usize,
    ) -> Result<Vec<BattleAction>> {
        if legal_actions.is_empty() || top_k == 0 {
            return Ok(Vec::new());
        }

        let text = query.to_string();
        let mut query_vector = vec![0.0f32; VECTOR_DIM];
        self.embedding_client
            .request(&[text], &mut query_vector)
            .await?;

        let query_norm = query_vector.iter().map(|v| v * v).sum::<f32>().sqrt();
        if query_norm == 0.0 {
            bail!("zero query embedding");
        }
        for value in &mut query_vector {
            *value /= query_norm;
        }

        struct Candidate {
            score: f32,
            record: Vec<u8>,
        }

        let mut pool: Vec<Candidate> = Vec::new();
        let mut threshold = f32::NEG_INFINITY;

        for chunk_idx in 0..self.embeddings.len() {
            for batch in self.read_chunk(chunk_idx)? {
                let values = Self::embedding(&batch)?;
                let records = Self::records(&batch)?;

                for row in 0..records.len() {
                    let start = row * VECTOR_DIM;
                    let embedded = &values.values()[start..start + VECTOR_DIM];

                    let mut dot = 0.0f32;
                    let mut norm = 0.0f32;
                    for (candidate_value, query_value) in embedded.iter().zip(&query_vector) {
                        dot += candidate_value * query_value;
                        norm += candidate_value * candidate_value;
                    }
                    let norm = norm.sqrt();
                    if norm == 0.0 {
                        continue;
                    }
                    let score = dot / norm;
                    if !score.is_finite() {
                        continue;
                    }

                    if pool.len() < 4096 || score > threshold {
                        pool.push(Candidate {
                            score,
                            record: records.value(row).to_vec(),
                        });
                        if pool.len() > 4096 {
                            pool.sort_by(|a, b| {
                                b.score
                                    .partial_cmp(&a.score)
                                    .unwrap_or(std::cmp::Ordering::Equal)
                            });
                            pool.truncate(2000);
                            threshold = pool.last().map(|c| c.score).unwrap_or(f32::NEG_INFINITY);
                        }
                    }
                }
            }
        }

        pool.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
        });

        let mut votes: Vec<(BattleAction, f32)> = Vec::new();
        let mut voted_neighbors = 0usize;

        for candidate in pool {
            if voted_neighbors >= top_k {
                break;
            }

            let record: BattleStateRecord = match bitcode::decode(&candidate.record) {
                Ok(record) => record,
                Err(_) => continue,
            };

            let (action, outcome, rating) = if side == 0 {
                (
                    record.p1_next_action,
                    record.p1_battle_outcome,
                    record.p1_rating,
                )
            } else {
                (
                    record.p2_next_action,
                    record.p2_battle_outcome,
                    record.p2_rating,
                )
            };

            let Some(action) = action else {
                continue;
            };
            if !legal_actions.contains(&action) {
                continue;
            }

            let outcome_factor = match outcome {
                1 => 1.0,
                0 => 0.35,
                _ => 0.1,
            };
            let rating_factor = if rating == 0 {
                0.7
            } else {
                (((rating as f32) + 100.0) / 1200.0)
                    .sqrt()
                    .clamp(0.3, 1.8)
            };
            let discount = 1.0 / (1.0 + record.remaining_turns as f32 * 0.03);
            let weight = candidate.score.max(0.0).powi(2) * outcome_factor * rating_factor * discount;

            if let Some((_, total)) = votes.iter_mut().find(|(a, _)| a == &action) {
                *total += weight;
            } else {
                votes.push((action, weight));
            }
            voted_neighbors += 1;
        }

        votes.sort_by(|a, b| {
            b.1.partial_cmp(&a.1)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        Ok(votes.into_iter().map(|(action, _)| action).collect())
    }
}
