use crate::replay::BattleReplayParser;
use anyhow::{Result, bail};
use futures_util::stream::{SplitSink, SplitStream};
use futures_util::{SinkExt, StreamExt};
use serde_json::Value;
use tokio::net::TcpStream;
use tokio_tungstenite::MaybeTlsStream;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::Message;

type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;
type WsSink = SplitSink<Ws, Message>;
type WsSource = SplitStream<Ws>;

const SERVER: &str = "ws://127.0.0.1:8000/showdown/websocket";

pub struct BattleBot {
    username: String,
    read: WsSource,
    write: WsSink,
    parser: BattleReplayParser,
    move_dex: Value,
    last_choice: Option<(String, Option<u32>, String)>,
    rejected: Vec<(String, Option<u32>, String)>,
}

const MOVEDEX_JSON: &str = include_str!("../moves.json");

impl BattleBot {
    pub async fn connect(username: String) -> Result<Self> {
        let (ws, _) = connect_async(SERVER).await?;
        let (mut write, read) = ws.split();

        println!("[{}] connected to {SERVER}", username);
        // guest login: without this the server never names us and we stay offline
        write
            .send(Message::text(format!("|/trn {username}")))
            .await?;
        Ok(BattleBot {
            username,
            read,
            write,
            parser: BattleReplayParser::new(),
            move_dex: serde_json::from_str(MOVEDEX_JSON)?,
            last_choice: None,
            rejected: Vec::new(),
        })
    }

    #[inline]
    async fn accept_challenge(&mut self, challenger: &str) -> Result<()> {
        self.send_raw(&format!("|/accept {challenger}")).await
    }

    #[inline]
    async fn decline_challenge(&mut self, challenger: &str) -> Result<()> {
        self.send_raw(&format!("|/reject {challenger}")).await
    }

    #[inline]
    async fn choose(&mut self, room: &str, choice: &str, rqid: Option<u32>) -> Result<()> {
        self.last_choice = Some((room.to_string(), rqid, choice.to_string()));
        match rqid {
            Some(rqid) => {
                self.send_raw(&format!("{room}|/choose {choice}|{rqid}"))
                    .await
            }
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
        let mut logged_in = false;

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
                    if let Err(e) = self.parser.parse_line(line) {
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
                    "pm" => {
                        let parts: Vec<&str> = data.split('|').collect();
                        if parts.len() >= 3 && parts[2].starts_with("/challenge") {
                            let from = clean_identity(parts[0]);
                            let to = clean_identity(parts[1]);
                            if to.eq_ignore_ascii_case(&self.username) {
                                let format = parts[2]
                                    .strip_prefix("/challenge")
                                    .unwrap_or("")
                                    .split('|')
                                    .next()
                                    .unwrap_or("")
                                    .trim();
                                if is_gen5random_format(format) {
                                    println!(
                                        "[{}] accepting challenge from {from} ({format})",
                                        self.username
                                    );
                                    self.accept_challenge(from).await?;
                                } else {
                                    println!(
                                        "[{}] declining challenge from {from} ({format})",
                                        self.username
                                    );
                                    self.decline_challenge(from).await?;
                                }
                            }
                        }
                    }
                    "joined" => {
                        if data.starts_with("battle-") {
                            println!("[{}] joined battle room {data}", self.username);
                            self.parser.reset();
                            self.last_choice = None;
                            self.rejected.clear();
                        }
                    }
                    "error" => {
                        eprintln!("[{}] server error: {}", self.username, data);
                        if room.starts_with("battle-")
                            && let Some((r, qr, c)) = self.last_choice.clone()
                            && r == room
                        {
                            self.rejected.push((r, qr, c));
                        }
                    }
                    "win" | "tie" | "deinit" => {
                        if room.starts_with("battle-") {
                            self.parser.reset();
                            self.last_choice = None;
                            self.rejected.clear();
                            println!(
                                "[{}] battle {room} ended: {} {}",
                                self.username, rtype, data
                            );
                        }
                    }
                    "request" => {
                        if room.starts_with("battle-")
                            && let Err(e) = self.handle_request(room, data).await
                        {
                            eprintln!("[{}] battle request error: {e:?}", self.username);
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    async fn handle_request(&mut self, room: &str, data: &str) -> Result<()> {
        if data.trim() == "null" {
            return Ok(());
        }
        let request: Value = match serde_json::from_str(data) {
            Ok(request) => request,
            Err(_) => return self.choose(room, "default", None).await,
        };

        let rqid = request
            .get("rqid")
            .and_then(Value::as_u64)
            .map(|v| v as u32);
        let is_wait = request.get("wait").and_then(Value::as_bool) == Some(true)
            || request.get("requestType").and_then(Value::as_str) == Some("wait");
        if is_wait {
            return Ok(());
        }
        if request.get("teamPreview").and_then(Value::as_bool) == Some(true) {
            return self.choose(room, "default", rqid).await;
        }

        let Some(side) = request.get("side") else {
            return self.choose(room, "default", rqid).await;
        };
        let side_idx = match side.get("id").and_then(Value::as_str) {
            Some("p1") => 0usize,
            Some("p2") => 1usize,
            _ => return self.choose(room, "default", rqid).await,
        };
        let Some(pokemon) = side.get("pokemon").and_then(Value::as_array) else {
            return self.choose(room, "default", rqid).await;
        };

        // all alive bench slots, 1-based
        let switches: Vec<String> = pokemon
            .iter()
            .enumerate()
            .filter(|(_, p)| p.get("active").and_then(Value::as_bool) != Some(true) && is_alive(p))
            .map(|(i, _)| format!("switch {}", i + 1))
            .collect();

        let force_switch = request
            .get("forceSwitch")
            .and_then(Value::as_array)
            .and_then(|a| a.first())
            .and_then(Value::as_bool)
            == Some(true);

        let mut legal: Vec<String> = Vec::new();

        if force_switch {
            legal = switches;
        } else if let Some(active) = request
            .get("active")
            .and_then(Value::as_array)
            .and_then(|a| a.first())
        {
            let query = self.parser.current_state();
            let opponent_team = if side_idx == 0 {
                &query.team2
            } else {
                &query.team1
            };
            let opponent_status = opponent_team
                .iter()
                .find(|m| m.is_active)
                .and_then(|m| m.status_effect.clone());

            let maybe_disabled = active.get("maybeDisabled").and_then(Value::as_bool) == Some(true);
            let maybe_trapped = active.get("maybeTrapped").and_then(Value::as_bool) == Some(true);
            let trapped = active.get("trapped").and_then(Value::as_bool) == Some(true);

            let mut move_entries: Vec<(usize, String, bool)> = Vec::new();
            if let Some(moves) = active.get("moves").and_then(Value::as_array) {
                for (idx, m) in moves.iter().enumerate() {
                    if move_disabled(m) {
                        continue;
                    }
                    let Some(name) = m.get("move").and_then(Value::as_str) else {
                        continue;
                    };
                    if status_move_blocked(name, opponent_status.as_deref()) {
                        continue;
                    }
                    let id = m.get("id").and_then(Value::as_str).unwrap_or(name);
                    let is_status = self
                        .move_dex
                        .get(id)
                        .and_then(|mv| mv.get("category"))
                        .and_then(Value::as_str)
                        == Some("Status");
                    move_entries.push((idx + 1, name.to_string(), is_status));
                }
            }
            let has_nonstatus = move_entries.iter().any(|(_, _, is_status)| !is_status);
            for (slot, _name, is_status) in move_entries {
                // maybeDisabled: status moves may secretly be Taunt/Disable-blocked;
                // prefer a damaging move when one exists
                if maybe_disabled && is_status && has_nonstatus {
                    continue;
                }
                legal.push(format!("move {slot}"));
            }
            if !trapped && !maybe_trapped {
                legal.extend(switches);
            } else if maybe_trapped && legal.is_empty() {
                legal.extend(switches);
            }
        } else {
            return self.choose(room, "default", rqid).await;
        }

        legal.retain(|choice| {
            !self
                .rejected
                .iter()
                .any(|(r, qr, c)| r == room && *qr == rqid && c == choice)
        });
        let Some(choice) = legal.into_iter().next() else {
            return self.choose(room, "default", rqid).await;
        };

        println!("[{}] {room} choose {choice}", self.username);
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

fn status_move_blocked(move_name: &str, status: Option<&str>) -> bool {
    matches!(
        (move_name, status),
        (
            "Toxic" | "Poisonpowder",
            Some("Poisoned" | "Badly Poisoned")
        ) | ("Will-O-Wisp", Some("Burned"))
            | ("Thunder Wave" | "Stun Spore", Some("Paralyzed"))
            | ("Spore" | "Sleep Powder" | "Yawn", Some("Asleep"))
    )
}

fn move_disabled(m: &Value) -> bool {
    let disabled = match m.get("disabled") {
        Some(Value::Bool(b)) => *b,
        Some(Value::String(s)) => s == "hidden",
        _ => false,
    };
    disabled || m.get("pp").and_then(Value::as_i64) == Some(0)
}

fn is_alive(pokemon: &Value) -> bool {
    let Some(condition) = pokemon.get("condition").and_then(Value::as_str) else {
        return false;
    };
    let first = condition.split_whitespace().next().unwrap_or("");
    match first.split('/').next().and_then(|s| s.parse::<i64>().ok()) {
        Some(0) => false,
        Some(_) => true,
        None => !condition.contains("fnt"),
    }
}

fn is_gen5random_format(format: &str) -> bool {
    let f = format.to_lowercase();
    f.contains("gen5") && f.contains("random")
}
