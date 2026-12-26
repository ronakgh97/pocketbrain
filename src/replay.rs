use crate::state::{BattleStateRecord, PokemonState};
use anyhow::Result;

pub struct BattleReplayParser {
    current_turn: u32,
    total_turns: u32,
    team1: Vec<PokemonState>,
    team2: Vec<PokemonState>,
    weather: Option<String>,
    hazards1: Vec<String>,
    hazards2: Vec<String>,
    p1_rating: u32,
    p2_rating: u32,
    p1_active: Option<String>,
    p2_active: Option<String>,
    records: Vec<BattleStateRecord>,
    current_record: Option<BattleStateRecord>,
}

impl BattleReplayParser {
    pub fn new() -> Self {
        BattleReplayParser {
            current_turn: 0,
            total_turns: 0,
            team1: Vec::new(),
            team2: Vec::new(),
            weather: None,
            hazards1: Vec::new(),
            hazards2: Vec::new(),
            p1_rating: 0,
            p2_rating: 0,
            p1_active: None,
            p2_active: None,
            records: Vec::new(),
            current_record: None,
        }
    }

    pub fn parse_line(&mut self, line: &str) -> Result<()> {
        Ok(())
    }

    pub fn finalize_record(&mut self) -> Result<()> {
        Ok(())
    }
}
