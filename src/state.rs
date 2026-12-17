use anyhow::{Result, bail};
use futures_util::stream::{SplitSink, SplitStream};
use futures_util::{SinkExt, StreamExt};
use tokio::net::TcpStream;
use tokio_tungstenite::MaybeTlsStream;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::Message;

use crate::parser::{Action, BattleRequest, parse_request, pick_random_action};
type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;
type WsSink = SplitSink<Ws, Message>;
type WsSource = SplitStream<Ws>;

pub struct Player {
    pub username: String,
    write: WsSink,
    read: WsSource,
}
const SERVER: &str = "ws://127.0.0.1:8000/showdown/websocket";

impl Player {
    pub async fn connect(username: &str) -> Result<Self> {
        let (ws, _) = connect_async(SERVER).await?;
        let (write, read) = ws.split();

        let mut player = Player {
            username: username.to_string(),
            write,
            read,
        };
        player.send_raw(&format!("|/trn {username}")).await?;
        Ok(player)
    }

    pub async fn challenge(&mut self, target: &str, format: &str) -> Result<()> {
        self.send_raw(&format!("|/challenge {target}, {format}"))
            .await
    }

    pub async fn accept(&mut self, challenger: &str) -> Result<()> {
        self.send_raw(&format!("|/accept {challenger}")).await
    }

    pub async fn choose(&mut self, room: &str, choice: &str, rqid: u32) -> Result<()> {
        self.send_raw(&format!("{room}|/choose {choice}|{rqid}"))
            .await
    }

    pub async fn next_message(&mut self) -> Result<String> {
        loop {
            match self.read.next().await {
                Some(Ok(Message::Text(t))) => return Ok(t.to_string()),
                Some(Ok(Message::Close(_))) => bail!("connection closed by server"),
                Some(Ok(_)) => continue,
                Some(Err(e)) => return Err(e.into()),
                None => bail!("something went wrong with the websocket stream"),
            }
        }
    }

    pub async fn run(&mut self, target: Option<&str>) -> Result<()> {
        let mut current_room: Option<String> = None;

        if let Some(t) = target {
            self.challenge(t, "gen6ourandombattle").await?;
            println!("[{}] challenged {}", self.username, t);
        } else {
            println!("[{}] waiting for challenge...", self.username);
        }

        loop {
            let msg = self.next_message().await?;

            // Showdown packs battle messages as ">room-id\n|type|data" lines.
            // Lobby messages arrive as "|type|data" with no room prefix.
            let (room, body) = match msg.strip_prefix('>') {
                Some(rest) => rest.split_once('\n').unwrap_or((rest, "")),
                None => ("", msg.as_str()),
            };

            for line in body.lines() {
                let line = line.strip_prefix('|').unwrap_or(line);
                let (rtype, data) = line.split_once('|').unwrap_or((line, ""));

                match rtype {
                    "updateuser" => {
                        let name = data.split('|').next().unwrap_or("?");
                        println!("[{}] logged in as {}", self.username, name.trim());
                    }
                    "challstr" => {}
                    "challfrom" => {
                        if target.is_none() {
                            self.accept(data).await?;
                            println!("[{}] accepted challenge from {}", self.username, data);
                        }
                    }
                    "joined" => {
                        if data.starts_with("battle-") {
                            current_room = Some(data.to_string());
                            println!("[{}] joined battle {}", self.username, data);
                        }
                    }
                    "request" => {
                        if let Some(r) = &current_room {
                            if r == room {
                                if let Err(e) = self.handle_request(room, data).await {
                                    eprintln!("[{}] request error: {e:?}", self.username);
                                }
                            }
                        }
                    }
                    "win" | "tie" => {
                        if let Some(r) = &current_room {
                            if r == room {
                                println!(
                                    "[{}] battle {} ended: {} {}",
                                    self.username, room, rtype, data
                                );
                                current_room = None;
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    async fn handle_request(&mut self, room: &str, data: &str) -> Result<()> {
        match parse_request(data)? {
            BattleRequest::Wait => {}
            BattleRequest::TeamPreview { rqid, max_size } => {
                let team: String = (1..=max_size).map(|i| i.to_string()).collect();
                self.choose(room, &format!("team {team}"), rqid).await?;
                println!("[{room}] team preview: {team}");
            }
            BattleRequest::ForceSwitch { rqid, switches } => {
                if let Some(&slot) = switches.first() {
                    self.choose(room, &format!("switch {slot}"), rqid).await?;
                    println!("[{room}] forced switch {slot}");
                }
            }
            BattleRequest::Turn {
                rqid,
                moves,
                switches,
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
