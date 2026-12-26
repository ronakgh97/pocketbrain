use std::collections::HashSet;

use anyhow::{Result, bail};
use futures_util::stream::{SplitSink, SplitStream};
use futures_util::{SinkExt, StreamExt};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async};

use crate::parser::{Action, BattleRequest, parse_request, pick_random_action};

type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;
type WsSink = SplitSink<Ws, Message>;
type WsSource = SplitStream<Ws>;

const SERVER: &str = "ws://127.0.0.1:8000/showdown/websocket";

pub struct Player {
    username: String,
    id: String,
    max_sessions: u32,
    battles: HashSet<String>,
    read: WsSource,
    write: WsSink,
}

fn to_id(s: &str) -> String {
    s.bytes()
        .filter(u8::is_ascii_alphanumeric)
        .map(|b| (b as char).to_ascii_lowercase())
        .collect()
}

fn is_singles_format(format: &str) -> bool {
    let f = format.to_lowercase();
    !["double", "triple", "multi", "freeforall", "royal", "vgc"]
        .iter()
        .any(|x| f.contains(x))
}

impl Player {
    pub async fn connect(username: String, max_sessions: u32) -> Result<Self> {
        println!("[{username}] connecting to {SERVER}...");
        let (ws, _) = connect_async(SERVER).await?;
        let (write, read) = ws.split();
        let id = to_id(&username);
        println!("[{username}] connected");

        Ok(Player {
            username,
            id,
            max_sessions,
            battles: HashSet::new(),
            read,
            write,
        })
    }

    #[allow(unused)]
    pub async fn send_challenge(&mut self, target: &str, format: &str) -> Result<()> {
        self.send_raw(&format!("|/challenge {}, {}", to_id(target), format.trim()))
            .await
    }

    pub async fn accept_challenge(&mut self, challenger: &str) -> Result<()> {
        self.send_raw(&format!("|/accept {}", to_id(challenger)))
            .await
    }

    pub async fn decline_challenge(&mut self, challenger: &str) -> Result<()> {
        self.send_raw(&format!("|/reject {}", to_id(challenger)))
            .await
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
        loop {
            let msg = self.next_message().await?;
            let (room, body) = match msg.strip_prefix('>') {
                Some(rest) => rest.split_once('\n').unwrap_or((rest, "")),
                None => ("", msg.as_str()),
            };
            let room = room.trim();

            for line in body.lines() {
                let Some(line) = line.strip_prefix('|') else {
                    continue;
                };
                let (rtype, data) = line.split_once('|').unwrap_or((line, ""));

                match rtype {
                    "challstr" => {
                        self.send_raw(&format!("|/trn {},0,", self.username))
                            .await?;
                    }
                    "updateuser" => {
                        let mut parts = data.split('|');
                        let name = parts
                            .next()
                            .unwrap_or("")
                            .split('@')
                            .next()
                            .unwrap_or("")
                            .trim();
                        if parts.next() == Some("1") {
                            println!("[{}] logged in as {name}", self.username);
                        }
                    }
                    "pm" => self.handle_pm(data).await?,
                    "init" if data == "battle" && room.starts_with("battle-") => {
                        println!("[{}] joined {room}", self.username);
                        self.battles.insert(room.to_string());
                    }
                    "deinit" => {
                        self.battles.remove(room);
                    }
                    "request" if room.starts_with("battle-") => {
                        self.battles.insert(room.to_string());
                        if let Err(e) = self.handle_request(room, data).await {
                            eprintln!("[{room}] request error: {e:?}");
                        }
                    }
                    "win" | "tie" => {
                        if self.battles.remove(room) {
                            println!("[{}] {room} ended: {rtype} {data}", self.username);
                            self.send_raw(&format!("|/leave {room}")).await?;
                        }
                    }
                    "error" | "popup" | "nametaken" => {
                        let ctx = if room.is_empty() {
                            &self.username
                        } else {
                            room
                        };
                        eprintln!("[{ctx}] {rtype}: {data}");
                    }
                    _ => {}
                }
            }
        }
    }

    async fn handle_pm(&mut self, data: &str) -> Result<()> {
        let mut parts = data.splitn(3, '|');
        let (Some(sender), Some(receiver), Some(message)) =
            (parts.next(), parts.next(), parts.next())
        else {
            return Ok(());
        };

        let challenger = to_id(sender);
        if to_id(receiver) != self.id || challenger == self.id || challenger.is_empty() {
            return Ok(());
        }

        let Some(rest) = message.strip_prefix("/challenge ") else {
            return Ok(());
        };
        let format = rest.split('|').next().unwrap_or("").trim();
        if format.is_empty() {
            return Ok(());
        }

        if self.battles.len() < self.max_sessions as usize && is_singles_format(format) {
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
        Ok(())
    }

    async fn handle_request(&mut self, room: &str, data: &str) -> Result<()> {
        match parse_request(data)? {
            BattleRequest::Wait => {}
            BattleRequest::ForceSwitch { rqid, switches } => {
                if let Some(&slot) = switches.first() {
                    self.choose(room, &format!("switch {slot}"), rqid).await?;
                    println!("[{room}] forced switch {slot}");
                } else {
                    eprintln!("[{room}] no legal switch available for forced switch");
                }
            }
            BattleRequest::Turn {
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
