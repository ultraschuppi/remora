//! What a Claude Code conversation cost so far, from the token counts in its transcript
//! and the list prices per million tokens. An estimate: the bill can differ.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

/// USD per million tokens: input, output, cache read. A cache write costs 1.25 times the
/// input. The first row whose key the model id holds wins, so older ids stand first.
/// A model with no row (a new one, `<synthetic>`) counts as zero.
const PRICES: [(&str, [f64; 3]); 12] = [
    ("3-opus", [15.0, 75.0, 1.5]),
    ("opus-4-1", [15.0, 75.0, 1.5]),
    ("opus-4-2025", [15.0, 75.0, 1.5]),
    ("3-5-haiku", [0.8, 4.0, 0.08]),
    ("3-haiku", [0.25, 1.25, 0.03]),
    ("opus-5-5", [4.0, 20.0, 0.2]),
    ("opus-", [5.0, 25.0, 0.5]),
    ("sonnet-5-5", [2.0, 10.0, 0.1]),
    ("sonnet-5", [2.0, 10.0, 0.2]),
    ("sonnet-", [3.0, 15.0, 0.3]),
    ("haiku-5-5", [0.1, 0.5, 0.01]),
    ("haiku-", [1.0, 5.0, 0.1]),
];

fn price(model: &str) -> Option<[f64; 3]> {
    PRICES
        .iter()
        .find(|(key, _)| model.contains(key))
        .map(|(_, p)| *p)
}

/// The cost of a conversation and its subagents in micro-dollars. `None` when a
/// transcript cannot be read: a part must never pass for the whole.
pub fn session_cost(projects: &Path, session_id: &str) -> Option<u64> {
    let main = transcript(projects, session_id)?;
    let mut total = cached(&main)?;
    let subs = match std::fs::read_dir(main.with_extension("").join("subagents")) {
        Ok(dir) => dir,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Some(total),
        Err(_) => return None,
    };
    for entry in subs {
        let path = entry.ok()?.path();
        if path.extension().is_some_and(|x| x == "jsonl") {
            total += cached(&path)?;
        }
    }
    Some(total)
}

/// `<projects>/<any folder>/<session_id>.jsonl`.
fn transcript(projects: &Path, session_id: &str) -> Option<PathBuf> {
    if session_id.is_empty() || session_id.contains(['/', '\\', '.']) {
        return None;
    }
    std::fs::read_dir(projects)
        .ok()?
        .filter_map(|e| Some(e.ok()?.path().join(format!("{session_id}.jsonl"))))
        .find(|p| p.is_file())
}

/// A transcript is read again only when its size or time changed.
fn cached(path: &Path) -> Option<u64> {
    type Seen = ((u64, Option<SystemTime>), Option<u64>);
    // ponytail: never shrinks; one entry per transcript seen while remora runs.
    static SEEN: Mutex<BTreeMap<PathBuf, Seen>> = Mutex::new(BTreeMap::new());
    let meta = std::fs::metadata(path).ok()?;
    let stamp = (meta.len(), meta.modified().ok());
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, cost)) = seen.get(path).filter(|(s, _)| *s == stamp) {
        return *cost;
    }
    let cost = std::fs::read_to_string(path)
        .ok()
        .map(|t| transcript_cost(&t));
    seen.insert(path.to_path_buf(), (stamp, cost));
    cost
}

/// The sum over the model replies of a transcript. Claude Code writes one line per part
/// of a reply, each with the usage of the whole reply: a reply counts once.
fn transcript_cost(text: &str) -> u64 {
    let mut counted = HashSet::new();
    let mut usd = 0.0;
    for line in text.lines() {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        let msg = &v["message"];
        let (Some(model), Some(usage)) = (msg["model"].as_str(), msg.get("usage")) else {
            continue;
        };
        if msg["id"]
            .as_str()
            .is_some_and(|id| !counted.insert(id.to_string()))
        {
            continue;
        }
        // An unknown model (also `<synthetic>`) counts as zero.
        let Some([input, output, read]) = price(model) else {
            continue;
        };
        let n = |k: &str| usage[k].as_f64().unwrap_or(0.0);
        // ponytail: one-hour cache writes (2x input) are priced as five-minute ones.
        let reply = n("input_tokens") * input
            + n("cache_creation_input_tokens") * input * 1.25
            + n("cache_read_input_tokens") * read
            + n("output_tokens") * output;
        // Fast mode costs twice the list price.
        let fast = usage["speed"].as_str() == Some("fast");
        usd += if fast { reply * 2.0 } else { reply };
    }
    // Prices are per million tokens: the sum is already in micro-dollars.
    usd.round() as u64
}

/// "$1.42", "$123" from 100 dollars on.
pub fn text(micro: u64) -> String {
    let usd = (micro as f64 / 10_000.0).round() / 100.0;
    format!("${:.*}", if usd >= 100.0 { 0 } else { 2 }, usd)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reply(id: &str, model: &str, input: u64, output: u64) -> String {
        format!(
            r#"{{"type":"assistant","message":{{"id":"{id}","model":"{model}","usage":{{"input_tokens":{input},"output_tokens":{output},"cache_read_input_tokens":0,"cache_creation_input_tokens":0}}}}}}"#
        )
    }

    #[test]
    fn a_reply_written_in_parts_counts_once_and_subagents_add_up() {
        let dir = std::env::temp_dir().join(format!("remora-cost-{}", std::process::id()));
        let project = dir.join("-some-repo");
        std::fs::create_dir_all(project.join("s1/subagents")).unwrap();
        // One million output tokens of Sonnet 5.5, written as two parts: 10 USD.
        let main = [
            reply("m1", "claude-sonnet-5-5", 0, 1_000_000),
            reply("m1", "claude-sonnet-5-5", 0, 1_000_000),
            "not json".into(),
            reply("m2", "<synthetic>", 5, 5),
        ]
        .join("\n");
        std::fs::write(project.join("s1.jsonl"), main).unwrap();
        // A subagent: one million input tokens of Haiku 5.5, 0.10 USD.
        let sub = reply("a1", "claude-haiku-5-5", 1_000_000, 0);
        std::fs::write(project.join("s1/subagents/a.jsonl"), sub).unwrap();

        assert_eq!(session_cost(&dir, "s1"), Some(10_100_000));
        assert_eq!(text(10_100_000), "$10.10");
        assert_eq!(session_cost(&dir, "missing"), None);
        assert_eq!(session_cost(&dir, ".."), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn older_models_get_their_own_price_and_fast_mode_doubles() {
        assert_eq!(price("claude-opus-4-1-20250805"), Some([15.0, 75.0, 1.5]));
        assert_eq!(price("claude-opus-4-6"), Some([5.0, 25.0, 0.5]));
        let fast = r#"{"message":{"model":"claude-opus-4-6","usage":{"output_tokens":1000000,"speed":"fast"}}}"#;
        assert_eq!(transcript_cost(fast), 50_000_000);
        assert_eq!(text(99_995_000), "$100");
    }
}
