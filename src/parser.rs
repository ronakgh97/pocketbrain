use anyhow::{Context, Result};
use serde_json::Value;

#[derive(Debug)]
pub enum BattleRequest {
    TeamPreview {
        rqid: u32,
        max_size: usize,
    },
    Wait,
    Turn {
        rqid: u32,
        moves: Vec<(String, bool)>,
        switches: Vec<u32>,
    },
    ForceSwitch {
        rqid: u32,
        switches: Vec<u32>,
    },
}

pub fn parse_request(data: &str) -> Result<BattleRequest> {
    let v: Value = serde_json::from_str(data).context("failed to parse |request| json")?;
    if v.get("wait").and_then(Value::as_bool).unwrap_or(false) {
        return Ok(BattleRequest::Wait);
    }

    let rqid = v["rqid"].as_u64().context("request missing rqid")? as u32;
    if v.get("teamPreview")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        let max_size = v
            .get("maxChosenTeamSize")
            .and_then(Value::as_u64)
            .unwrap_or(6) as usize;
        return Ok(BattleRequest::TeamPreview { rqid, max_size });
    }

    let switches = parse_switches(&v);
    if v.get("forceSwitch").and_then(Value::as_array).is_some() {
        return Ok(BattleRequest::ForceSwitch { rqid, switches });
    }

    let (moves, trapped) = parse_moves(&v);
    let switches = if trapped { Vec::new() } else { switches };
    Ok(BattleRequest::Turn {
        rqid,
        moves,
        switches,
    })
}

fn parse_moves(v: &Value) -> (Vec<(String, bool)>, bool) {
    let mut moves = Vec::new();
    let mut trapped = false;
    if let Some(active) = v
        .get("active")
        .and_then(Value::as_array)
        .and_then(|a| a.get(0))
    {
        trapped = active
            .get("trapped")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if let Some(arr) = active.get("moves").and_then(Value::as_array) {
            for m in arr {
                let name = m
                    .get("move")
                    .and_then(Value::as_str)
                    .unwrap_or("?")
                    .to_string();
                let disabled = m.get("disabled").and_then(Value::as_bool).unwrap_or(false);
                moves.push((name, !disabled));
            }
        }
    }
    (moves, trapped)
}

fn parse_switches(v: &Value) -> Vec<u32> {
    let mut switches = Vec::new();
    if let Some(arr) = v
        .get("side")
        .and_then(|s| s.get("pokemon"))
        .and_then(Value::as_array)
    {
        for (i, p) in arr.iter().enumerate() {
            let active = p.get("active").and_then(Value::as_bool).unwrap_or(false);
            let fainted = p
                .get("condition")
                .and_then(Value::as_str)
                .unwrap_or("")
                .ends_with("fnt");
            if !active && !fainted {
                switches.push(i as u32 + 1);
            }
        }
    }
    switches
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
