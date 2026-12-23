use serde_json::{json, Value};
use std::collections::BTreeSet;

pub const ACTIVE: [(&str, &str); 3] =
    [("openAI", "gpt-"), ("claude", "claude-"), ("grok", "grok-")];
const LADDER: usize = 4;
// Accept the shipped date and UTC timestamps produced by this workflow.
fn timestamp(s: &str) -> bool {
    if !s.is_ascii() || !matches!(s.len(), 10 | 20) {
        return false;
    }
    let Ok(re) = regex::Regex::new(
        r"^[0-9]{4}-[0-9]{2}-[0-9]{2}(T(?:[01][0-9]|2[0-3]):[0-5][0-9]:[0-5][0-9]Z)?$",
    ) else {
        return false;
    };
    if !re.is_match(s) {
        return false;
    }
    let year = s[0..4].parse::<u32>().unwrap();
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let max = match &s[5..7] {
        "02" => 28 + u8::from(leap),
        "04" | "06" | "09" | "11" => 30,
        "01" | "03" | "05" | "07" | "08" | "10" | "12" => 31,
        _ => return false,
    };
    year != 0 && (1..=max).contains(&s[8..10].parse::<u8>().unwrap())
}

pub fn valid(c: &Value) -> bool {
    if c["schemaVersion"] != 2
        || !c["updatedAt"].as_str().is_some_and(timestamp)
        || !c.as_object().is_some_and(|m| m.len() == ACTIVE.len() + 2)
    {
        return false;
    }
    ACTIVE.iter().all(|(name, prefix)| {
        let row = &c[*name];
        if !row.as_object().is_some_and(|m| {
            m.keys()
                .all(|k| matches!(k.as_str(), "primary" | "fallbacks"))
        }) {
            return false;
        }
        let mut seen = BTreeSet::new();
        let fallbacks = match row.get("fallbacks") {
            None => &[][..],
            Some(Value::Array(a)) => a,
            _ => return false,
        };
        fallbacks.len() < LADDER
            && std::iter::once(&row["primary"]).chain(fallbacks).all(|v| {
                v.as_str().is_some_and(|s| {
                    s.starts_with(prefix)
                        && s.len() > prefix.len()
                        && s.len() <= 128
                        && s.bytes().all(|b| {
                            b.is_ascii_lowercase() || b.is_ascii_digit() || b"-._".contains(&b)
                        })
                        && seen.insert(s)
                })
            })
    })
}

// Only artifacts reviewed in the trusted catalog repository count. A scraped page
// cannot report a benchmark, add an endpoint, or make a promotion decision.
pub fn decide(
    old: &Value,
    p: &str,
    id: &str,
    digest: &str,
    proof: &Value,
) -> Result<Value, &'static str> {
    let mut history = old["fallbacks"].as_array().cloned().unwrap_or_default();
    if history.iter().any(|x| x == id) {
        return Err("recommendation-is-fallback");
    }
    if proof.is_null() {
        return Err("awaiting-comparison");
    }
    if proof["provider"] != p
        || proof["baseline"] != old["primary"]
        || proof["candidate"] != id
        || proof["digest"] != digest
    {
        return Err("stale-comparison");
    }
    if p == "claude" && id == "claude-opus-5-6" && proof["adaptiveThinkingClientVerified"] != true {
        return Err("adaptive-client-unverified");
    }
    for field in ["streaming", "text", "image", "recovery"] {
        if proof[field] != true {
            return Err("compatibility-unproven");
        }
    }
    for metric in ["Quality", "Ms", "Cost"] {
        let prev = proof[format!("baseline{metric}")]
            .as_u64()
            .ok_or("no-baseline")?;
        let next = proof[format!("candidate{metric}")]
            .as_u64()
            .ok_or("no-measurement")?;
        if (metric != "Cost" && (prev == 0 || next == 0))
            || if metric == "Quality" {
                next < prev
            } else {
                next > prev
            }
        {
            return Err("regression");
        }
    }
    history.insert(0, old["primary"].clone());
    history.truncate(LADDER - 1);
    Ok(json!({"primary":id,"fallbacks":history}))
}
#[cfg(test)]
mod tests {
    use super::*;
    fn ladder() -> Value {
        json!({"primary":"gpt-old","fallbacks":["gpt-older","gpt-base","gpt-first"]})
    }
    fn proof() -> Value {
        json!({"provider":"openAI","baseline":"gpt-old","candidate":"gpt-next","digest":"doc","baselineQuality":1,"candidateQuality":2,"baselineMs":700,"candidateMs":600,"baselineCost":4,"candidateCost":3,"streaming":true,"image":true,"text":true,"recovery":true})
    }
    #[test]
    fn evidence_is_bound_to_provider_pair_profile_and_comparison() {
        let old = ladder();
        for field in [
            "provider",
            "baseline",
            "candidate",
            "digest",
            "streaming",
            "text",
            "image",
            "recovery",
            "candidateMs",
            "baselineMs",
            "baselineCost",
            "candidateCost",
            "baselineQuality",
            "candidateQuality",
        ] {
            let mut bad = proof();
            bad[field] = Value::Null;
            assert!(decide(&old, "openAI", "gpt-next", "doc", &bad).is_err());
        }
        for (field, value) in [
            ("candidateMs", 701),
            ("candidateQuality", 0),
            ("candidateCost", 5),
        ] {
            let mut bad = proof();
            bad[field] = json!(value);
            assert!(decide(&old, "openAI", "gpt-next", "doc", &bad).is_err());
        }
        assert!(decide(&old, "openAI", "gpt-next", "other", &proof()).is_err());
        assert!(decide(&old, "openAI", "gpt-older", "doc", &proof()).is_err());
        assert_eq!(
            decide(&old, "openAI", "gpt-next", "doc", &proof()).unwrap(),
            json!({"primary":"gpt-next","fallbacks":["gpt-old","gpt-older","gpt-base"]})
        );
    }
    #[test]
    fn catalog_rejects_bad_ids_and_leaks() {
        let mut c: Value =
            serde_json::from_str(include_str!("../cloud_model_policy.json")).unwrap();
        assert!(valid(&c));
        for bad in [
            json!({"primary":"grok-test"}),
            json!({"primary":"gpt-a","fallbacks":["gpt-a"]}),
            json!({"primary":"gpt-a","url":"elsewhere"}),
            json!({"primary":"gpt-a@host"}),
        ] {
            c["openAI"] = bad;
            assert!(!valid(&c));
        }
    }
}

#[test]
fn malformed_date_never_becomes_a_healthy_catalog() {
    let mut c: Value = serde_json::from_str(include_str!("../cloud_model_policy.json")).unwrap();
    for date in [
        "",
        "2026-13-05",
        "2026-02-29",
        "2026-04-31",
        "2026-11-04T25:00:00Z",
        "in the future",
    ] {
        c["updatedAt"] = json!(date);
        assert!(!valid(&c), "{date}");
    }
    c["updatedAt"] = json!("2028-02-29T23:59:59Z");
    assert!(valid(&c));
}
