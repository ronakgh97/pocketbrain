pub struct BattleState {
    current_turn: u32,
    left_turns: u32,
    p1_rating: u32,
    p2_rating: u32,
    active_pokemon1: String,
    active_pokemon2: String,
    team1: Vec<PokemonState>,
    team2: Vec<PokemonState>,
    weather: String,
    next_move: String,
    won_tie_lost: u8,
}

pub struct PokemonState {
    name: String,
    hp_pct: u32,
    types: String,
    item: String,
    ability: String,
    moves: Vec<String>,
    status_effect: String,
    boosted_effects: String,
    is_trapped: bool,
    is_fainted: bool,
}
