//! A team program with made-up data, as `docs/team-programs.md` describes them: the
//! contract test runs it, and it shows a team how to write one.
//!
//! Name it in `team-programs.json` in remora's state folder:
//! `[{"id": "example", "command": ["/path/to/team_program"]}]`
//!
//! A first argument makes it misbehave, for the tests: `hang`, `garbled`, `protocol2`,
//! `fail`, `noisy` (much on stderr), `big` (more than 1 MiB on stdout).

use serde_json::{json, Value};
use std::io::{Read, Write};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // `login <id>`: what a person sees in the terminal remora opens for it.
    if args.first().map(String::as_str) == Some("login") {
        let id = args.get(1).map_or("?", String::as_str);
        println!("Logging in to {id}.");
        println!("Open https://login.example.com/device and enter ABCD-1234.");
        std::thread::sleep(std::time::Duration::from_secs(2));
        println!("Logged in.");
        return;
    }
    let mode = args.first().map_or("", String::as_str);
    let mut input = String::new();
    let _ = std::io::stdin().read_to_string(&mut input);
    let request: Value = serde_json::from_str(&input).unwrap_or(Value::Null);
    match mode {
        "hang" => loop {
            std::thread::sleep(std::time::Duration::from_secs(60));
        },
        "garbled" => {
            print!("{{\"protocol\": 1, \"name\": ");
            return;
        }
        "fail" => {
            eprintln!("could not reach the switch service");
            std::process::exit(3);
        }
        "noisy" => {
            let line = "x".repeat(1023);
            for n in 0..2048 {
                eprintln!("{n} {line}");
            }
        }
        "big" => {
            let mut out = std::io::stdout().lock();
            let _ = write!(out, "{{\"protocol\": 1, \"pad\": \"");
            let chunk = "y".repeat(64 * 1024);
            for _ in 0..20 {
                let _ = out.write_all(chunk.as_bytes());
            }
            let _ = write!(out, "\"}}");
            return;
        }
        _ => {}
    }
    let protocol = if mode == "protocol2" { 2 } else { 1 };
    let reply = match request["call"].as_str() {
        Some("describe") => json!({
            "name": "Example",
            "logins": [{"id": "example-sso", "label": "example sso"}],
            "items_every_s": 60,
            "logins_every_s": 300,
        }),
        Some("login.status") => json!({"state": "ends", "ends_in_s": 2400}),
        Some("items") => {
            // One switch and the alerts of one service for each worktree, as if the user
            // had pinned them there.
            let items: Vec<Value> = request["worktrees"]
                .as_array()
                .into_iter()
                .flatten()
                .flat_map(|w| {
                    let branch = w["branch"].as_str().unwrap_or("main").replace('/', "-");
                    let switch = json!({
                        "id": format!("widget.{branch}"),
                        "worktree": w["path"],
                        "kind": "switch",
                        "title": format!("widget.{branch}"),
                        "link": format!("https://switches.example.com/widget.{branch}"),
                        "cells": [
                            {"stage": "test", "state": "on", "changed_at": "2026-12-10T08:00:00Z"},
                            {"stage": "staging", "state": "some",
                             "changed_at": "2026-12-17T14:00:00Z", "pending": true},
                            {"stage": "live", "state": "off", "changed_at": "2026-11-30T09:00:00Z"}
                        ]
                    });
                    let alerts = json!({
                        "id": "alerts.widget",
                        "worktree": w["path"],
                        "kind": "alert",
                        "title": "widget alerts",
                        "cells": [
                            {"stage": "test", "state": "quiet"},
                            {"stage": "staging", "state": "quiet",
                             "changed_at": "2026-12-23T11:20:00Z"},
                            {"stage": "live", "state": "quiet"}
                        ]
                    });
                    [switch, alerts]
                })
                .collect();
            json!({"items": items, "stage_errors": {}})
        }
        _ => {
            eprintln!("unknown call");
            std::process::exit(2);
        }
    };
    let mut reply = reply;
    reply["protocol"] = json!(protocol);
    println!("{reply}");
}
