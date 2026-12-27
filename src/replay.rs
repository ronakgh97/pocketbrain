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

        match event {
            "player" => self.on_player(&parts)?,
            "turn" => self.on_turn(&parts)?,
            "switch" => self.on_switch(&parts, false)?,
            "drag" | "replace" => self.on_switch(&parts, true)?,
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
            // protocol/meta and cosmetic events that don't affect tracked battle state
            "j" | "l" | "t:" | "gametype" | "gen" | "tier" | "rule" | "teamsize" | "start"
            | "upkeep" | "cant" | "-activate" | "-crit" | "-supereffective" | "-resisted"
            | "-singleturn" | "-miss" | "-start" | "-end" => {}
            _ => {
                return Err(anyhow::anyhow!("unhandled battle event: {event}"));
            }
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
            _ => bail!("invalid player side: {side}"),
        }
        Ok(())
    }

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

    fn on_switch(&mut self, parts: &[&str], forced_cmd: bool) -> Result<()> {
        let ident = parts.get(1).copied().context("missing mon identity")?;
        let condition = parts.get(3).copied().context("missing mon condition")?;
        let (side, name) = parse_ident(ident)?;
        let (hp_pct, faint) = parse_condition(condition)?;
        let status = extract_status(condition);

        // forced if: |drag|/|replace|, has [from] (U-turn/Volt Switch/Eject Button),
        // or the currently active mon on that side is fainted (post-faint replacement)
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
            let mon = team.get_mut(idx).context("invalid mon index")?;
            mon.is_active = true;
            mon.hp_pct = hp_pct;
            mon.is_fainted = faint;
            if let Some(s) = status {
                mon.status_effect = Some(s);
            }
        }

        // record as this turn's action if it's a real player choice and nothing recorded yet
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

    fn on_move(&mut self, parts: &[&str]) -> Result<()> {
        let ident = parts.get(1).copied().context("missing mon identity")?;
        let move_name = parts.get(2).copied().context("missing mon move")?;
        if move_name.is_empty() {
            return Ok(());
        }
        let (side, name) = parse_ident(ident)?;

        // a move called by another effect (Sleep Talk, Magic Bounce, etc.) isn't
        // a player choice and isn't part of the moveset. Locked-move continuations
        // (Outrage/Petal Dance) still count as the turn's action.
        if parts
            .iter()
            .any(|p| p.starts_with("[from]") && !p.contains("lockedmove"))
        {
            return Ok(());
        }

        // track move on the mon's known moveset
        {
            let team = if side == 0 {
                &mut self.team1
            } else {
                &mut self.team2
            };
            if !team.iter().any(|p| p.name == name) {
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

    fn on_hp(&mut self, parts: &[&str]) -> Result<()> {
        let ident = parts.get(1).copied().context("missing mon identity")?;
        let condition = parts.get(2).copied().context("missing mon condition")?;
        let (side, name) = parse_ident(ident)?;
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
        if let Some(s) = status {
            mon.status_effect = Some(s);
        }

        for part in parts.iter().skip(3) {
            if let Some(item) = part.strip_prefix("[from] item: ") {
                mon.item = Some(item.to_string());
            } else if let Some(ability) = part.strip_prefix("[from] ability: ") {
                mon.ability = Some(ability.to_string());
            }
        }
        Ok(())
    }

    fn on_status(&mut self, parts: &[&str]) -> Result<()> {
        let ident = parts.get(1).copied().context("missing mon identity")?;
        let code = parts.get(2).copied().context("missing mon status")?;
        let (side, name) = parse_ident(ident)?;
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

    fn on_curestatus(&mut self, cmd: &str, parts: &[&str]) -> Result<()> {
        let ident = parts.get(1).copied().context("missing mon identity")?;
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
            let (side, name) = parse_ident(ident)?;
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

    fn on_boost(&mut self, cmd: &str, parts: &[&str]) -> Result<()> {
        let ident = parts.get(1).copied().context("missing mon identity")?;
        let stat_raw = parts.get(2).copied().context("missing mon stat")?;
        let amount_raw = parts.get(3).copied().context("missing mon stat amount")?;
        let (side, name) = parse_ident(ident)?;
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

    fn on_clear_boost(&mut self, cmd: &str, parts: &[&str]) -> Result<()> {
        if cmd == "-clearallboost" {
            for team in [&mut self.team1, &mut self.team2] {
                for mon in team.iter_mut() {
                    mon.boosted_effects.clear();
                }
            }
            return Ok(());
        }
        let ident = parts.get(1).copied().context("missing mon identity")?;
        let (side, name) = parse_ident(ident)?;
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

    fn on_item(&mut self, parts: &[&str]) -> Result<()> {
        let ident = parts.get(1).copied().context("missing mon identity")?;
        let item = parts.get(2).copied().context("missing mon item")?;
        let (side, name) = parse_ident(ident)?;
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

    fn on_enditem(&mut self, parts: &[&str]) -> Result<()> {
        let ident = parts.get(1).copied().context("missing mon identity")?;
        let (side, name) = parse_ident(ident)?;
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

    fn on_ability(&mut self, parts: &[&str]) -> Result<()> {
        let ident = parts.get(1).copied().context("missing mon identity")?;
        let ability = parts.get(2).copied().context("missing mon ability")?;
        let (side, name) = parse_ident(ident)?;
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

    fn on_weather(&mut self, parts: &[&str]) -> Result<()> {
        let raw = parts.get(1).copied().context("missing weather")?;
        self.weather = if raw.is_empty() || raw.eq_ignore_ascii_case("none") {
            None
        } else {
            Some(raw.to_string())
        };
        Ok(())
    }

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

    fn on_faint(&mut self, parts: &[&str]) -> Result<()> {
        let ident = parts.get(1).copied().context("missing identity")?;
        let (side, name) = parse_ident(ident)?;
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

    fn on_immune(&mut self, parts: &[&str]) -> Result<()> {
        let ident = parts.get(1).copied().context("missing mon identity")?;
        let (side, name) = parse_ident(ident)?;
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

    fn active_is_fainted(&self, side: usize) -> bool {
        let team = if side == 0 { &self.team1 } else { &self.team2 };
        team.iter().any(|p| p.is_active && p.is_fainted)
    }
}

impl Default for BattleReplayParser {
    fn default() -> Self {
        Self::new()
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

fn parse_ident(ident: &str) -> Result<(usize, &str)> {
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

    if first == "0" && second == Some("fnt") {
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
    bail!("unrecognized condition: {s}")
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
fn parse_test() -> Result<()> {
    let mut parser = BattleReplayParser::new();
    let log = include_str!("../dataset/gen5randombattle-2386265811.txt");

    for line in log.lines() {
        assert!(
            parser.parse_line(line).is_ok(),
            "failed to parse line: {line}, \nYOU ARE FUCKED!!!"
        );
    }

    Ok(())
}
