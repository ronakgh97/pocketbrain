pub struct BattleStateQuery {
    pub current_turn: u32, // just for label, or idk where to put it
    pub p1_rating: u32,    // to determine stronger players
    pub p2_rating: u32,
    pub team1: Vec<PokemonState>, // may not be full team, only revealed mons
    pub team2: Vec<PokemonState>,
    pub weather: String,       // sunny day, rain, sandstorm, hail, or ""
    pub hazards1: Vec<String>, // spikes, stealth rock, toxic spikes, sticky web, or ""
    pub hazards2: Vec<String>,
}

pub struct BattleStateRecord {
    pub remaining_turns: u32,    // to determine better states
    pub state: BattleStateQuery, // from live battle
    pub next_move: BattleAction, // the action that will be taken next (i.e. the best possible move/switch)
    pub win_tie_lose: u8,        // 1 if won, 0 if tied, -1 if lost
}

pub enum BattleAction {
    Move(String),   // e.g. "Thunderbolt"
    Switch(String), // e.g. "Garchomp"
}

pub struct PokemonState {
    pub name: String,
    pub hp_pct: u32,
    pub types: String,      // single or double type, e.g. "Water" or "Water/Ground"
    pub item: String,       // e.g. "Leftovers", "Choice Scarf", or "" (not revealed)
    pub ability: String,    // e.g. "Levitate", "Intimidate", or "" (not revealed)
    pub moves: [String; 4], // e.g. ["Thunderbolt", "Volt Switch", "Hidden Power Ice", "Protect"] or ["", "", "", ""] (not revealed)
    pub status_effect: String, // e.g. "paralyzed", "burned", "frozen", "asleep", or "" (status effects are singles)
    pub boosted_effects: [f32; 4], // e.g. "attack", "defense", "special attack", "special defense", "speed", or ""
    pub is_active: bool,
    pub is_trapped: bool,
    pub is_fainted: bool,
}
