use pocketbrain::bot::BattleBot;
use pocketbrain::replay::BattleReplayParser;
use pocketbrain::state::BattleAction;
use anyhow::Result;

type Row = (String, String, BattleAction, bool);

fn load_rows() -> Vec<Row> {
    let mut rows: Vec<Row> = Vec::new();
    for entry in std::fs::read_dir("dataset").expect("reading dataset") {
        let path = entry.expect("entry").path();
        if path.extension().and_then(|s| s.to_str()) != Some("txt") {
            continue;
        }
        let text = match std::fs::read_to_string(&path) {
            Ok(t) => t,
            Err(_) => continue,
        };
        let mut parser = BattleReplayParser::new();
        for line in text.lines() {
            if let Err(_) = parser.parse_line(line) {
                break;
            }
        }
        let Ok(records) = parser.finalize() else {
            continue;
        };
        for rec in records {
            if let Some(action) = &rec.p1_next_action {
                if let Some(active) = rec.state.team1.iter().find(|m| m.is_active) {
                    let foe = rec
                        .state
                        .team2
                        .iter()
                        .find(|m| m.is_active)
                        .map(|m| m.name.clone())
                        .unwrap_or_default();
                    rows.push((active.name.clone(), foe, action.clone(), rec.p1_battle_outcome == 1));
                }
            }
            if let Some(action) = &rec.p2_next_action {
                if let Some(active) = rec.state.team2.iter().find(|m| m.is_active) {
                    let foe = rec
                        .state
                        .team1
                        .iter()
                        .find(|m| m.is_active)
                        .map(|m| m.name.clone())
                        .unwrap_or_default();
                    rows.push((active.name.clone(), foe, action.clone(), rec.p2_battle_outcome == 1));
                }
            }
        }
    }
    rows
}

#[tokio::main]
async fn main() -> Result<()> {
    let rows = load_rows();
    println!("loaded {} historical rows from dataset", rows.len());
    let mut bot = BattleBot::connect_with_rows("pocketbrain".to_string(), rows).await?;
    bot.run().await
}
