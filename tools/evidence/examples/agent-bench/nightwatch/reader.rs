use crate::types::Slot;
use std::collections::HashSet;

fn is_alnum(c: char) -> bool {
    c.is_ascii_alphanumeric()
}

pub fn parse(input: &str) -> Result<Vec<Slot>, String> {
    let mut slots: Vec<Slot> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for (line_no, raw) in input.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let fields: Vec<&str> = line.split(',').map(|f| f.trim()).collect();
        if fields.len() != 4 {
            return Err(format!("line {}: expected 4 fields", line_no + 1));
        }
        let id = fields[0];
        if id.is_empty() || !id.chars().all(is_alnum) {
            return Err(format!("line {}: bad id {:?}", line_no + 1, id));
        }
        if !seen.insert(id.to_string()) {
            return Err(format!("line {}: duplicate id {:?}", line_no + 1, id));
        }
        let start: u32 = fields[1].parse().map_err(|_| format!("line {}: bad start {:?}", line_no + 1, fields[1]))?;
        let end: u32 = fields[2].parse().map_err(|_| format!("line {}: bad end {:?}", line_no + 1, fields[2]))?;
        let score: u32 = fields[3].parse().map_err(|_| format!("line {}: bad score {:?}", line_no + 1, fields[3]))?;
        if end > 1440 {
            return Err(format!("line {}: end {} exceeds 1440", line_no + 1, end));
        }
        if start >= end {
            return Err(format!("line {}: start {} not < end {}", line_no + 1, start, end));
        }
        if score == 0 {
            return Err(format!("line {}: score must be > 0", line_no + 1));
        }
        slots.push(Slot { id: id.to_string(), start, end, score });
    }
    Ok(slots)
}
