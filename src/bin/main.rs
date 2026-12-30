use anyhow::Result;
use pocketbrain::bot::BattleBot;

#[tokio::main]
async fn main() -> Result<()> {
    let mut bot = BattleBot::connect("pocketbrain".to_string()).await?;
    bot.run().await
}
