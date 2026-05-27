use kazam_client::{KazamClient, KazamHandle, KazamHandler, SHOWDOWN_URL};
use kazam_protocol::{ServerMessage, User};
use std::io;
use std::sync::LazyLock;

static USERNAME: LazyLock<String> =
    LazyLock::new(|| std::env::var("USERNAME").expect("USERNAME environment variable not set"));
static PASSWORD: LazyLock<String> =
    LazyLock::new(|| std::env::var("PASSWORD").expect("PASSWORD environment variable not set"));

struct BattleLogger {
    room_id: String,
    handle: KazamHandle,
}

impl KazamHandler for BattleLogger {
    async fn on_challstr(&mut self, challstr: &str) {
        println!("[SYSTEM] Authenticating with Showdown...");

        match self
            .handle
            .login(USERNAME.as_str(), PASSWORD.as_str(), challstr)
            .await
        {
            Ok(_) => {}
            Err(e) => {
                println!("[SYSTEM] Login failed: {:?}", e);
            }
        }
    }

    async fn on_logged_in(&mut self, user: &User) {
        println!("[SYSTEM] Logged in as {:?}!", &user);
    }

    async fn on_battle_message(&mut self, room_id: Option<&str>, message: ServerMessage) {
        if room_id == Some(self.room_id.as_str()) {
            println!("{:#?}", message);
        }
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    rustls::crypto::ring::default_provider()
        .install_default()
        .ok();
    dotenv::dotenv().ok();

    println!("Connecting to Showdown at {}...", SHOWDOWN_URL);
    let mut client = KazamClient::connect(SHOWDOWN_URL).await?;
    let handler = client.handle();

    print!("Enter Room ID:");
    io::Write::flush(&mut io::stdout())?;
    let mut room_id = String::new();
    io::stdin().read_line(&mut room_id)?;
    let room_id = room_id.trim().to_string();

    let mut battle_logger = BattleLogger {
        room_id,
        handle: handler,
    };
    client.run(&mut battle_logger).await?;

    Ok(())
}
