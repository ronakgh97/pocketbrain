mod parser;
mod state;

use state::Player;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let mut player = Player::connect("bot".to_string(), 10).await?;
    player.run().await?;
    Ok(())
}
