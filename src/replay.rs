use crate::state::{BattleAction, BattleStateQuery, BattleStateRecord, PokemonState};
use anyhow::{Context, Result, bail};

pub struct BattleReplayParser {
    current_turn: u32,
    total_turns: u32,
    team1: Vec<PokemonState>,
    team2: Vec<PokemonState>,
    // active slot p1a / p2a → index into team1 / team2
    active1: Option<usize>,
    active2: Option<usize>,
    // turn-scoped flags (Protect, mustrecharge, prepare: ...) applied to the
    // pending record for the turn they occurred, not to later turns
    turn_flags1: Vec<String>,
    turn_flags2: Vec<String>,
    weather: Option<String>,
    field: Option<String>,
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
            active1: None,
            active2: None,
            turn_flags1: Vec::with_capacity(4),
            turn_flags2: Vec::with_capacity(4),
            weather: None,
            field: None,
            hazards1: Vec::with_capacity(2),
            hazards2: Vec::with_capacity(2),
            p1_name: String::with_capacity(8),
            p2_name: String::with_capacity(8),
            p1_rating: 0,
            p2_rating: 0,
            p1_outcome: 0,
            p2_outcome: 0,
            records: Vec::with_capacity(24),
            pending: None,
        }
    }
    pub fn current_state(&self) -> BattleStateQuery {
        BattleStateQuery {
            current_turn: self.current_turn,
            team1: self.team1.clone(),
            team2: self.team2.clone(),
            weather: self.weather.clone(),
            field: self.field.clone(),
            hazards1: self.hazards1.clone(),
            hazards2: self.hazards2.clone(),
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
            "-fieldstart" | "-fieldend" => self.on_field(event, &parts)?,
            "faint" => self.on_faint(&parts)?,
            "win" | "tie" => self.on_end(event, &parts)?,
            "-immune" => self.on_immune(&parts)?,
            "-end" => self.on_effect_end(&parts)?,
            "-start" => self.on_start(&parts)?,
            "-mustrecharge" | "-singleturn" | "-singlemove" => self.on_turn_flag(event, &parts)?,
            "-prepare" => self.on_prepare(&parts)?,
            "cant" => self.on_cant(&parts)?,
            // cosmetic and meta events, nothing tracked here
            "j" | "l" | "t:" | "gametype" | "gen" | "tier" | "rule" | "teamsize" | "start"
            | "upkeep" | "poke" | "rated" | "badge" | "c" | "n" | "raw" | "showteam"
            | "clearpoke" | "teampreview" | "error" | "hidelines" | "inactive" | "inactiveoff"
            | "html" | "uhtml" | "detailschange" | "-activate" | "-crit" | "-supereffective"
            | "-resisted" | "-miss" | "-hitcount" | "-message" | "-hint" | "-fail" | "-anim"
            | "-formechange" | "-transform" => {}
            // unknown events must never abort the battle
            _ => {}
        }
        Ok(())
    }

    pub fn finalize(mut self) -> Result<Vec<BattleStateRecord>> {
        self.flush_pending();
        for rec in &mut self.records {
            rec.remaining_turns = self.total_turns.saturating_sub(rec.state.current_turn);
            rec.p1_battle_outcome = self.p1_outcome;
            rec.p2_battle_outcome = self.p2_outcome;
        }
        Ok(self.records)
    }

    // slot resolution

    #[inline]
    fn active_idx(&self, side: usize) -> Option<usize> {
        if side == 0 {
            self.active1
        } else {
            self.active2
        }
    }

    #[inline]
    fn set_active(&mut self, side: usize, idx: usize) {
        if side == 0 {
            self.active1 = Some(idx);
        } else {
            self.active2 = Some(idx);
        }
    }

    #[inline]
    fn flags_mut(&mut self, side: usize) -> &mut Vec<String> {
        if side == 0 {
            &mut self.turn_flags1
        } else {
            &mut self.turn_flags2
        }
    }

    fn locate(&mut self, ident: &str) -> Result<Option<(usize, usize)>> {
        let (side, has_position, name) = parse_identity(ident)?;
        if has_position {
            if let Some(idx) = self.active_idx(side) {
                return Ok(Some((side, idx)));
            }
            let team = self.get_team(side);
            team.push(new_pokemon(name));
            let idx = team.len() - 1;
            self.set_active(side, idx);
            Ok(Some((side, idx)))
        } else {
            let team = self.get_team(side);
            Ok(team.iter().position(|p| p.name == name).map(|i| (side, i)))
        }
    }

    fn flush_pending(&mut self) {
        let Some(mut rec) = self.pending.take() else {
            return;
        };
        let flags1 = std::mem::take(&mut self.turn_flags1);
        let flags2 = std::mem::take(&mut self.turn_flags2);
        for (team, flags) in [
            (&mut rec.state.team1, flags1),
            (&mut rec.state.team2, flags2),
        ] {
            if let Some(mon) = team.iter_mut().find(|m| m.is_active) {
                for f in flags {
                    if !mon.volatile_effects.contains(&f) {
                        mon.volatile_effects.push(f);
                    }
                }
            }
        }
        self.records.push(rec);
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
            .or_else(|| parts.get(3).and_then(|s| s.parse::<u32>().ok()))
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
        self.flush_pending();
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
                field: self.field.clone(),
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
        let details = parts.get(2).copied().context("missing pokemon details")?;
        let condition = parts.get(3).copied().context("missing pokemon condition")?;
        let (side, _, name) = parse_identity(ident)?;
        let (_, level) = parse_details(details);
        let (hp_pct, faint) = parse_condition(condition)?;
        let status = extract_status(condition);

        // forced if dragged in or called by an effect
        // replacing a fainted mon IS a player choice (which mon to send out)
        let is_forced = forced_cmd || parts.iter().any(|p| p.starts_with("[from]"));

        // outgoing active loses boosts, volatiles, and trap state
        if let Some(old) = self.active_idx(side)
            && let Some(mon) = self.get_team(side).get_mut(old)
        {
            mon.is_active = false;
            mon.boosted_effects.clear();
            mon.volatile_effects.clear();
            mon.is_trapped = false;
        }

        let team = self.get_team(side);
        let idx = match team.iter().position(|p| p.name == name && !p.is_active) {
            Some(i) => i,
            None => {
                team.push(new_pokemon(name));
                team.len() - 1
            }
        };
        let mon = team.get_mut(idx).context("invalid pokemon index")?;
        mon.is_active = true;
        mon.level = level;
        mon.hp_pct = hp_pct;
        mon.is_fainted = faint;
        mon.status_effect = status;
        self.set_active(side, idx);

        if !is_forced {
            self.record_action(side, BattleAction::Switch(name.to_string()));
        }
        Ok(())
    }

    #[inline]
    fn on_replace(&mut self, parts: &[&str]) -> Result<()> {
        // Illusion ended: the active slot's identity was fake. Rename in place
        // and merge any stale duplicate from an earlier Illusion reveal.
        let ident = parts.get(1).copied().context("missing pokemon identity")?;
        let details = parts.get(2).copied().context("missing pokemon details")?;
        let (species, level) = parse_details(details);
        let (side, _, _) = parse_identity(ident)?;
        let Some(mut idx) = self.active_idx(side) else {
            return Ok(());
        };

        let dup = self
            .get_team(side)
            .iter()
            .position(|p| p.name == species)
            .filter(|&i| i != idx);
        if let Some(dup_idx) = dup {
            let team = self.get_team(side);
            if dup_idx < idx {
                let (left, right) = team.split_at_mut(idx);
                merge_illusion(left[dup_idx].clone(), &mut right[0]);
            } else {
                let (left, right) = team.split_at_mut(dup_idx);
                merge_illusion(right[0].clone(), &mut left[idx]);
            }
            team.remove(dup_idx);
            if dup_idx < idx {
                idx -= 1;
            }
        }

        self.set_active(side, idx);
        let team = self.get_team(side);
        let mon = team.get_mut(idx).context("invalid pokemon index")?;
        mon.name = species.to_string();
        mon.level = level;
        mon.is_active = true;
        if let Some(condition) = parts.get(3) {
            let (hp_pct, faint) = parse_condition(condition)?;
            mon.hp_pct = hp_pct;
            mon.is_fainted = faint;
            mon.status_effect = extract_status(condition);
        }
        Ok(())
    }

    #[inline]
    fn on_effect_end(&mut self, parts: &[&str]) -> Result<()> {
        let Some(ident) = parts.get(1).copied() else {
            return Ok(());
        };
        let Some((side, idx)) = self.locate(ident)? else {
            return Ok(());
        };
        let effect = parts.get(2).copied().unwrap_or("");
        let team = self.get_team(side);
        let Some(mon) = team.get_mut(idx) else {
            return Ok(());
        };
        if effect.contains("partiallytrapped")
            || parts.iter().any(|p| p.contains("partiallytrapped"))
        {
            mon.is_trapped = false;
        }
        let name = normalize_effect(effect);
        if !name.is_empty() {
            mon.volatile_effects.retain(|v| v != name);
        }
        Ok(())
    }

    #[inline]
    fn on_cant(&mut self, parts: &[&str]) -> Result<()> {
        let ident = parts.get(1).copied().context("missing pokemon identity")?;
        let (side, idx) = match self.locate(ident)? {
            Some(v) => v,
            None => return Ok(()),
        };
        // the blocked move is only sometimes given, when it is it was the player choice
        let Some(move_name) = parts.get(3).copied().filter(|m| !m.is_empty()) else {
            return Ok(()); // reason-only: the choice is unknowable from the log
        };
        let move_name = move_name.strip_prefix("move: ").unwrap_or(move_name);
        let team = self.get_team(side);
        if let Some(mon) = team.get_mut(idx)
            && mon.moves.len() < 4
            && !mon.moves.iter().any(|m| m == move_name)
        {
            mon.moves.push(move_name.to_string());
        }
        self.record_action(side, BattleAction::Move(move_name.to_string()));
        Ok(())
    }

    #[inline]
    fn on_move(&mut self, parts: &[&str]) -> Result<()> {
        let ident = parts.get(1).copied().context("missing pokemon identity")?;
        let move_name = parts.get(2).copied().context("missing pokemon move")?;
        if move_name.is_empty() {
            return Ok(());
        }
        let (side, idx) = match self.locate(ident)? {
            Some(v) => v,
            None => return Ok(()),
        };

        // called moves like Sleep Talk are not player choices
        // Pursuit on switch is a real player choice
        // lockedmove (Outrage/Petal Dance/Thrash turns 2–3) is forced
        if parts
            .iter()
            .any(|p| p.starts_with("[from]") && !p.contains("Pursuit"))
        {
            return Ok(());
        }

        let team = self.get_team(side);
        if let Some(mon) = team.get_mut(idx)
            && mon.moves.len() < 4
            && !mon.moves.iter().any(|m| m == move_name)
        {
            mon.moves.push(move_name.to_string());
        }

        self.record_action(side, BattleAction::Move(move_name.to_string()));
        Ok(())
    }

    #[inline]
    fn on_hp(&mut self, parts: &[&str]) -> Result<()> {
        let ident = parts.get(1).copied().context("missing pokemon identity")?;
        let condition = parts.get(2).copied().context("missing pokemon condition")?;
        let (side, idx) = match self.locate(ident)? {
            Some(v) => v,
            None => return Ok(()),
        };
        let (hp_pct, faint) = parse_condition(condition)?;
        let status = extract_status(condition);

        {
            let team = self.get_team(side);
            let mon = team.get_mut(idx).context("invalid pokemon index")?;
            mon.hp_pct = hp_pct;
            if faint {
                mon.is_fainted = true;
            }
            // the condition always restates a status so a missing suffix means none
            mon.status_effect = status;
            if mon.is_fainted {
                mon.is_trapped = false;
            }
            if parts.iter().any(|p| p.contains("partiallytrapped")) {
                mon.is_trapped = true;
            }
        }

        // [from] ability/item names the source; [of] names the owner.
        // resolve both by slot so a disguise or nickname can't misattribute them.
        let of_target = parts
            .iter()
            .find(|p| p.starts_with("[of] "))
            .and_then(|of| self.locate(of.trim_start_matches("[of] ")).ok())
            .flatten()
            .unwrap_or((side, idx));
        let (t_side, t_idx) = of_target;
        for part in parts.iter().skip(3) {
            if let Some(item) = part.strip_prefix("[from] item: ") {
                let team = self.get_team(t_side);
                if let Some(target) = team.get_mut(t_idx) {
                    target.item = Some(item.to_string());
                }
            } else if let Some(ability) = part.strip_prefix("[from] ability: ") {
                let team = self.get_team(t_side);
                if let Some(target) = team.get_mut(t_idx) {
                    target.ability = Some(ability.to_string());
                }
            }
        }
        Ok(())
    }

    #[inline]
    fn on_status(&mut self, parts: &[&str]) -> Result<()> {
        let ident = parts.get(1).copied().context("missing pokemon identity")?;
        let code = parts.get(2).copied().context("missing pokemon status")?;
        let Some((side, idx)) = self.locate(ident)? else {
            return Ok(());
        };
        let status = normalize_status(code);
        let team = self.get_team(side);
        if let Some(mon) = team.get_mut(idx) {
            mon.status_effect = Some(status);
        }
        Ok(())
    }

    #[inline]
    fn on_curestatus(&mut self, cmd: &str, parts: &[&str]) -> Result<()> {
        let ident = parts.get(1).copied().context("missing pokemon identity")?;
        if cmd == "-cureteam" {
            let side = parse_side(ident)?;
            let team = self.get_team(side);
            for mon in team.iter_mut() {
                mon.status_effect = None;
            }
        } else if let Some((side, idx)) = self.locate(ident)? {
            let team = self.get_team(side);
            if let Some(mon) = team.get_mut(idx) {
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
        let Some((side, idx)) = self.locate(ident)? else {
            return Ok(());
        };
        let stat = normalize_boosts(stat_raw);
        let amount: i8 = amount_raw.parse().context("invalid boost amount")?;

        let team = self.get_team(side);
        if let Some(mon) = team.get_mut(idx) {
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
        let Some((side, idx)) = self.locate(ident)? else {
            return Ok(());
        };
        let team = self.get_team(side);
        if let Some(mon) = team.get_mut(idx) {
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
        let Some((side, idx)) = self.locate(ident)? else {
            return Ok(());
        };
        let team = self.get_team(side);
        if let Some(mon) = team.get_mut(idx) {
            mon.item = Some(item.to_string());
        }
        Ok(())
    }

    #[inline]
    fn on_enditem(&mut self, parts: &[&str]) -> Result<()> {
        let ident = parts.get(1).copied().context("missing pokemon identity")?;
        let Some((side, idx)) = self.locate(ident)? else {
            return Ok(());
        };
        let team = self.get_team(side);
        if let Some(mon) = team.get_mut(idx) {
            mon.item = None;
        }
        Ok(())
    }

    #[inline]
    fn on_ability(&mut self, parts: &[&str]) -> Result<()> {
        let ident = parts.get(1).copied().context("missing pokemon identity")?;
        let ability = parts.get(2).copied().context("missing pokemon ability")?;
        let Some((side, idx)) = self.locate(ident)? else {
            return Ok(());
        };
        let team = self.get_team(side);
        if let Some(mon) = team.get_mut(idx) {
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
                // Rapid Spin / Defog clear all layers of a hazard at once
                // remove every matching entry so stale layers don't linger
                hazards.retain(|h| h != name);
            }
            _ => {}
        }
        Ok(())
    }

    #[inline]
    fn on_field(&mut self, cmd: &str, parts: &[&str]) -> Result<()> {
        match cmd {
            "-fieldstart" => {
                let raw = parts.get(1).copied().context("missing field")?;
                let name = raw.strip_prefix("move: ").unwrap_or(raw);
                self.field = Some(name.to_string());
            }
            "-fieldend" => {
                self.field = None;
            }
            _ => {}
        }
        Ok(())
    }

    #[inline]
    fn on_start(&mut self, parts: &[&str]) -> Result<()> {
        let ident = parts.get(1).copied().context("missing pokemon identity")?;
        let effect = parts.get(2).copied().unwrap_or("");
        let Some((side, idx)) = self.locate(ident)? else {
            return Ok(());
        };
        let team = self.get_team(side);
        let Some(mon) = team.get_mut(idx) else {
            return Ok(());
        };
        if effect.contains("partiallytrapped")
            || parts.iter().any(|p| p.contains("partiallytrapped"))
        {
            mon.is_trapped = true;
            return Ok(());
        }
        let name = normalize_effect(effect);
        if !name.is_empty() && !mon.volatile_effects.iter().any(|v| v == name) {
            mon.volatile_effects.push(name.to_string());
        }
        Ok(())
    }

    #[inline]
    fn on_turn_flag(&mut self, cmd: &str, parts: &[&str]) -> Result<()> {
        let ident = parts.get(1).copied().context("missing pokemon identity")?;
        let (side, _, _) = parse_identity(ident)?;
        let name = if cmd == "-mustrecharge" {
            "mustrecharge"
        } else {
            normalize_effect(parts.get(2).copied().unwrap_or(""))
        };
        if !name.is_empty() {
            let flags = self.flags_mut(side);
            if !flags.iter().any(|f| f == name) {
                flags.push(name.to_string());
            }
        }
        Ok(())
    }

    #[inline]
    fn on_prepare(&mut self, parts: &[&str]) -> Result<()> {
        let ident = parts.get(1).copied().context("missing pokemon identity")?;
        let move_name = parts.get(2).copied().context("missing prepared move")?;
        let (side, _, _) = parse_identity(ident)?;
        let flag = format!("prepare: {move_name}");
        let flags = self.flags_mut(side);
        if !flags.contains(&flag) {
            flags.push(flag);
        }
        Ok(())
    }

    #[inline]
    fn on_faint(&mut self, parts: &[&str]) -> Result<()> {
        let ident = parts.get(1).copied().context("missing pokemon identity")?;
        let Some((side, idx)) = self.locate(ident)? else {
            return Ok(());
        };
        let team = self.get_team(side);
        if let Some(mon) = team.get_mut(idx) {
            mon.is_fainted = true;
            mon.hp_pct = 0;
            mon.status_effect = None;
            mon.boosted_effects.clear();
            mon.volatile_effects.clear();
            mon.is_trapped = false;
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
        let Some((side, idx)) = self.locate(ident)? else {
            return Ok(());
        };
        let team = self.get_team(side);
        if let Some(mon) = team.get_mut(idx) {
            for part in parts.iter().skip(2) {
                if let Some(ability) = part.strip_prefix("[from] ability: ") {
                    mon.ability = Some(ability.to_string());
                }
            }
        }
        Ok(())
    }

    #[inline]
    fn get_team(&mut self, side: usize) -> &mut Vec<PokemonState> {
        if side == 0 {
            &mut self.team1
        } else {
            &mut self.team2
        }
    }

    #[inline]
    fn record_action(&mut self, side: usize, action: BattleAction) {
        if let Some(rec) = self.pending.as_mut() {
            let slot = if side == 0 {
                &mut rec.p1_next_action
            } else {
                &mut rec.p2_next_action
            };
            if slot.is_none() {
                *slot = Some(action);
            }
        }
    }
}

// helpers

fn merge_illusion(stale: PokemonState, active: &mut PokemonState) {
    for m in stale.moves {
        if active.moves.len() < 4 && !active.moves.contains(&m) {
            active.moves.push(m);
        }
    }
    if active.level == 0 {
        active.level = stale.level;
    }
    if active.item.is_none() {
        active.item = stale.item;
    }
    if active.ability.is_none() {
        active.ability = stale.ability;
    }
    for (stat, v) in stale.boosted_effects {
        if let Some((_, cur)) = active.boosted_effects.iter_mut().find(|(s, _)| *s == stat) {
            *cur = v;
        } else {
            active.boosted_effects.push((stat, v));
        }
    }
    for v in stale.volatile_effects {
        if !active.volatile_effects.contains(&v) {
            active.volatile_effects.push(v);
        }
    }
}

fn parse_details(details: &str) -> (&str, u32) {
    let mut fields = details.split(',');
    let species = fields.next().unwrap_or(details).trim();
    let mut level = None;
    for field in fields {
        if let Some(raw) = field.trim().strip_prefix('L')
            && let Ok(n) = raw.parse::<u32>()
        {
            level = Some(n);
        }
    }
    (species, level.unwrap_or(100))
}

fn new_pokemon(name: &str) -> PokemonState {
    PokemonState {
        name: name.to_string(),
        hp_pct: 100,
        level: 0,
        item: None,
        ability: None,
        moves: Vec::with_capacity(6),
        status_effect: None,
        volatile_effects: Vec::with_capacity(4),
        boosted_effects: Vec::with_capacity(4),
        is_active: false,
        is_trapped: false,
        is_fainted: false,
    }
}

fn normalize_effect(s: &str) -> &str {
    s.strip_prefix("move: ")
        .or_else(|| s.strip_prefix("ability: "))
        .unwrap_or(s)
}

fn parse_side(ident: &str) -> Result<usize> {
    if ident.starts_with("p1") {
        Ok(0)
    } else if ident.starts_with("p2") {
        Ok(1)
    } else {
        bail!("invalid side: {ident}")
    }
}

// (side, has_position_letter, name)
fn parse_identity(ident: &str) -> Result<(usize, bool, &str)> {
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
    Ok((side, slot.len() > 2, name))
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
    use rayon::prelude::*;
    // regression check that every dataset file parses
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/dataset");

    let mut files = std::fs::read_dir(dir)?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "txt"))
        .collect::<Vec<_>>();
    files.sort_unstable();

    let total_record = files
        .par_iter()
        .map(|path| -> Result<Vec<BattleStateRecord>> {
            let text = std::fs::read_to_string(path)?;
            let mut parser = BattleReplayParser::new();
            for line in text.lines() {
                parser.parse_line(line)?;
            }
            parser.finalize()
        })
        .collect::<Result<Vec<Vec<BattleStateRecord>>>>()?;

    let mut rated = 0u64;
    let mut avg_rate_1500 = 0u64;
    let mut long_enough = 0u64;
    let mut quality_replay = 0u64;
    for rec in &total_record {
        if let Some(s) = rec.first() {
            if s.p1_rating > 0 && s.p2_rating > 0 {
                rated += 1;
            }
            if ((s.p1_rating + s.p2_rating) / 2) >= 1500 {
                avg_rate_1500 += 1;
            }
            if s.remaining_turns >= 24 {
                long_enough += 1;
            }
            if ((s.p1_rating + s.p2_rating) / 2 >= 1500) && (s.remaining_turns >= 24) {
                quality_replay += 1;
            }
        }
    }

    println!(
        "total replays: {}, rated: {}, avg_rating>=1500: {}, long_enough: {}, quality: {}",
        total_record.len(),
        rated,
        avg_rate_1500,
        long_enough,
        quality_replay
    );

    Ok(())
}
