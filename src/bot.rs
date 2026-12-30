use crate::replay::BattleReplayParser;
use crate::state::BattleAction;
use anyhow::{Context, Result, bail};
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

type Row = (String, String, BattleAction, bool); // my_species, foe_species, action, my_side_won

pub struct BattleBot {
    username: String,
    read: WsSource,
    write: WsSink,
    parser: BattleReplayParser,
    rows: Vec<Row>,
}

impl BattleBot {
    pub async fn connect_with_rows(username: String, rows: Vec<Row>) -> Result<Self> {
        let (ws, _) = connect_async(SERVER).await?;
        let (mut write, read) = ws.split();

        println!("[{}] connected to {SERVER}", username);
        // guest login: without this the server never names us and we stay offline
        write.send(Message::text(format!("|/trn {username}"))).await?;
        Ok(BattleBot {
            username,
            read,
            write,
            parser: BattleReplayParser::new(),
            rows,
        })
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

    #[inline]
    async fn decline_challenge(&mut self, challenger: &str) -> Result<()> {
        self.send_raw(&format!("|/reject {challenger}")).await
    }

    #[inline]
    async fn choose(&mut self, room: &str, choice: &str, rqid: Option<u32>) -> Result<()> {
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
        let mut current_room: Option<String> = None;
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
                                    pending_challenger = None;
                                }
                                continue;
                            }

                            if !bot_is_to {
                                continue;
                            }

                            if is_gen5random_format(&format) {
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
                            self.parser.reset();
                            current_room = Some(data.to_string());
                        }
                    }
                    "request" => {
                        if room.starts_with("battle-") {
                            pending_challenger = None;
                            self.parser.reset();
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
                    "win" | "tie" | "deinit" => {
                        if current_room.as_deref() == Some(room) {
                            pending_challenger = None;
                            current_room = None;
                            self.parser.reset();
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
        let request: Value = match serde_json::from_str(data) {
            Ok(request) => request,
            Err(e) => {
                eprintln!("[{}] invalid request json: {e}", self.username);
                return self.choose(room, "default", None).await;
            }
        };
        let rqid = request
            .get("rqid")
            .and_then(Value::as_u64)
            .map(|v| v as u32);

        if request.get("wait").and_then(Value::as_bool) == Some(true) {
            return Ok(());
        }

        let side = request.get("side").context("request missing side")?;
        let side_idx = if side.get("id").and_then(Value::as_str) == Some("p2") {
            1usize
        } else {
            0usize
        };
        let pokemon = side
            .get("pokemon")
            .and_then(Value::as_array)
            .context("request missing pokemon")?;

        let switch_targets: Vec<BattleAction> = pokemon
            .iter()
            .filter(|p| p.get("active").and_then(Value::as_bool) != Some(true) && is_alive(p))
            .filter_map(|p| {
                p.get("ident")
                    .and_then(Value::as_str)
                    .map(|ident| BattleAction::Switch(species_name(ident).to_string()))
            })
            .collect();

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

        let mut legal_actions: Vec<BattleAction> = Vec::new();
        let mut active_moves: Vec<(usize, String)> = Vec::new();

        if request.get("forceSwitch").is_some() {
            legal_actions.extend(switch_targets.iter().cloned());
        } else if let Some(active) = request
            .get("active")
            .and_then(Value::as_array)
            .and_then(|a| a.first())
        {
            if let Some(moves) = active.get("moves").and_then(Value::as_array) {
                for (idx, m) in moves.iter().enumerate() {
                    if m.get("disabled").and_then(Value::as_bool) == Some(true) {
                        continue;
                    }
                    if let Some(name) = m.get("move").and_then(Value::as_str) {
                        if status_move_blocked(name, opponent_status.as_deref()) {
                            continue;
                        }
                        active_moves.push((idx + 1, name.to_string()));
                        legal_actions.push(BattleAction::Move(name.to_string()));
                    }
                }
            }
            if active.get("trapped").and_then(Value::as_bool) != Some(true) {
                legal_actions.extend(switch_targets.iter().cloned());
            }
        } else {
            return self.choose(room, "default", rqid).await;
        }

        if legal_actions.is_empty() {
            return self.choose(room, "default", rqid).await;
        }

        // ---- dataset scan: what did winners do in this same matchup? ----
        let query = self.parser.current_state();
        let my_team = if side_idx == 0 {
            &query.team1
        } else {
            &query.team2
        };
        let foe_team = if side_idx == 0 {
            &query.team2
        } else {
            &query.team1
        };
        let my_species = match my_team.iter().find(|m| m.is_active) {
            Some(m) => &m.name,
            None => return self.choose(room, "default", rqid).await,
        };
        let foe_species = match foe_team.iter().find(|m| m.is_active) {
            Some(m) => &m.name,
            None => return self.choose(room, "default", rqid).await,
        };

        let mut best_action: Option<BattleAction> = None;
        let mut best_count: u32 = 0;

        for action in &legal_actions {
            let mut count = 0u32;
            for (mine, theirs, a, won) in &self.rows {
                if mine == my_species && theirs == foe_species && *won && a == action {
                    count += 1;
                }
            }
            if count > best_count {
                best_count = count;
                best_action = Some(action.clone());
            }
        }

        let chosen = best_action.or_else(|| legal_actions.first().cloned());
        let Some(chosen) = chosen else {
            return Ok(());
        };

        let choice = match &chosen {
            BattleAction::Move(name) => active_moves
                .iter()
                .find_map(|(slot, m)| (m == name).then_some(format!("move {slot}")))
                .unwrap_or_else(|| "default".to_string()),
            BattleAction::Switch(name) => pokemon
                .iter()
                .position(|p| {
                    p.get("ident")
                        .and_then(Value::as_str)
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
    ident
        .split_once(": ")
        .map(|(_, name)| name)
        .unwrap_or(ident)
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

fn is_alive(pokemon: &Value) -> bool {
    pokemon
        .get("condition")
        .and_then(Value::as_str)
        .is_some_and(|condition| !condition.contains("fnt"))
}

fn is_gen5random_format(format: &str) -> bool {
    let f = format.to_lowercase();
    f.contains("gen5") && f.contains("random")
}
