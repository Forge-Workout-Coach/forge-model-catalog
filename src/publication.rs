//! Discovery stays fast. Publishing preserves the existing six-day observation
//! window and atomic catalog, and also requires a reviewed comparison.
use crate::decision;
use serde_json::{json, Value};
use std::path::Path;
use std::{fs, io::Write};

const STABILITY: u64 = 6 * 86400;

pub fn reconcile(
    old: &Value,
    next: &mut Value,
    report: &mut Value,
    last: &Value,
    proofs: &Value,
    now: u64,
) {
    for (key, _) in decision::ACTIVE {
        let prev = &last["providers"][key];
        let row = &mut report["providers"][key];
        if !matches!(
            row["state"].as_str(),
            Some("candidate" | "awaiting-comparison")
        ) {
            continue;
        }
        let continuous = prev["recommended"] == row["recommended"]
            && prev["retained"] == old[key]["primary"]
            && (matches!(
                prev["state"].as_str(),
                Some("awaiting-comparison" | "observing" | "publication-held")
            ) || (prev["state"] == "held"
                && prev["reason"] == "comparison-from-another-observation"));
        let first = prev["firstSeenEpoch"]
            .as_u64()
            .filter(|&t| continuous && t <= now)
            .unwrap_or(now);
        row["firstSeenEpoch"] = json!(first);
        row["retained"] = old[key]["primary"].clone();
        if row["state"] == "candidate" {
            row["state"] = json!("promoted");
            if proofs[key]["firstSeenEpoch"].as_u64() != Some(first) {
                row["state"] = json!("held");
                row["reason"] = json!("comparison-from-another-observation");
                report["health"] = json!("degraded");
            } else if now - first < STABILITY {
                row["state"] = json!("observing");
                next[key] = old[key].clone();
            }
        }
    }
    let healthy = report["health"] == "ok";
    report["lastSuccessfulCheckAt"] = if healthy {
        report["checkedAt"].clone()
    } else {
        last["lastSuccessfulCheckAt"].clone()
    };
    for (key, _) in decision::ACTIVE {
        let row = &mut report["providers"][key];
        if row["state"] == "promoted" {
            if healthy {
                row.as_object_mut().unwrap().remove("retained");
            } else {
                row["state"] = json!("publication-held");
            }
        }
    }
    if !healthy || decision::ACTIVE.iter().all(|(k, _)| next[*k] == old[*k]) {
        *next = old.clone();
    }
}

pub fn changed(report: &Value, last: &Value) -> bool {
    let day = |v: &Value| {
        v["checkedAt"]
            .as_str()
            .and_then(|s| s.get(..10))
            .map(str::to_owned)
    };
    report["providers"] != last["providers"]
        || report["health"] != last["health"]
        || day(report) != day(last)
}

pub fn save(path: &Path, value: &Value) -> Result<(), &'static str> {
    let temp = path.with_extension(format!("tmp-{}", std::process::id()));
    let mut file = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&temp)
        .map_err(|_| "stage-output")?;
    let result = writeln!(file, "{value:#}")
        .and_then(|_| file.sync_all())
        .and_then(|_| fs::rename(&temp, path));
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result.map_err(|_| "publish-output")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_complete_stable_observations_can_publish() {
        let old = json!({"grok":{"primary":"grok-old"},"updatedAt":"old"});
        let candidate = json!({"grok":{"primary":"grok-next"},"updatedAt":"new"});
        let past = json!({"providers":{"grok":{"state":"awaiting-comparison","recommended":"grok-next","firstSeenEpoch":100,"retained":"grok-old"}}});
        let proof = json!({"grok":{"firstSeenEpoch":100}});
        for (now, health, history, state) in [
            (100 + STABILITY - 1, "ok", &past, "observing"),
            (100 + STABILITY, "ok", &past, "promoted"),
            (100 + STABILITY, "degraded", &past, "publication-held"),
            (100 + STABILITY, "ok", &Value::Null, "held"),
            (99, "ok", &past, "held"),
        ] {
            let mut next = candidate.clone();
            let mut report = json!({"health":health,"providers":{"grok":{"state":"candidate","recommended":"grok-next"}}});
            reconcile(&old, &mut next, &mut report, history, &proof, now);
            assert_eq!(report["providers"]["grok"]["state"], state);
            assert_eq!(
                &next,
                if state == "promoted" {
                    &candidate
                } else {
                    &old
                }
            );
        }
    }
    #[test]
    fn stale_comparison_restarts_once_then_accepts_new_evidence() {
        let old = json!({"grok":{"primary":"old"}});
        let mut last = json!({"providers":{"grok":{"state":"held","reason":"timeout","retained":"old","recommended":"new","firstSeenEpoch":1}}});
        for (now, proof, state) in [
            (100, 1, "held"),
            (200, 1, "held"),
            (300, 100, "observing"),
            (100 + STABILITY, 100, "promoted"),
        ] {
            let mut report = json!({"health":"ok","providers":{"grok":{"state":"candidate","recommended":"new"}}});
            let mut next = json!({"grok":{"primary":"new"}});
            reconcile(
                &old,
                &mut next,
                &mut report,
                &last,
                &json!({"grok":{"firstSeenEpoch":proof}}),
                now,
            );
            assert_eq!(report["providers"]["grok"]["firstSeenEpoch"], 100);
            assert_eq!(report["providers"]["grok"]["state"], state);
            assert_eq!(next == old, state != "promoted");
            last = report;
        }
    }
    #[test]
    fn no_quarter_hour_commit_spam() {
        let prev = json!({"checkedAt":"2026-09-03T01:00:00Z","health":"ok"});
        let mut check = prev.clone();
        check["checkedAt"] = json!("2026-09-03T01:15:00Z");
        assert!(!changed(&check, &prev));
        check["checkedAt"] = json!("2026-09-04T01:15:00Z");
        assert!(changed(&check, &prev));
        check["checkedAt"] = prev["checkedAt"].clone();
        check["health"] = json!("degraded");
        assert!(changed(&check, &prev));
    }
}
