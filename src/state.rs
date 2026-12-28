use bitcode::{Decode, Encode};
use std::fmt::Display;

// queryable state from live battle
#[derive(Clone, Debug, Default, PartialEq, Decode, Encode)]
pub struct BattleStateQuery {
    pub current_turn: u32,        // just for label, or idk where to put it
    pub team1: Vec<PokemonState>, // may not be full team, only revealed mons
    pub team2: Vec<PokemonState>,
    pub weather: Option<String>, // sunny day, rain, sandstorm, hail, etc
    pub hazards1: Vec<String>,   // spikes, stealth rock, toxic spikes, sticky web, etc
    pub hazards2: Vec<String>,
}

impl Display for BattleStateQuery {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut s = format!("Turn {}:\n", self.current_turn);
        for (i, p) in self.team1.iter().enumerate() {
            s.push_str(&format!(
                "P1 Mon {}: {} (HP: {}%, Item: {:?}, Ability: {:?}, Moves: {:?}, Status: {:?}, Boosts: {:?}, Active: {}, Trapped: {}, Fainted: {})\n",
                i + 1,
                p.name,
                p.hp_pct,
                p.item,
                p.ability,
                p.moves,
                p.status_effect,
                p.boosted_effects,
                p.is_active,
                p.is_trapped,
                p.is_fainted
            ));
        }
        for (i, p) in self.team2.iter().enumerate() {
            s.push_str(&format!(
                "P2 Mon {}: {} (HP: {}%, Item: {:?}, Ability: {:?}, Moves: {:?}, Status: {:?}, Boosts: {:?}, Active: {}, Trapped: {}, Fainted: {})\n",
                i + 1,
                p.name,
                p.hp_pct,
                p.item,
                p.ability,
                p.moves,
                p.status_effect,
                p.boosted_effects,
                p.is_active,
                p.is_trapped,
                p.is_fainted
            ));
        }
        if let Some(weather) = &self.weather {
            s.push_str(&format!("Weather: {}\n", weather));
        }
        if !self.hazards1.is_empty() {
            s.push_str(&format!("P1 Hazards: {:?}\n", self.hazards1));
        }
        if !self.hazards2.is_empty() {
            s.push_str(&format!("P2 Hazards: {:?}\n", self.hazards2));
        }
        write!(f, "{}", s)
    }
}

// embeddable record state for vector index
#[derive(Clone, Debug, Default, PartialEq, Decode, Encode)]
pub struct BattleStateRecord {
    pub remaining_turns: u32,    // to determine better states
    pub state: BattleStateQuery, // from live battle
    pub p1_rating: u32,          // to determine stronger players
    pub p2_rating: u32,
    pub p1_next_action: Option<BattleAction>, // the action that will be taken next // (i.e. the best possible move/switch)
    pub p2_next_action: Option<BattleAction>,
    pub p1_battle_outcome: i8, // -1 = loss, 0 = draw, 1 = win
    pub p2_battle_outcome: i8,
}

impl Display for BattleStateRecord {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut s = format!(
            "Remaining Turns: {}, P1 Rating: {}, P2 Rating: {}, P1 Outcome: {}, P2 Outcome: {}\n",
            self.remaining_turns,
            self.p1_rating,
            self.p2_rating,
            self.p1_battle_outcome,
            self.p2_battle_outcome
        );
        s.push_str(&self.state.to_string());
        if let Some(action) = &self.p1_next_action {
            s.push_str(&format!("P1 Next Action: {:?}\n", action));
        }
        if let Some(action) = &self.p2_next_action {
            s.push_str(&format!("P2 Next Action: {:?}\n", action));
        }
        write!(f, "{}", s)
    }
}

#[derive(Clone, Debug, PartialEq, Decode, Encode)]
pub enum BattleAction {
    Move(String),   // e.g. "used Thunderbolt"
    Switch(String), // e.g. "to Garchomp"
}

#[derive(Clone, Debug, Default, PartialEq, Decode, Encode)]
pub struct PokemonState {
    pub name: String,
    pub hp_pct: u32,
    // pub types: String, // single or double type, e.g. "Water" or "Water/Ground"
    pub item: Option<String>, // e.g. "Leftovers", "Choice Scarf" or None for not revealed or no item
    pub ability: Option<String>, // e.g. "Levitate", "Intimidate" or None for not revealed
    pub moves: Vec<String>, // e.g. "Thunderbolt", "Earthquake", "Ice Beam", "Protect", (4 at most, or less if not revealed)
    pub status_effect: Option<String>, // e.g. "paralyzed", "burned", "frozen", "asleep" or None (status effects are singles)
    pub boosted_effects: Vec<(String, i8)>, // e.g. "attack +4", "defense -2", "special attack +3", "special defense -1", "speed +2" or empty
    pub is_active: bool,
    pub is_trapped: bool,
    pub is_fainted: bool,
}
