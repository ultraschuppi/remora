//! What a Claude Code conversation cost so far, from the token counts in its transcript
//! and the list prices per million tokens. An estimate: the bill can differ.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

/// USD per million tokens: input, output, cache read, from the pricing page
/// (platform.claude.com/docs/en/about-claude/pricing). A five-minute cache write costs
/// 1.25 times the input, a one-hour one twice. The first row whose key the model id holds
/// wins, so the narrower keys stand first. A model with no row gives no cost at all: a
/// sum without it would pass for the whole.
const PRICES: [(&str, [f64; 3]); 18] = [
    ("fable-5-2", [8.0, 40.0, 0.2]),
    ("mythos-5-2", [8.0, 40.0, 0.2]),
    ("fable-5-1", [10.0, 50.0, 0.25]),
    ("mythos-5-1", [10.0, 50.0, 0.25]),
    ("fable-5", [10.0, 50.0, 1.0]),
    ("mythos-5", [10.0, 50.0, 1.0]),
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

/// Haiku 5.5 with a prompt over this many tokens (cache reads and writes included) pays
/// `HAIKU_LONG` for the whole request.
const HAIKU_LONG_FROM: f64 = 100_000.0;
const HAIKU_LONG: [f64; 3] = [0.5, 2.5, 0.05];

fn price(model: &str) -> Option<[f64; 3]> {
    PRICES
        .iter()
        .find(|(key, _)| model.contains(key))
        .map(|(_, p)| *p)
}

/// The cost of a conversation and its subagents in micro-dollars. `None` when a
/// transcript cannot be read: a part must never pass for the whole.
pub fn session_cost(projects: &Path, session_id: &str) -> Option<u64> {
    if session_id.is_empty() || session_id.contains(['/', '\\', '.']) {
        return None;
    }
    // No transcript yet: nothing was spent.
    let Some(main) = transcript(projects, session_id) else {
        return Some(0);
    };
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
    std::fs::read_dir(projects)
        .ok()?
        .filter_map(|e| Some(e.ok()?.path().join(format!("{session_id}.jsonl"))))
        .find(|p| p.is_file())
}

/// A transcript is read again only when its size or time changed.
fn cached(path: &Path) -> Option<u64> {
    type Seen = ((u64, Option<SystemTime>), Option<u64>);
    // One entry per transcript seen while remora runs, with costs turned on.
    static SEEN: Mutex<BTreeMap<PathBuf, Seen>> = Mutex::new(BTreeMap::new());
    let meta = std::fs::metadata(path).ok()?;
    let stamp = (meta.len(), meta.modified().ok());
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, cost)) = seen.get(path).filter(|(s, _)| *s == stamp) {
        return *cost;
    }
    let cost = std::fs::read_to_string(path)
        .ok()
        .and_then(|t| transcript_cost(&t));
    seen.insert(path.to_path_buf(), (stamp, cost));
    cost
}

/// The sum over the model replies of a transcript, or `None` when one reply is of a
/// model with no price. Claude Code writes one line per part of a reply, each with the
/// usage of the whole reply: a reply counts once.
fn transcript_cost(text: &str) -> Option<u64> {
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
        // Claude Code's own notes, never sent to a model.
        if model == "<synthetic>" {
            continue;
        }
        let n = |k: &str| usage[k].as_f64().unwrap_or(0.0);
        let written = n("cache_creation_input_tokens");
        let (hour, minutes) = match usage["cache_creation"].as_object() {
            Some(c) => {
                let n = |k: &str| c.get(k).and_then(|v| v.as_f64()).unwrap_or(0.0);
                (
                    n("ephemeral_1h_input_tokens"),
                    n("ephemeral_5m_input_tokens"),
                )
            }
            None => (0.0, written),
        };
        let prompt = n("input_tokens") + n("cache_read_input_tokens") + written;
        let [input, output, read] = match price(model)? {
            _ if model.contains("haiku-5-5") && prompt > HAIKU_LONG_FROM => HAIKU_LONG,
            p => p,
        };
        let reply = n("input_tokens") * input
            + minutes * input * 1.25
            + hour * input * 2.0
            + n("cache_read_input_tokens") * read
            + n("output_tokens") * output;
        // Fast mode costs twice the list price.
        let fast = usage["speed"].as_str() == Some("fast");
        usd += if fast { reply * 2.0 } else { reply };
    }
    // Prices are per million tokens: the sum is already in micro-dollars.
    Some(usd.round() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::usd;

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
        // A subagent: one million input tokens of Haiku 5.5, a long prompt: 0.50 USD.
        let sub = reply("a1", "claude-haiku-5-5", 1_000_000, 0);
        std::fs::write(project.join("s1/subagents/a.jsonl"), sub).unwrap();

        assert_eq!(session_cost(&dir, "s1"), Some(10_500_000));
        assert_eq!(usd(10_500_000), "~$10.50");
        assert_eq!(session_cost(&dir, "missing"), Some(0));
        assert_eq!(session_cost(&dir, ".."), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn older_models_get_their_own_price_and_fast_mode_doubles() {
        assert_eq!(price("claude-opus-4-1-20250805"), Some([15.0, 75.0, 1.5]));
        assert_eq!(price("claude-opus-4-6"), Some([5.0, 25.0, 0.5]));
        let fast = r#"{"message":{"model":"claude-opus-4-6","usage":{"output_tokens":1000000,"speed":"fast"}}}"#;
        assert_eq!(transcript_cost(fast), Some(50_000_000));
        assert_eq!(usd(99_995_000), "~$100");
    }

    #[test]
    fn fable_has_a_price_and_an_unknown_model_gives_no_cost() {
        let line = |model: &str| {
            format!(r#"{{"message":{{"model":"{model}","usage":{{"output_tokens":1000000}}}}}}"#)
        };
        assert_eq!(transcript_cost(&line("claude-fable-5-2")), Some(40_000_000));
        assert_eq!(transcript_cost(&line("claude-fable-5")), Some(50_000_000));
        // Not zero: a sum without it would pass for the whole.
        let both = [line("claude-sonnet-5-5"), line("claude-new-9")].join("\n");
        assert_eq!(transcript_cost(&both), None);
    }

    #[test]
    fn hour_long_cache_writes_cost_twice_the_input_and_long_haiku_prompts_more() {
        // Opus 5.5, $4 input: a million tokens to each cache.
        let write = r#"{"message":{"model":"claude-opus-5-5","usage":{"cache_creation_input_tokens":2000000,"cache_creation":{"ephemeral_5m_input_tokens":1000000,"ephemeral_1h_input_tokens":1000000}}}}"#;
        assert_eq!(transcript_cost(write), Some(5_000_000 + 8_000_000));
        // Without the split, five-minute writes.
        let old = r#"{"message":{"model":"claude-opus-5-5","usage":{"cache_creation_input_tokens":1000000}}}"#;
        assert_eq!(transcript_cost(old), Some(5_000_000));
        // Haiku 5.5: a 50K prompt at $0.10, a 150K one (cache reads count) at $0.50.
        let haiku = |input: u64, read: u64| {
            format!(
                r#"{{"message":{{"model":"claude-haiku-5-5","usage":{{"input_tokens":{input},"cache_read_input_tokens":{read},"output_tokens":1000000}}}}}}"#
            )
        };
        assert_eq!(transcript_cost(&haiku(50_000, 0)), Some(5_000 + 500_000));
        assert_eq!(
            transcript_cost(&haiku(50_000, 100_000)),
            Some(25_000 + 5_000 + 2_500_000)
        );
    }
}
