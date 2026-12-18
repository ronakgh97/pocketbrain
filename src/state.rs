use anyhow::{Result, bail};
use futures_util::stream::{SplitSink, SplitStream};
use futures_util::{SinkExt, StreamExt};
use tokio::net::TcpStream;
use tokio_tungstenite::MaybeTlsStream;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::Message;

use crate::parser::{Action, BattleAction, parse_action, pick_random_action};
type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;
type WsSink = SplitSink<Ws, Message>;
type WsSource = SplitStream<Ws>;

pub struct Player {
    username: String,
    max_sessions: u32,
    current_session: u32,
    read: WsSource,
    write: WsSink,
}
const SERVER: &str = "ws://127.0.0.1:8000/showdown/websocket";

fn is_singles_format(format: &str) -> bool {
    let f = format.to_lowercase();
    !["double", "triple", "multi", "freeforall", "royal", "vgc"]
        .iter()
        .any(|x| f.contains(x))
}

impl Player {
    pub async fn connect(username: String, max_sessions: u32) -> Result<Self> {
        let (ws, _) = connect_async(SERVER).await?;
        let (write, read) = ws.split();

        println!("[{}] connecting to {SERVER}...", username);
        let mut player = Player {
            username,
            max_sessions,
            current_session: 0,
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
    pub async fn send_challenge(&mut self, target: &str, format: &str) -> Result<()> {
        self.send_raw(&format!("|/challenge {target}, {format}"))
            .await
    }

    pub async fn accept_challenge(&mut self, challenger: &str) -> Result<()> {
        self.send_raw(&format!("|/accept {challenger}")).await
    }

    pub async fn decline_challenge(&mut self, challenger: &str) -> Result<()> {
        self.send_raw(&format!("|/reject {challenger}")).await
    }

    async fn choose(&mut self, room: &str, choice: &str, rqid: u32) -> Result<()> {
        self.send_raw(&format!("{room}|/choose {choice}|{rqid}"))
            .await
    }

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
                            if self.current_session < self.max_sessions
                                && is_singles_format(&format)
                            {
                                self.current_session += 1;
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
                            current_room = Some(data.to_string());
                        }
                    }
                    "request" => {
                        if current_room.is_none() && room.starts_with("battle-") {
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
                    "win" | "tie" | "lose" => {
                        if let Some(r) = &current_room
                            && r == room
                        {
                            self.current_session = self.current_session.saturating_sub(1);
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

    async fn handle_request(&mut self, room: &str, data: &str) -> Result<()> {
        match parse_action(data)? {
            BattleAction::Wait => {}
            BattleAction::ForceSwitch { rqid, switches } => {
                if let Some(&slot) = switches.first() {
                    self.choose(room, &format!("switch {slot}"), rqid).await?;
                    println!("[{room}] forced switch {slot}");
                } else {
                    eprintln!("[{room}] no legal switch available for forced switch");
                }
            }
            BattleAction::Turn {
                rqid,
                moves,
                switches,
                trapped,
            } => {
                if let Some(action) = pick_random_action(&moves, &switches) {
                    match action {
                        Action::Move(slot) => {
                            self.choose(room, &format!("move {slot}"), rqid).await?;
                            println!("[{room}] chose move {slot}");
                        }
                        Action::Switch(slot) => {
                            self.choose(room, &format!("switch {slot}"), rqid).await?;
                            println!("[{room}] chose switch {slot}");
                        }
                    }
                } else {
                    eprintln!(
                        "[{room}] no legal action available (trapped: {trapped}, moves: {}, switches: {:?})",
                        moves.len(),
                        switches
                    );
                }
            }
        }
        Ok(())
    }

    async fn send_raw(&mut self, raw: &str) -> Result<()> {
        self.write.send(Message::text(raw)).await?;
        Ok(())
    }
}
