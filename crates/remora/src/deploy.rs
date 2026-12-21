//! How far a merged pull request got: a word per deploy stage, read from GitHub Actions
//! (#67). A repository names its stages in `.remora/pr.json`:
//! `{"deploys": [{"stage": "test", "workflow": "deploy-test.yaml"}, ...]}`, first to last.
//! A successful run of a stage's workflow means its `head_sha` is on that stage.

use serde_json::Value;
use std::collections::{HashMap, HashSet};

/// A stage and the workflow file that deploys to it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stage {
    pub stage: String,
    pub workflow: String,
}

/// The stages of a `deploys` list; an entry that is not a plain word and file name is left
/// out, since both go into what is shown and into a GitHub API path.
pub fn parse(v: &Value) -> Vec<Stage> {
    let plain = |t: &str, max: usize| {
        !t.is_empty()
            && t.chars().count() <= max
            && t.chars().all(|c| c.is_alphanumeric() || "-_.".contains(c))
    };
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|d| {
            let stage = d["stage"].as_str()?;
            let workflow = d["workflow"].as_str()?;
            (plain(stage, 20) && plain(workflow, 100)).then(|| Stage {
                stage: stage.to_string(),
                workflow: workflow.to_string(),
            })
        })
        .collect()
}

/// What the badge says about the stages.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Deployed {
    /// The furthest stage that has the merge.
    pub on: Option<String>,
    /// `on` is the last stage: the merge went all the way.
    pub last: bool,
    /// The first stage was read and lacks the merge, and no stage has it.
    pub none: bool,
    /// The first stage after `on` whose read failed.
    pub unknown: Option<String>,
}

impl Deployed {
    /// From what each stage said, first to last: yes, no, or not known.
    pub fn from(stages: &[Stage], has: &[Option<bool>]) -> Deployed {
        let furthest = has.iter().rposition(|h| *h == Some(true));
        let after = furthest.map_or(0, |i| i + 1);
        Deployed {
            on: furthest.map(|i| stages[i].stage.clone()),
            last: furthest.is_some() && furthest == Some(stages.len() - 1),
            none: furthest.is_none() && has.first() == Some(&Some(false)),
            unknown: has
                .iter()
                .enumerate()
                .skip(after)
                .find(|(_, h)| h.is_none())
                .map(|(i, _)| stages[i].stage.clone()),
        }
    }

    /// `on staging`, `not deployed`, with `live ?` after when that read failed.
    pub fn words(&self) -> Option<String> {
        let mut words = Vec::new();
        match &self.on {
            Some(stage) => words.push(format!("on {stage}")),
            None if self.none => words.push("not deployed".to_string()),
            None => {}
        }
        if let Some(stage) = &self.unknown {
            words.push(format!("{stage} ?"));
        }
        (!words.is_empty()).then(|| words.join(" \u{b7} "))
    }

    /// The word where room is short.
    pub fn short(&self) -> Option<String> {
        match &self.on {
            Some(stage) => Some(format!("on {stage}")),
            None if self.none => Some("not deployed".to_string()),
            None => self.unknown.as_ref().map(|s| format!("{s} ?")),
        }
    }

    /// From remora's own short form, as scenarios write it.
    pub fn from_short(v: &Value) -> Option<Deployed> {
        let text = |key: &str| v[key].as_str().map(str::to_string);
        v.is_object().then(|| Deployed {
            on: text("on"),
            last: v["last"].as_bool().unwrap_or(false),
            none: v["none"].as_bool().unwrap_or(false),
            unknown: text("unknown"),
        })
    }
}

/// What a `gh api` call gave.
pub enum Api {
    Json(Value),
    /// HTTP 404.
    NotFound,
    /// Anything else: no network, not signed in, a garbled answer.
    Failed,
}

/// How often the newest green run of a workflow is read again.
pub const RUNS_EVERY_MS: u64 = 180_000;

/// What was read before, so a poll asks GitHub as little as it can.
#[derive(Default)]
pub struct Cache {
    /// (repository, workflow) to when it was read and the newest green run's commit.
    runs: HashMap<(String, String), (u64, Option<String>)>,
    /// (repository, merge, run) to whether the run holds the merge; None was a 404,
    /// which stays `?` until the run's commit changes.
    compares: HashMap<(String, String, String), Option<bool>>,
    /// (repository, merge) that reached the last stage: no more questions.
    done: HashSet<(String, String)>,
}

/// How far `merge` of `repo` (`owner/name`) got. `api` gets a `gh api` path.
pub fn deployed(
    stages: &[Stage],
    repo: &str,
    merge: &str,
    cache: &mut Cache,
    now_ms: u64,
    api: &mut dyn FnMut(&str) -> Api,
) -> Deployed {
    if stages.is_empty() {
        return Deployed::default();
    }
    let key = (repo.to_string(), merge.to_string());
    if cache.done.contains(&key) {
        return Deployed::from(stages, &vec![Some(true); stages.len()]);
    }
    let mut has = Vec::new();
    for stage in stages {
        let run_key = (repo.to_string(), stage.workflow.clone());
        let fresh = cache
            .runs
            .get(&run_key)
            .filter(|(at, _)| now_ms.saturating_sub(*at) < RUNS_EVERY_MS)
            .map(|(_, sha)| sha.clone());
        let run = match fresh {
            Some(sha) => Some(sha),
            None => {
                // Pull request runs deploy nothing; a run of the workflow on the default
                // branch or a tag does.
                let path = format!(
                    "repos/{repo}/actions/workflows/{}/runs?status=success&exclude_pull_requests=true&per_page=1",
                    stage.workflow
                );
                match api(&path) {
                    Api::Json(v) => {
                        let sha = v["workflow_runs"][0]["head_sha"]
                            .as_str()
                            .map(str::to_string);
                        cache.runs.insert(run_key, (now_ms, sha.clone()));
                        Some(sha)
                    }
                    // Never the last good answer: this stage is not known now.
                    Api::NotFound | Api::Failed => {
                        cache.runs.remove(&run_key);
                        None
                    }
                }
            }
        };
        has.push(match run {
            None => None,
            // The workflow never succeeded: nothing is on that stage.
            Some(None) => Some(false),
            Some(Some(run)) if run == merge => Some(true),
            Some(Some(run)) => {
                let k = (repo.to_string(), merge.to_string(), run.clone());
                match cache.compares.get(&k) {
                    Some(known) => *known,
                    None => match api(&format!("repos/{repo}/compare/{merge}...{run}")) {
                        Api::Json(v) => {
                            let said = match v["status"].as_str() {
                                Some("ahead" | "identical") => Some(true),
                                Some("behind" | "diverged") => Some(false),
                                _ => None,
                            };
                            if said.is_some() {
                                cache.compares.insert(k, said);
                            }
                            said
                        }
                        Api::NotFound => {
                            cache.compares.insert(k, None);
                            None
                        }
                        Api::Failed => None,
                    },
                }
            }
        });
    }
    if has.last() == Some(&Some(true)) {
        cache.done.insert(key);
    }
    Deployed::from(stages, &has)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn stages() -> Vec<Stage> {
        parse(&json!([
            {"stage": "test", "workflow": "deploy-test.yaml"},
            {"stage": "staging", "workflow": "release-staging.yaml"},
            {"stage": "live", "workflow": "release-live.yaml"},
        ]))
    }

    /// A GitHub that answers from a table and counts what it was asked.
    struct Fake {
        runs: HashMap<&'static str, Option<&'static str>>,
        compares: HashMap<String, &'static str>,
        asked: Vec<String>,
    }

    impl Fake {
        fn new() -> Fake {
            Fake {
                runs: HashMap::new(),
                compares: HashMap::new(),
                asked: Vec::new(),
            }
        }
        fn api(&mut self, path: &str) -> Api {
            self.asked.push(path.to_string());
            if let Some(rest) = path.strip_prefix("repos/owner/shop/actions/workflows/") {
                let file = rest.split('/').next().unwrap();
                return match self.runs.get(file) {
                    Some(Some("fail")) => Api::Failed,
                    Some(Some(sha)) => Api::Json(json!({"workflow_runs": [{"head_sha": sha}]})),
                    Some(None) => Api::Json(json!({"workflow_runs": []})),
                    None => Api::NotFound,
                };
            }
            let pair = path.strip_prefix("repos/owner/shop/compare/").unwrap();
            match self.compares.get(pair) {
                Some(&"404") => Api::NotFound,
                Some(&"fail") => Api::Failed,
                Some(status) => Api::Json(json!({"status": status})),
                None => Api::Failed,
            }
        }
    }

    fn ask(fake: &mut Fake, cache: &mut Cache, now: u64) -> Deployed {
        deployed(&stages(), "owner/shop", "m1", cache, now, &mut |p| {
            fake.api(p)
        })
    }

    #[test]
    fn a_repository_names_its_stages_and_odd_names_are_left_out() {
        assert_eq!(stages().len(), 3);
        assert_eq!(stages()[1].stage, "staging");
        let odd = parse(&json!([
            {"stage": "a b", "workflow": "x.yaml"},
            {"stage": "test", "workflow": "../x"},
            {"stage": "test"},
            {"stage": "ok", "workflow": "x.yml"},
        ]));
        assert_eq!(odd.len(), 1);
        assert!(parse(&json!("nope")).is_empty());
    }

    #[test]
    fn the_badge_word_says_the_furthest_stage_and_what_is_not_known() {
        let s = stages();
        let word = |has: &[Option<bool>]| Deployed::from(&s, has).words();
        let (y, n) = (Some(true), Some(false));
        assert_eq!(word(&[n, n, n]).as_deref(), Some("not deployed"));
        assert_eq!(word(&[y, n, n]).as_deref(), Some("on test"));
        assert_eq!(word(&[y, y, n]).as_deref(), Some("on staging"));
        assert_eq!(word(&[y, y, y]).as_deref(), Some("on live"));
        assert!(Deployed::from(&s, &[y, y, y]).last);
        // A hotfix straight to live: the furthest stage wins.
        assert_eq!(word(&[n, n, y]).as_deref(), Some("on live"));
        // A failed read says so, for the next stage that is not known.
        assert_eq!(
            word(&[y, None, n]).as_deref(),
            Some("on test \u{b7} staging ?")
        );
        assert_eq!(
            word(&[n, None, None]).as_deref(),
            Some("not deployed \u{b7} staging ?")
        );
        // Before the first stage was read: no claim of "not deployed".
        assert_eq!(word(&[None, n, n]).as_deref(), Some("test ?"));
        assert_eq!(
            Deployed::from(&s, &[None, n, n]).short().as_deref(),
            Some("test ?")
        );
        assert_eq!(
            Deployed::from(&s, &[y, y, n]).short().as_deref(),
            Some("on staging")
        );
    }

    #[test]
    fn runs_are_read_once_per_workflow_and_compares_once_per_pair() {
        let mut fake = Fake::new();
        fake.runs.insert("deploy-test.yaml", Some("r1"));
        fake.runs.insert("release-staging.yaml", Some("r0"));
        fake.runs.insert("release-live.yaml", None);
        fake.compares.insert("m1...r1".into(), "ahead");
        fake.compares.insert("m1...r0".into(), "behind");
        let mut cache = Cache::default();
        let d = ask(&mut fake, &mut cache, 0);
        assert_eq!(d.words().as_deref(), Some("on test"));
        assert_eq!(fake.asked.len(), 5, "three runs, two compares");

        // The next poll asks nothing: the runs are fresh and the pairs are known.
        fake.asked.clear();
        assert_eq!(ask(&mut fake, &mut cache, 60_000), d);
        assert!(fake.asked.is_empty(), "{:?}", fake.asked);

        // Later the runs are read again; a new run on staging is compared again.
        fake.runs.insert("release-staging.yaml", Some("r2"));
        fake.compares.insert("m1...r2".into(), "identical");
        let d = ask(&mut fake, &mut cache, RUNS_EVERY_MS + 1);
        assert_eq!(d.words().as_deref(), Some("on staging"));
        assert_eq!(
            fake.asked.len(),
            4,
            "three runs, one new compare: {:?}",
            fake.asked
        );
    }

    #[test]
    fn a_rollback_takes_the_word_back_and_a_404_stays_unknown_until_the_run_changes() {
        let mut fake = Fake::new();
        fake.runs.insert("deploy-test.yaml", Some("r1"));
        fake.runs.insert("release-staging.yaml", Some("r1"));
        fake.runs.insert("release-live.yaml", Some("r9"));
        fake.compares.insert("m1...r1".into(), "ahead");
        fake.compares.insert("m1...r9".into(), "404");
        let mut cache = Cache::default();
        let d = ask(&mut fake, &mut cache, 0);
        assert_eq!(d.words().as_deref(), Some("on staging \u{b7} live ?"));
        // The 404 is not asked again while live's run stays the same.
        fake.asked.clear();
        ask(&mut fake, &mut cache, RUNS_EVERY_MS + 1);
        assert!(
            !fake.asked.iter().any(|p| p.contains("compare")),
            "{:?}",
            fake.asked
        );

        // Staging rolls back to older code: its newer run holds less.
        fake.runs.insert("release-staging.yaml", Some("r0"));
        fake.compares.insert("m1...r0".into(), "behind");
        let d = ask(&mut fake, &mut cache, 2 * RUNS_EVERY_MS + 2);
        assert_eq!(d.words().as_deref(), Some("on test \u{b7} live ?"));
    }

    #[test]
    fn a_failed_read_is_never_the_last_good_answer() {
        let mut fake = Fake::new();
        fake.runs.insert("deploy-test.yaml", Some("m1"));
        fake.runs.insert("release-staging.yaml", Some("m1"));
        fake.runs.insert("release-live.yaml", Some("r0"));
        fake.compares.insert("m1...r0".into(), "behind");
        let mut cache = Cache::default();
        assert_eq!(
            ask(&mut fake, &mut cache, 0).words().as_deref(),
            Some("on staging")
        );
        fake.runs.insert("release-staging.yaml", Some("fail"));
        fake.runs.insert("deploy-test.yaml", Some("fail"));
        let d = ask(&mut fake, &mut cache, RUNS_EVERY_MS + 1);
        assert_eq!(d.words().as_deref(), Some("test ?"));
    }

    #[test]
    fn once_the_last_stage_has_it_nothing_more_is_asked() {
        let mut fake = Fake::new();
        for file in [
            "deploy-test.yaml",
            "release-staging.yaml",
            "release-live.yaml",
        ] {
            fake.runs.insert(file, Some("m1"));
        }
        let mut cache = Cache::default();
        let d = ask(&mut fake, &mut cache, 0);
        assert!(d.last);
        assert_eq!(d.words().as_deref(), Some("on live"));
        fake.asked.clear();
        assert_eq!(ask(&mut fake, &mut cache, 10 * RUNS_EVERY_MS), d);
        assert!(fake.asked.is_empty());
    }
}
