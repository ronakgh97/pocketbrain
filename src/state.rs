use bitcode::{Decode, Encode};

// queryable state from live battle
#[derive(Clone, Debug, Default, PartialEq, Decode, Encode)]
pub struct BattleStateQuery {
    pub current_turn: u32,        // just for label, or idk where to put it
    pub team1: Vec<PokemonState>, // may not be full team, only revealed mons
    pub team2: Vec<PokemonState>,
    pub weather: Option<String>, // sunny day, rain, sandstorm, hail, etc
    pub field: Option<String>,   // trick room, gravity, magic room, wonder room, etc
    pub hazards1: Vec<String>,   // spikes, stealth rock, toxic spikes, sticky web, etc
    pub hazards2: Vec<String>,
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

#[derive(Clone, Debug, PartialEq, Decode, Encode)]
pub enum BattleAction {
    Move(String),   // e.g. "used Thunderbolt"
    Switch(String), // e.g. "to Garchomp"
}

#[derive(Clone, Debug, Default, PartialEq, Decode, Encode)]
pub struct PokemonState {
    pub name: String,
    pub hp_pct: u32,
    pub level: u32,              // e.g. 82; L## omitted in DETAILS means level 100
    pub item: Option<String>, // e.g. "Leftovers", "Choice Scarf" or None for not revealed or no item
    pub ability: Option<String>, // e.g. "Levitate", "Intimidate" or None for not revealed
    pub moves: Vec<String>, // e.g. "Thunderbolt", "Earthquake", "Ice Beam", "Protect", (4 at most, or less if not revealed)
    pub status_effect: Option<String>, // e.g. "paralyzed", "burned", "frozen", "asleep" or None (status effects are singles)
    pub volatile_effects: Vec<String>, // e.g. "Substitute", "Leech Seed", "Taunt", "confusion", "Encore", "Protect", "mustrecharge", "prepare: Solar Beam"
    pub boosted_effects: Vec<(String, i8)>, // e.g. "attack +4", "defense -2", "special attack +3", "special defense -1", "speed +2" or empty
    pub is_active: bool,
    pub is_trapped: bool,
    pub is_fainted: bool,
}
