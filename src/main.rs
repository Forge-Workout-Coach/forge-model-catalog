#![forbid(unsafe_code)]
#[cfg(test)]
mod contracts;
mod decision;
mod docs;
mod publication;
use serde_json::{json, Value};
use std::{
    env, fs,
    path::Path,
    process::{Command, ExitCode},
    time::Instant,
};

fn head() -> String {
    std::env::var("GITHUB_SHA")
        .ok()
        .filter(|s| s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .unwrap_or_else(|| "local".into())
}

fn decide(
    provider: &str,
    row: &mut Value,
    policy: &mut Value,
    proofs: &Value,
) -> Result<(), &'static str> {
    if provider == "google" {
        row["state"] = json!("discovery-only");
        return Ok(());
    }
    let id = row["recommended"].as_str().ok_or("missing-model")?;
    if policy[provider]["primary"] == id {
        row["state"] = json!("unchanged");
        return Ok(());
    }
    let digest = row["evidenceSHA256"].as_str().ok_or("missing-hash")?;
    match decision::decide(&policy[provider], provider, id, digest, &proofs[provider]) {
        Ok(next) => {
            policy[provider] = next;
            row["state"] = json!("candidate");
        }
        Err("awaiting-comparison") => row["state"] = json!("awaiting-comparison"),
        Err(e) => return Err(e),
    }
    Ok(())
}

fn scan(
    dir: &Path,
    mut policy: Value,
    proofs: &Value,
    now: &str,
) -> Result<(Value, Value), &'static str> {
    if !decision::valid(&policy) {
        return Err("invalid-input-catalog");
    }
    let original = policy.clone();
    let mut report = json!({"checkedAt":now,"health":"ok","validation":"official_documentation_and_offline_evidence","liveAPITested":false,"providers":{}});
    for p in ["openAI", "claude", "grok", "google"] {
        let start = Instant::now();
        let mut row = json!({"source":format!("https://{}",docs::path(p,None)?)});
        let outcome = docs::check(dir, p).and_then(|obs| {
            row["listed"] = json!(obs.listed);
            row["recommended"] = json!(obs.recommended);
            row["evidenceSHA256"] = json!(obs.digest);
            row["detail"] = json!(format!(
                "https://{}",
                docs::path(p, Some(&obs.recommended))?
            ));
            if !obs.missing.is_empty() {
                row["missingRequirements"] = json!(obs.missing);
            }
            if let Some(reason) = obs.hold {
                return Err(reason);
            }
            decide(p, &mut row, &mut policy, proofs)
        });
        if let Err(reason) = outcome {
            row["reason"] = json!(reason);
            if p == "google" {
                row["state"] = json!("discovery-unavailable");
                eprintln!("::warning::Google discovery unavailable ({reason})");
            } else {
                row["state"] = json!("held");
                row["retained"] = original[p]["primary"].clone();
                report["health"] = json!("degraded");
            }
        }
        eprintln!(
            "{} step=discovery head={} provider={p} elapsed_ms={} result={} cause={}",
            if outcome.is_ok() { "status:" } else { "ALERT" },
            head(),
            start.elapsed().as_millis(),
            row["state"],
            outcome.err().unwrap_or("-")
        );
        report["providers"][p] = row;
    }
    if policy != original {
        policy["updatedAt"] = json!(now);
    }
    if !decision::valid(&policy) {
        return Err("invalid-candidate");
    }
    Ok((policy, report))
}
fn read(path: &Path) -> Result<Value, &'static str> {
    serde_json::from_slice(&fs::read(path).map_err(|_| "missing-file")?).map_err(|_| "invalid-json")
}
fn run() -> Result<(), &'static str> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let (dir, catalog, proofs, status, publish) = match args.as_slice() {
        [dir, catalog, proofs, status] => (dir, catalog, proofs, status, false),
        [mode, dir, catalog, proofs, status] if mode == "--publish" => {
            (dir, catalog, proofs, status, true)
        }
        _ => return Err("usage: catalog-scout [--publish] --live|DOCS CATALOG COMPARISONS STATUS"),
    };
    if publish && dir != "--live" {
        return Err("cannot-publish-replay");
    }
    let date = Command::new("/bin/date")
        .args(["-u", "+%Y-%m-%dT%H:%M:%SZ"])
        .output()
        .map_err(|_| "clock")?;
    let now = std::str::from_utf8(&date.stdout)
        .map_err(|_| "clock")?
        .trim();
    let epoch = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| "clock")?
        .as_secs();
    if !date.status.success() || now.len() != 20 {
        return Err("clock");
    }
    let old = read(Path::new(catalog))?;
    let evidence = read(Path::new(proofs))?;
    if !evidence.as_object().is_some_and(|m| {
        m.iter()
            .all(|(p, v)| decision::ACTIVE.iter().any(|(k, _)| k == p) && v.is_object())
    }) {
        return Err("invalid-comparisons");
    }
    let last = read(Path::new(status))?;
    let (mut policy, mut report) = scan(Path::new(dir), old.clone(), &evidence, now)?;
    publication::reconcile(&old, &mut policy, &mut report, &last, &evidence, epoch);
    if publish {
        if policy != old {
            publication::save(Path::new(catalog), &policy)?;
        }
        if publication::changed(&report, &last) || policy != old {
            publication::save(Path::new(status), &report)?;
        }
    }
    println!("{}", json!({"policy":policy,"report":report}));
    Ok(())
}
fn main() -> ExitCode {
    let start = Instant::now();
    let result = run();
    let step = format!(
        "step=catalog head={} elapsed_ms={}",
        head(),
        start.elapsed().as_millis()
    );
    match result {
        Ok(()) => {
            eprintln!("status: {step} result=complete");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("ALERT {step} cause={e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod integration {
    use super::*;

    #[test]
    fn model_can_be_discovered_during_an_outage_but_cannot_ship() {
        let dir = std::env::temp_dir().join(format!("scout-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let write = |name: &str, id: Option<&str>, body: &str| {
            let file = docs::path(name, id).unwrap().replace('/', "_");
            fs::write(dir.join(file), body).unwrap();
        };
        write(
            "grok",
            None,
            "Chat: [Model](/developers/models/grok-new)\n| grok-new | info |",
        );
        write("grok",Some("grok-new"),"- **Model name:** `grok-new`\n- **Modalities:** text, image → text\n- **Reasoning efforts (supported):** `low`");
        write(
            "google",
            None,
            "Start with `gemini-new` for tasks\n*Model ID* **`gemini-new`**",
        );
        write(
            "google",
            Some("gemini-new"),
            "*Model code* **gemini-new**\n*Modalities* **Text, Image, Audio**",
        );
        let old: Value = serde_json::from_str(include_str!("../cloud_model_policy.json")).unwrap();
        let (mut unchanged, mut last) = scan(&dir, old.clone(), &json!({}), "2026-09-03").unwrap();
        publication::reconcile(&old, &mut unchanged, &mut last, &Value::Null, &json!({}), 1);
        assert_eq!(old, unchanged);
        let rows = &last["providers"];
        assert_eq!(rows["openAI"]["reason"], "missing-overview");
        assert_eq!(rows["google"]["state"], "discovery-only");
        assert_eq!(rows["grok"]["state"], "awaiting-comparison");
        let proof = json!({"grok":{"candidate":"grok-new","provider":"grok","baseline":old["grok"]["primary"],"digest":rows["grok"]["evidenceSHA256"],"streaming":true,"image":true,"text":true,"recovery":true,"baselineQuality":4,"candidateQuality":5,"baselineCost":0,"candidateCost":0,"candidateMs":2,"baselineMs":3,"firstSeenEpoch":1}});
        let (mut candidate, mut report) = scan(&dir, old.clone(), &proof, "2026-09-11").unwrap();
        publication::reconcile(&old, &mut candidate, &mut report, &last, &proof, 700000);
        assert_eq!(report["providers"]["grok"]["state"], "publication-held");
        assert_eq!(candidate, old);
        assert_eq!(report["liveAPITested"], false);
        for file in fs::read_dir(&dir).unwrap() {
            fs::remove_file(file.unwrap().path()).unwrap();
        }
        fs::remove_dir(&dir).unwrap();
    }
}
