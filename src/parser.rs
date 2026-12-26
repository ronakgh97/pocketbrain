use anyhow::{Context, Result, ensure};
use serde_json::Value;

fn field<'v>(v: &'v Value, key: &str, ctx: &str) -> Result<&'v Value> {
    v.get(key)
        .with_context(|| format!("{ctx}: missing '{key}'"))
}

fn bool_field(v: &Value, key: &str, ctx: &str) -> Result<bool> {
    field(v, key, ctx)?
        .as_bool()
        .with_context(|| format!("{ctx}.{key}: not a bool"))
}

fn optional_bool(v: &Value, key: &str) -> bool {
    v.get(key).and_then(Value::as_bool).unwrap_or(false)
}

fn str_field<'v>(v: &'v Value, key: &str, ctx: &str) -> Result<&'v str> {
    field(v, key, ctx)?
        .as_str()
        .with_context(|| format!("{ctx}.{key}: not a string"))
}

fn arr_field<'v>(v: &'v Value, key: &str, ctx: &str) -> Result<&'v Vec<Value>> {
    field(v, key, ctx)?
        .as_array()
        .with_context(|| format!("{ctx}.{key}: not an array"))
}

fn is_disabled(m: &Value) -> bool {
    match m.get("disabled") {
        Some(Value::Bool(b)) => *b,
        Some(Value::String(s)) => !s.is_empty(),
        _ => false,
    }
}

fn is_fainted(condition: &str) -> Result<bool> {
    let hp_text = condition
        .split_whitespace()
        .next()
        .and_then(|part| part.split('/').next())
        .with_context(|| format!("pokemon.condition: malformed '{condition}'"))?;
    let hp: u64 = hp_text
        .parse()
        .with_context(|| format!("pokemon.condition: malformed hp in '{condition}'"))?;
    Ok(hp == 0)
}

fn parse_legal_switches(root: &Value) -> Result<Vec<u32>> {
    let side = field(root, "side", "request")?;
    let pokemon = arr_field(side, "pokemon", "side")?;
    let mut switches = Vec::new();
    for (i, mon) in pokemon.iter().enumerate() {
        let active = bool_field(mon, "active", "side.pokemon[]")?;
        let fainted = is_fainted(str_field(mon, "condition", "side.pokemon[]")?)?;
        if !active && !fainted {
            switches.push(i as u32 + 1);
        }
    }
    Ok(switches)
}

#[derive(Debug)]
pub enum BattleRequest {
    Wait,
    Turn {
        rqid: u32,
        moves: Vec<(String, bool)>,
        switches: Vec<u32>,
        trapped: bool,
    },
    ForceSwitch {
        rqid: u32,
        switches: Vec<u32>,
    },
}

pub fn parse_request(data: &str) -> Result<BattleRequest> {
    let data = data.trim();
    if data.is_empty() || data == "null" {
        return Ok(BattleRequest::Wait);
    }

    let v: Value = serde_json::from_str(data).context("failed to parse |request| json")?;
    if optional_bool(&v, "wait") {
        return Ok(BattleRequest::Wait);
    }

    let rqid = field(&v, "rqid", "request")?
        .as_u64()
        .and_then(|n| u32::try_from(n).ok())
        .context("request.rqid: not a valid u32")?;

    if let Some(force_switch) = v.get("forceSwitch").and_then(Value::as_array) {
        ensure!(
            force_switch.len() == 1,
            "singles only bot: got {} forceSwitch slots",
            force_switch.len()
        );
        return if force_switch[0].as_bool().unwrap_or(false) {
            Ok(BattleRequest::ForceSwitch {
                rqid,
                switches: parse_legal_switches(&v)?,
            })
        } else {
            Ok(BattleRequest::Wait)
        };
    }

    let active_arr = arr_field(&v, "active", "request")?;
    ensure!(
        active_arr.len() == 1,
        "singles only bot: got {} active slots",
        active_arr.len()
    );
    let active = &active_arr[0];
    if !active.is_object() {
        return Ok(BattleRequest::Wait);
    }

    let trapped = optional_bool(active, "trapped");
    let mut moves = Vec::new();
    for m in arr_field(active, "moves", "active[0]")? {
        let name = str_field(m, "move", "active[0].moves[]")?.to_string();
        moves.push((name, !is_disabled(m)));
    }

    let switches = if trapped {
        Vec::new()
    } else {
        parse_legal_switches(&v)?
    };

    Ok(BattleRequest::Turn {
        rqid,
        moves,
        switches,
        trapped,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Move(u32),
    Switch(u32),
}

pub fn pick_random_action(moves: &[(String, bool)], switches: &[u32]) -> Option<Action> {
    let mut options: Vec<Action> = Vec::new();
    for (i, (_, enabled)) in moves.iter().enumerate() {
        if *enabled {
            options.push(Action::Move(i as u32 + 1));
        }
    }
    options.extend(switches.iter().copied().map(Action::Switch));
    fastrand::choice(&options).copied()
}
