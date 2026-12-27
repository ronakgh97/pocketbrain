use crate::state::{BattleAction, BattleStateQuery, BattleStateRecord, PokemonState};
use anyhow::{Context, Result, bail};

pub struct BattleReplayParser {
    current_turn: u32,
    total_turns: u32,
    team1: Vec<PokemonState>,
    team2: Vec<PokemonState>,
    weather: Option<String>,
    hazards1: Vec<String>,
    hazards2: Vec<String>,
    p1_name: String,
    p2_name: String,
    p1_rating: u32,
    p2_rating: u32,
    p1_outcome: i8,
    p2_outcome: i8,
    records: Vec<BattleStateRecord>,
    pending: Option<BattleStateRecord>,
}

impl Default for BattleReplayParser {
    fn default() -> Self {
        Self::new()
    }
}

impl BattleReplayParser {
    pub fn new() -> Self {
        Self {
            current_turn: 0,
            total_turns: 0,
            team1: Vec::with_capacity(6),
            team2: Vec::with_capacity(6),
            weather: None,
            hazards1: Vec::with_capacity(2),
            hazards2: Vec::with_capacity(2),
            p1_name: String::new(),
            p2_name: String::new(),
            p1_rating: 0,
            p2_rating: 0,
            p1_outcome: 0,
            p2_outcome: 0,
            records: Vec::with_capacity(32),
            pending: None,
        }
    }
    pub fn reset(&mut self) {
        let cap = self.records.capacity();
        *self = Self::new();
        self.records.reserve(cap);
    }
    pub fn parse_line(&mut self, line: &str) -> Result<()> {
        let line = line.strip_prefix('|').unwrap_or(line);
        let parts: Vec<&str> = line.split('|').collect();
        let event = match parts.first().copied() {
            Some(c) if !c.is_empty() => c,
            _ => return Ok(()),
        };

        // empty ident lines carry nothing attributable, on_item handles its own case
        if parts.get(1).is_some_and(|s| s.is_empty()) && event != "-item" {
            return Ok(());
        }

        match event {
            "player" => self.on_player(&parts)?,
            "turn" => self.on_turn(&parts)?,
            "switch" => self.on_switch(&parts, false)?,
            "drag" => self.on_switch(&parts, true)?,
            "replace" => self.on_replace(&parts)?,
            "move" => self.on_move(&parts)?,
            "-damage" | "-heal" | "-sethp" => self.on_hp(&parts)?,
            "-status" => self.on_status(&parts)?,
            "-curestatus" | "-cureteam" => self.on_curestatus(event, &parts)?,
            "-boost" | "-unboost" | "-setboost" => self.on_boost(event, &parts)?,
            "-clearboost" | "-clearallboost" | "-clearpositiveboost" | "-clearnegativeboost" => {
                self.on_clear_boost(event, &parts)?
            }
            "-item" => self.on_item(&parts)?,
            "-enditem" => self.on_enditem(&parts)?,
            "-ability" => self.on_ability(&parts)?,
            "-weather" => self.on_weather(&parts)?,
            "-sidestart" | "-sideend" => self.on_side(event, &parts)?,
            "faint" => self.on_faint(&parts)?,
            "win" | "tie" => self.on_end(event, &parts)?,
            "-immune" => self.on_immune(&parts)?,
            "-end" => self.on_effect_end(&parts)?,
            "cant" => self.on_cant(&parts)?,
            // cosmetic and meta events, nothing tracked here
            "j" | "l" | "t:" | "gametype" | "gen" | "tier" | "rule" | "teamsize" | "start"
            | "upkeep" | "poke" | "rated" | "badge" | "c" | "n" | "raw" | "showteam"
            | "clearpoke" | "teampreview" | "error" | "hidelines" | "inactive" | "inactiveoff"
            | "html" | "uhtml" | "detailschange" | "-activate" | "-crit" | "-supereffective"
            | "-resisted" | "-singlemove" | "-singleturn" | "-miss" | "-hitcount" | "-start"
            | "-message" | "-hint" | "-fail" | "-prepare" | "-anim" | "-fieldstart"
            | "-fieldend" | "-formechange" | "-transform" | "-mustrecharge" => {}
            // unknown events must never abort the battle
            _ => {}
        }
        Ok(())
    }
    pub fn finalize(mut self) -> Result<Vec<BattleStateRecord>> {
        if let Some(rec) = self.pending.take() {
            self.records.push(rec);
        }
        for rec in &mut self.records {
            rec.remaining_turns = self.total_turns.saturating_sub(rec.state.current_turn);
            rec.p1_battle_outcome = self.p1_outcome;
            rec.p2_battle_outcome = self.p2_outcome;
        }
        Ok(self.records)
    }

    // event handlers

    #[inline]
    fn on_player(&mut self, parts: &[&str]) -> Result<()> {
        let side = parse_side(parts.get(1).copied().context("missing player slot")?)?;
        let Some(name) = parts
            .get(2)
            .map(|s| s.trim_start_matches('☆'))
            .filter(|s| !s.is_empty())
        else {
            return Ok(());
        };
        let rating = parts
            .get(4)
            .and_then(|s| s.parse::<u32>().ok())
            .unwrap_or(0); // means unrated
        match side {
            0 => {
                self.p1_name = name.to_string();
                self.p1_rating = rating;
            }
            1 => {
                self.p2_name = name.to_string();
                self.p2_rating = rating;
            }
            _ => bail!("invalid player side: {side}, must be singles battle"),
        }
        Ok(())
    }

    #[inline]
    fn on_turn(&mut self, parts: &[&str]) -> Result<()> {
        if let Some(rec) = self.pending.take() {
            self.records.push(rec);
        }
        let turn: u32 = parts
            .get(1)
            .context("missing turn number")?
            .parse()
            .context("invalid turn number")?;
        self.current_turn = turn;
        self.total_turns = turn;
        self.pending = Some(BattleStateRecord {
            remaining_turns: 0,
            state: BattleStateQuery {
                current_turn: turn,
                team1: self.team1.clone(),
                team2: self.team2.clone(),
                weather: self.weather.clone(),
                hazards1: self.hazards1.clone(),
                hazards2: self.hazards2.clone(),
            },
            p1_rating: self.p1_rating,
            p2_rating: self.p2_rating,
            p1_next_action: None,
            p2_next_action: None,
            p1_battle_outcome: 0,
            p2_battle_outcome: 0,
        });
        Ok(())
    }

    #[inline]
    fn on_switch(&mut self, parts: &[&str], forced_cmd: bool) -> Result<()> {
        let ident = parts.get(1).copied().context("missing pokemon identity")?;
        let condition = parts.get(3).copied().context("missing pokemon condition")?;
        let (side, name) = parse_identity(ident)?;
        let (hp_pct, faint) = parse_condition(condition)?;
        let status = extract_status(condition);

        // forced if dragged in, called by an effect, or replacing a fainted mon
        let is_forced = forced_cmd
            || parts.iter().any(|p| p.starts_with("[from]"))
            || self.active_is_fainted(side);

        // update team state
        {
            let team = if side == 0 {
                &mut self.team1
            } else {
                &mut self.team2
            };
            for mon in team.iter_mut() {
                mon.is_active = false;
                mon.is_trapped = false;
                // boosts reset when a mon leaves the field, no Baton Pass in this format
                mon.boosted_effects.clear();
            }
            let idx = match team.iter().position(|p| p.name == name) {
                Some(i) => i,
                None => {
                    team.push(PokemonState {
                        name: name.to_string(),
                        hp_pct: 100,
                        item: None,
                        ability: None,
                        moves: Vec::new(),
                        status_effect: None,
                        boosted_effects: Vec::new(),
                        is_active: false,
                        is_trapped: false,
                        is_fainted: false,
                    });
                    team.len() - 1
                }
            };
            let mon = team.get_mut(idx).context("invalid pokemon index")?;
            mon.is_active = true;
            mon.hp_pct = hp_pct;
            mon.is_fainted = faint;
            // switch in resets status to whatever the condition shows
            mon.status_effect = status;
        }

        // record as the turn action only for a real player choice
        if !is_forced && let Some(rec) = self.pending.as_mut() {
            let slot = if side == 0 {
                &mut rec.p1_next_action
            } else {
                &mut rec.p2_next_action
            };
            if slot.is_none() {
                *slot = Some(BattleAction::Switch(name.to_string()));
            }
        }
        Ok(())
    }

    #[inline]
    fn on_replace(&mut self, parts: &[&str]) -> Result<()> {
        // illusion ended, the previous identity at this slot was fake
        let ident = parts.get(1).copied().context("missing pokemon identity")?;
        let details = parts.get(2).copied().context("missing pokemon details")?;
        let species = details.split(',').next().unwrap_or(details).trim();
        let (side, _old_name) = parse_identity(ident)?;
        let team = if side == 0 {
            &mut self.team1
        } else {
            &mut self.team2
        };
        // the slot ident stays stable through the battle
        for mon in team.iter_mut() {
            mon.is_active = false;
        }
        let idx = match team.iter().position(|p| p.name == species) {
            Some(i) => i,
            None => {
                team.push(PokemonState {
                    name: species.to_string(),
                    hp_pct: 100,
                    item: None,
                    ability: None,
                    moves: Vec::new(),
                    status_effect: None,
                    boosted_effects: Vec::new(),
                    is_active: false,
                    is_trapped: false,
                    is_fainted: false,
                });
                team.len() - 1
            }
        };
        let mon = team.get_mut(idx).context("invalid pokemon index")?;
        mon.is_active = true;
        if let Some(condition) = parts.get(3) {
            let (hp_pct, faint) = parse_condition(condition)?;
            mon.hp_pct = hp_pct;
            mon.is_fainted = faint;
            if let Some(s) = extract_status(condition) {
                mon.status_effect = Some(s);
            }
        }
        Ok(())
    }

    #[inline]
    fn on_effect_end(&mut self, parts: &[&str]) -> Result<()> {
        // a trap like Magma Storm ends when its effect ends
        let Some(ident) = parts.get(1).copied() else {
            return Ok(());
        };
        if parts.iter().any(|p| p.contains("partiallytrapped")) {
            let (side, name) = parse_identity(ident)?;
            let team = if side == 0 {
                &mut self.team1
            } else {
                &mut self.team2
            };
            if let Some(mon) = team.iter_mut().find(|p| p.name == name) {
                mon.is_trapped = false;
            }
        }
        Ok(())
    }

    #[inline]
    fn on_cant(&mut self, parts: &[&str]) -> Result<()> {
        // the blocked move is only sometimes given, when it is it was the player choice
        let ident = parts.get(1).copied().context("missing pokemon identity")?;
        let (side, name) = parse_identity(ident)?;
        let Some(move_name) = parts.get(3).copied().filter(|m| !m.is_empty()) else {
            return Ok(()); // reason-only: the choice is unknowable from the log
        };
        // some reasons carry a move prefix
        let move_name = move_name.strip_prefix("move: ").unwrap_or(move_name);
        let team = if side == 0 {
            &mut self.team1
        } else {
            &mut self.team2
        };
        if let Some(mon) = team.iter_mut().find(|p| p.name == name) {
            if mon.moves.len() < 4 && !mon.moves.iter().any(|m| m == move_name) {
                mon.moves.push(move_name.to_string());
            }
        }
        if let Some(rec) = self.pending.as_mut() {
            let slot = if side == 0 {
                &mut rec.p1_next_action
            } else {
                &mut rec.p2_next_action
            };
            if slot.is_none() {
                *slot = Some(BattleAction::Move(move_name.to_string()));
            }
        }
        Ok(())
    }

    #[inline]
    fn on_move(&mut self, parts: &[&str]) -> Result<()> {
        let ident = parts.get(1).copied().context("missing pokemon identity")?;
        let move_name = parts.get(2).copied().context("missing pokemon move")?;
        if move_name.is_empty() {
            return Ok(());
        }
        let (side, name) = parse_identity(ident)?;

        // called moves like Sleep Talk are not player choices, except locked moves
        // and Pursuit which are
        if parts
            .iter()
            .any(|p| p.starts_with("[from]") && !p.contains("lockedmove") && !p.contains("Pursuit"))
        {
            return Ok(());
        }

        // track the move on the mon moveset
        {
            let team = if side == 0 {
                &mut self.team1
            } else {
                &mut self.team2
            };
            if !team.iter().any(|p| p.name == name) {
                // a move only comes from the active slot so keep exactly one active
                for m in team.iter_mut() {
                    m.is_active = false;
                }
                team.push(PokemonState {
                    name: name.to_string(),
                    hp_pct: 100,
                    item: None,
                    ability: None,
                    moves: Vec::new(),
                    status_effect: None,
                    boosted_effects: Vec::new(),
                    is_active: true,
                    is_trapped: false,
                    is_fainted: false,
                });
            }
            let mon = team
                .iter_mut()
                .find(|p| p.name == name)
                .context("mon not found")?;
            if mon.moves.len() < 4 && !mon.moves.iter().any(|m| m == move_name) {
                mon.moves.push(move_name.to_string());
            }
        }

        if let Some(rec) = self.pending.as_mut() {
            let slot = if side == 0 {
                &mut rec.p1_next_action
            } else {
                &mut rec.p2_next_action
            };
            if slot.is_none() {
                *slot = Some(BattleAction::Move(move_name.to_string()));
            }
        }
        Ok(())
    }

    #[inline]
    fn on_hp(&mut self, parts: &[&str]) -> Result<()> {
        let ident = parts.get(1).copied().context("missing pokemon identity")?;
        let condition = parts.get(2).copied().context("missing pokemon condition")?;
        let (side, name) = parse_identity(ident)?;
        let (hp_pct, faint) = parse_condition(condition)?;
        let status = extract_status(condition);

        let team = if side == 0 {
            &mut self.team1
        } else {
            &mut self.team2
        };
        let mon = team
            .iter_mut()
            .find(|p| p.name == name)
            .with_context(|| format!("unknown mon: {name}"))?;
        mon.hp_pct = hp_pct;
        if faint {
            mon.is_fainted = true;
        }
        // the condition always restates a status so a missing suffix means none
        mon.status_effect = status;
        if mon.is_fainted {
            mon.is_trapped = false;
        }

        for part in parts.iter().skip(3) {
            if let Some(item) = part.strip_prefix("[from] item: ") {
                mon.item = Some(item.to_string());
            } else if let Some(ability) = part.strip_prefix("[from] ability: ") {
                mon.ability = Some(ability.to_string());
            }
        }
        // trapping moves mark their victim on damage lines
        if parts.iter().any(|p| p.contains("partiallytrapped")) {
            mon.is_trapped = true;
        }
        Ok(())
    }

    #[inline]
    fn on_status(&mut self, parts: &[&str]) -> Result<()> {
        let ident = parts.get(1).copied().context("missing pokemon identity")?;
        let code = parts.get(2).copied().context("missing pokemon status")?;
        let (side, name) = parse_identity(ident)?;
        let status = normalize_status(code);
        let team = if side == 0 {
            &mut self.team1
        } else {
            &mut self.team2
        };
        if let Some(mon) = team.iter_mut().find(|p| p.name == name) {
            mon.status_effect = Some(status);
        }
        Ok(())
    }

    #[inline]
    fn on_curestatus(&mut self, cmd: &str, parts: &[&str]) -> Result<()> {
        let ident = parts.get(1).copied().context("missing pokemon identity")?;
        if cmd == "-cureteam" {
            let side = parse_side(ident)?;
            let team = if side == 0 {
                &mut self.team1
            } else {
                &mut self.team2
            };
            for mon in team.iter_mut() {
                mon.status_effect = None;
            }
        } else {
            let (side, name) = parse_identity(ident)?;
            let team = if side == 0 {
                &mut self.team1
            } else {
                &mut self.team2
            };
            if let Some(mon) = team.iter_mut().find(|p| p.name == name) {
                mon.status_effect = None;
            }
        }
        Ok(())
    }

    #[inline]
    fn on_boost(&mut self, cmd: &str, parts: &[&str]) -> Result<()> {
        let ident = parts.get(1).copied().context("missing pokemon identity")?;
        let stat_raw = parts.get(2).copied().context("missing pokemon stat")?;
        let amount_raw = parts
            .get(3)
            .copied()
            .context("missing pokemon stat amount")?;
        let (side, name) = parse_identity(ident)?;
        let stat = normalize_boosts(stat_raw);
        let amount: i8 = amount_raw.parse().context("invalid boost amount")?;

        let team = if side == 0 {
            &mut self.team1
        } else {
            &mut self.team2
        };
        if let Some(mon) = team.iter_mut().find(|p| p.name == name) {
            match cmd {
                "-setboost" => {
                    mon.boosted_effects.retain(|(s, _)| *s != stat);
                    if amount != 0 {
                        mon.boosted_effects.push((stat, amount.clamp(-6, 6)));
                    }
                }
                "-boost" | "-unboost" => {
                    let delta = if cmd == "-boost" { amount } else { -amount };
                    match mon.boosted_effects.iter_mut().find(|(s, _)| *s == stat) {
                        Some((_, v)) => *v = (*v + delta).clamp(-6, 6),
                        None => {
                            let v = delta.clamp(-6, 6);
                            if v != 0 {
                                mon.boosted_effects.push((stat, v));
                            }
                        }
                    }
                    mon.boosted_effects.retain(|(_, v)| *v != 0);
                }
                _ => {}
            }
        }
        Ok(())
    }

    #[inline]
    fn on_clear_boost(&mut self, cmd: &str, parts: &[&str]) -> Result<()> {
        if cmd == "-clearallboost" {
            for team in [&mut self.team1, &mut self.team2] {
                for mon in team.iter_mut() {
                    mon.boosted_effects.clear();
                }
            }
            return Ok(());
        }
        let ident = parts.get(1).copied().context("missing pokemon identity")?;
        let (side, name) = parse_identity(ident)?;
        let team = if side == 0 {
            &mut self.team1
        } else {
            &mut self.team2
        };
        if let Some(mon) = team.iter_mut().find(|p| p.name == name) {
            match cmd {
                "-clearboost" => mon.boosted_effects.clear(),
                "-clearpositiveboost" => mon.boosted_effects.retain(|(_, v)| *v < 0),
                "-clearnegativeboost" => mon.boosted_effects.retain(|(_, v)| *v > 0),
                _ => {}
            }
        }
        Ok(())
    }

    #[inline]
    fn on_item(&mut self, parts: &[&str]) -> Result<()> {
        let item = parts.get(2).copied().context("missing pokemon item")?;
        // Frisk reveals have an empty ident, the holder is in the [of] tag
        let ident = match parts.get(1).filter(|s| !s.is_empty()) {
            Some(i) => *i,
            None => match parts.iter().find(|p| p.starts_with("[of] ")) {
                Some(of) => of.trim_start_matches("[of] "),
                None => return Ok(()), // nothing attributable
            },
        };
        let (side, name) = parse_identity(ident)?;
        let team = if side == 0 {
            &mut self.team1
        } else {
            &mut self.team2
        };
        if let Some(mon) = team.iter_mut().find(|p| p.name == name) {
            mon.item = Some(item.to_string());
        }
        Ok(())
    }

    #[inline]
    fn on_enditem(&mut self, parts: &[&str]) -> Result<()> {
        let ident = parts.get(1).copied().context("missing pokemon identity")?;
        let (side, name) = parse_identity(ident)?;
        let team = if side == 0 {
            &mut self.team1
        } else {
            &mut self.team2
        };
        if let Some(mon) = team.iter_mut().find(|p| p.name == name) {
            mon.item = None;
        }
        Ok(())
    }

    #[inline]
    fn on_ability(&mut self, parts: &[&str]) -> Result<()> {
        let ident = parts.get(1).copied().context("missing pokemon identity")?;
        let ability = parts.get(2).copied().context("missing pokemon ability")?;
        let (side, name) = parse_identity(ident)?;
        let team = if side == 0 {
            &mut self.team1
        } else {
            &mut self.team2
        };
        if let Some(mon) = team.iter_mut().find(|p| p.name == name) {
            mon.ability = Some(ability.to_string());
        }
        Ok(())
    }

    #[inline]
    fn on_weather(&mut self, parts: &[&str]) -> Result<()> {
        let raw = parts.get(1).copied().context("missing weather")?;
        self.weather = if raw.is_empty() || raw.eq_ignore_ascii_case("none") {
            None
        } else {
            Some(normalize_weather(raw))
        };
        Ok(())
    }

    #[inline]
    fn on_side(&mut self, cmd: &str, parts: &[&str]) -> Result<()> {
        let side_ident = parts.get(1).copied().context("missing side identity")?;
        let side = parse_side(side_ident)?;
        let raw_name = parts.get(2).copied().context("missing side action")?;
        let name = raw_name.strip_prefix("move: ").unwrap_or(raw_name);
        let hazards = if side == 0 {
            &mut self.hazards1
        } else {
            &mut self.hazards2
        };
        match cmd {
            "-sidestart" => hazards.push(name.to_string()),
            "-sideend" => {
                if let Some(pos) = hazards.iter().position(|h| h == name) {
                    hazards.remove(pos);
                }
            }
            _ => {}
        }
        Ok(())
    }

    #[inline]
    fn on_faint(&mut self, parts: &[&str]) -> Result<()> {
        let ident = parts.get(1).copied().context("missing pokemon identity")?;
        let (side, name) = parse_identity(ident)?;
        let team = if side == 0 {
            &mut self.team1
        } else {
            &mut self.team2
        };
        if let Some(mon) = team.iter_mut().find(|p| p.name == name) {
            mon.is_fainted = true;
            mon.hp_pct = 0;
            mon.status_effect = None;
            mon.boosted_effects.clear();
        }
        Ok(())
    }

    #[inline]
    fn on_end(&mut self, cmd: &str, parts: &[&str]) -> Result<()> {
        if cmd == "tie" {
            self.p1_outcome = 0;
            self.p2_outcome = 0;
            return Ok(());
        }
        let winner = parts.get(1).copied().context("missing winner")?;
        let w = winner.trim_start_matches('☆');
        let p1 = self.p1_name.trim_start_matches('☆');
        let p2 = self.p2_name.trim_start_matches('☆');
        if w == p1 {
            self.p1_outcome = 1;
            self.p2_outcome = -1;
        } else if w == p2 {
            self.p1_outcome = -1;
            self.p2_outcome = 1;
        } else {
            bail!("unknown winner: {winner}");
        }
        Ok(())
    }

    #[inline]
    fn on_immune(&mut self, parts: &[&str]) -> Result<()> {
        let ident = parts.get(1).copied().context("missing pokemon identity")?;
        let (side, name) = parse_identity(ident)?;
        let team = if side == 0 {
            &mut self.team1
        } else {
            &mut self.team2
        };
        if let Some(mon) = team.iter_mut().find(|p| p.name == name) {
            for part in parts.iter().skip(2) {
                if let Some(ability) = part.strip_prefix("[from] ability: ") {
                    mon.ability = Some(ability.to_string());
                }
            }
        }
        Ok(())
    }

    #[inline]
    fn active_is_fainted(&self, side: usize) -> bool {
        let team = if side == 0 { &self.team1 } else { &self.team2 };
        team.iter().any(|p| p.is_active && p.is_fainted)
    }
}

// helpers

fn parse_side(ident: &str) -> Result<usize> {
    if ident.starts_with("p1") {
        Ok(0)
    } else if ident.starts_with("p2") {
        Ok(1)
    } else {
        bail!("invalid side: {ident}")
    }
}

fn parse_identity(ident: &str) -> Result<(usize, &str)> {
    let (slot, name) = ident
        .split_once(": ")
        .with_context(|| format!("bad identity: {ident}"))?;
    let side = if slot.starts_with("p1") {
        0
    } else if slot.starts_with("p2") {
        1
    } else {
        bail!("bad slot: {ident}")
    };
    Ok((side, name))
}

fn parse_condition(s: &str) -> Result<(u32, bool)> {
    let mut w = s.split_whitespace();
    let first = w.next().context("empty condition")?;
    let second = w.next();

    if first == "0" {
        // a bare 0 also means fainted, the fnt marker may be absent
        return Ok((0, true));
    }
    if let Some((cur, max)) = first.split_once('/') {
        let cur: u32 = cur.parse().context("bad current HP")?;
        let max: u32 = max.parse().context("bad max HP")?;
        if max == 0 {
            return Ok((0, cur == 0));
        }
        let pct = (cur * 100) / max;
        let faint = cur == 0 || second == Some("fnt");
        return Ok((pct, faint));
    }
    let pct: u32 = first.parse().context("bad HP condition")?;
    Ok((pct.min(100), second == Some("fnt")))
}

fn extract_status(s: &str) -> Option<String> {
    let mut w = s.split_whitespace();
    w.next()?;
    let st = w.next()?;
    if st == "fnt" {
        return None;
    }
    Some(normalize_status(st))
}

fn normalize_status(code: &str) -> String {
    match code {
        "par" => "Paralyzed".to_string(),
        "brn" => "Burned".to_string(),
        "frz" => "Frozen".to_string(),
        "slp" => "Asleep".to_string(),
        "psn" => "Poisoned".to_string(),
        "tox" => "Badly Poisoned".to_string(),
        other => other.to_string(),
        // TODO; handle non-volatile status effects like confusion, taunt, etc.
    }
}

fn normalize_weather(raw: &str) -> String {
    match raw.replace(' ', "").as_str() {
        "RainDance" => "Rain Dance".to_string(),
        "SunnyDay" => "Sunny Day".to_string(),
        "Sandstorm" => "Sandstorm".to_string(),
        "Hail" => "Hail".to_string(),
        "DesolateLand" => "Desolate Land".to_string(),
        "PrimordialSea" => "Primordial Sea".to_string(),
        "DeltaStream" => "Delta Stream".to_string(),
        _ => raw.to_string(),
    }
}

fn normalize_boosts(code: &str) -> String {
    match code {
        "atk" => "Attack".to_string(),
        "def" => "Defense".to_string(),
        "spa" => "Special Attack".to_string(),
        "spd" => "Special Defense".to_string(),
        "spe" => "Speed".to_string(),
        "accuracy" => "Accuracy".to_string(),
        "evasion" => "Evasion".to_string(),
        other => other.to_string(),
    }
}

#[test]
fn dataset_audit() -> Result<()> {
    // regression check that every dataset file parses and every record holds its invariants
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/dataset");
    let mut files: Vec<std::path::PathBuf> = std::fs::read_dir(dir)?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "txt"))
        .collect();
    files.sort();
    assert!(!files.is_empty(), "no dataset files found");

    let mut parse_failures: Vec<String> = Vec::new();
    let mut violations: Vec<String> = Vec::new();
    let mut total_records = 0usize;
    let mut no_action_timer_loss = 0usize; // lost on clock
    let mut no_action_last_turn = 0usize; // forfeit or battle end
    let mut no_action_mid_battle = 0usize; // both mons were blocked, choice is unknowable

    for path in &files {
        let text = std::fs::read_to_string(path)?;
        let timer_loss = text.contains("lost due to inactivity");
        let mut parser = BattleReplayParser::new();
        let mut err = None;
        for line in text.lines() {
            if let Err(e) = parser.parse_line(line) {
                err = Some(format!("{}: {e}", path.display()));
                break;
            }
        }
        if let Some(e) = err {
            parse_failures.push(e);
            continue;
        }
        let records = parser.finalize()?;
        let last = records.len().saturating_sub(1);
        total_records += records.len();
        for (i, rec) in records.iter().enumerate() {
            let loc = format!("{} turn {}", path.display(), rec.state.current_turn);
            if rec.state.current_turn == 0 {
                violations.push(format!("{loc}: turn 0"));
            }
            for mon in rec.state.team1.iter().chain(rec.state.team2.iter()) {
                if mon.hp_pct > 100 {
                    violations.push(format!("{loc}: {} hp_pct {}", mon.name, mon.hp_pct));
                }
                if mon.is_fainted && mon.hp_pct > 0 {
                    violations.push(format!(
                        "{loc}: {} fainted with hp {}",
                        mon.name, mon.hp_pct
                    ));
                }
                if mon.moves.len() > 4 {
                    violations.push(format!("{loc}: {} has {} moves", mon.name, mon.moves.len()));
                }
                for (stat, v) in &mon.boosted_effects {
                    if !(-6..=6).contains(v) {
                        violations.push(format!("{loc}: {} boost {stat} {v}", mon.name));
                    }
                }
            }
            let actives = |team: &Vec<PokemonState>| team.iter().filter(|m| m.is_active).count();
            if actives(&rec.state.team1) > 1 {
                violations.push(format!(
                    "{loc}: team1 has {} actives",
                    actives(&rec.state.team1)
                ));
            }
            if actives(&rec.state.team2) > 1 {
                violations.push(format!(
                    "{loc}: team2 has {} actives",
                    actives(&rec.state.team2)
                ));
            }
            if rec.p1_next_action.is_none() && rec.p2_next_action.is_none() {
                if timer_loss {
                    no_action_timer_loss += 1;
                } else if i == last {
                    no_action_last_turn += 1;
                } else {
                    no_action_mid_battle += 1;
                }
            }
        }
    }

    assert!(
        parse_failures.is_empty(),
        "{} files failed to parse, first: {}",
        parse_failures.len(),
        parse_failures.first().map(String::as_str).unwrap_or("n/a")
    );
    assert!(
        violations.is_empty(),
        "{} invariant violations, first: {}",
        violations.len(),
        violations.first().map(String::as_str).unwrap_or("n/a")
    );
    println!(
        "files={} records={} no_action: timer_loss={} last_turn={} mid_battle={}",
        files.len(),
        total_records,
        no_action_timer_loss,
        no_action_last_turn,
        no_action_mid_battle
    );
    Ok(())
}
