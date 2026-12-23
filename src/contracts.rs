//! Offline contract checks against the production scanner and publication rule.
use super::*;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

const DAY: u64 = 86400;
const START: u64 = 1700000000;
const STAMP: &str = "2026-09-16T00:00:00Z";
fn base() -> Value {
    json!({"schemaVersion":2,"updatedAt":"2026-09-15",
    "openAI":{"primary":"gpt-6-astra","fallbacks":["gpt-5.6-sol"]},
    "claude":{"primary":"claude-opus-5","fallbacks":["claude-opus-4-8"]},
    "grok":{"primary":"grok-4.6","fallbacks":["grok-4.5"]}})
}

struct Sources(PathBuf);
impl Drop for Sources {
    fn drop(&mut self) {
        for file in fs::read_dir(&self.0).unwrap() {
            fs::remove_file(file.unwrap().path()).unwrap();
        }
        fs::remove_dir(&self.0).unwrap();
    }
}
impl Sources {
    fn empty() -> Self {
        static N: AtomicU32 = AtomicU32::new(0);
        let path = env::temp_dir().join(format!(
            "scout-contract-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn file(&self, p: &str, id: Option<&str>) -> PathBuf {
        self.0.join(docs::path(p, id).unwrap().replace('/', "_"))
    }
    fn put(&self, p: &str, id: Option<&str>, s: &str) {
        fs::write(self.file(p, id), s).unwrap()
    }
    fn openai(&self, id: &str) {
        self.put("openAI",None,&format!("If you're not sure where to start, use [Flagship](/api/docs/models/{id}), our flagship model.\n- [Flagship](/api/docs/models/{id}.md)"));
        self.put("openAI",Some(id),&format!("Model ID: `{id}`\n- Input modalities: text, image\n| Chat Completions | `v1/chat/completions` | Supported |\n- streaming\nreasoning.effort supports `low`"));
    }
    fn new() -> Self {
        let s = Self::empty();
        s.openai("gpt-6-astra");
        s.put("claude",None,"If you're unsure which model to use, start with [Claude](https://platform.claude.com/docs/en/models/opus-5/overview)\n| Claude API ID | `claude-opus-5` |");
        s.put("claude",Some("claude-opus-5"),"| Claude API | `claude-opus-5` |\n| Input → output | Text and images → text |\nDisabling thinking requires effort `high` or below.");
        s.put(
            "grok",
            None,
            "Chat: [Grok](/developers/models/grok-4.6)\n| grok-4.6 | chat |",
        );
        s.put("grok",Some("grok-4.6"),"- **Model name:** `grok-4.6`\n- **Modalities:** text, image → text\n- **Reasoning efforts (supported):** `low`, `high`");
        s.put(
            "google",
            None,
            "Start with `gemini-example` for tasks\n*Model ID* **`gemini-example`**",
        );
        s.put(
            "google",
            Some("gemini-example"),
            "*Model code* **gemini-example**\n*Modalities* **Text, Image, Audio**",
        );
        s
    }
    fn evaluate(&self, last: &Value, proof: &Value, epoch: u64) -> (Value, Value) {
        let (mut next, mut report) = scan(&self.0, base(), proof, STAMP).unwrap();
        publication::reconcile(&base(), &mut next, &mut report, last, proof, epoch);
        (next, report)
    }
    fn first(&self) -> Value {
        let (policy, report) = self.evaluate(&Value::Null, &json!({}), START);
        assert_eq!(policy, base());
        report
    }
}
fn comparison(first: &Value) -> Value {
    let obs = &first["providers"]["openAI"];
    json!({"openAI":{"provider":"openAI","baseline":"gpt-6-astra","candidate":obs["recommended"],
        "digest":obs["evidenceSHA256"],"firstSeenEpoch":obs["firstSeenEpoch"],
        "text":true,"image":true,"streaming":true,"recovery":true,
        "baselineQuality":5,"candidateQuality":5,"baselineMs":100,"candidateMs":95,
        "baselineCost":8,"candidateCost":7}})
}

#[test]
fn fresh_health_does_not_claim_inference() {
    let report = Sources::new().first();
    assert_eq!(report["health"], "ok", "{report}");
    assert_eq!(report["liveAPITested"], false);
    assert_eq!(report["checkedAt"], STAMP);
    assert_eq!(report["lastSuccessfulCheckAt"], STAMP);
    assert_eq!(report["providers"]["google"]["state"], "discovery-only");
}
#[test]
fn stable_second_observation_and_evidence_required() {
    let s = Sources::new();
    s.openai("gpt-7-astra");
    let first = s.first();
    let proof = comparison(&first);
    assert_eq!(s.evaluate(&first, &proof, START).0, base());
    assert_eq!(s.evaluate(&first, &json!({}), START + 7 * DAY).0, base());
    let (next, report) = s.evaluate(&first, &proof, START + 7 * DAY);
    assert_eq!(next["openAI"]["primary"], "gpt-7-astra");
    assert_eq!(next["openAI"]["fallbacks"][0], "gpt-6-astra");
    assert_eq!(report["providers"]["openAI"]["state"], "promoted");
}
#[test]
fn malformed_document_names_the_held_provider() {
    let s = Sources::new();
    s.put("grok", None, "unavailable");
    let report = s.first();
    let grok = &report["providers"]["grok"];
    assert_eq!(report["health"], "degraded");
    assert_eq!(grok["retained"], "grok-4.6");
    assert_eq!(grok["reason"], "missing-field");
}
#[test]
fn broken_source_blocks_partial_publication() {
    let s = Sources::new();
    s.openai("gpt-7-astra");
    let first = s.first();
    s.put("claude", None, "unavailable");
    let (next, report) = s.evaluate(&first, &comparison(&first), START + 7 * DAY);
    assert_eq!(next, base());
    assert_eq!(report["providers"]["openAI"]["state"], "publication-held");
}
#[test]
fn missing_capability_holds() {
    let s = Sources::new();
    let file = s.file("openAI", Some("gpt-6-astra"));
    let text = fs::read_to_string(&file).unwrap();
    fs::write(file, text.replace("Supported", "Not supported")).unwrap();
    assert_eq!(
        s.first()["providers"]["openAI"]["reason"],
        "request-profile-unproven"
    );
}
#[test]
fn higher_number_cannot_override_explicit_recommendation() {
    let s = Sources::new();
    s.put(
        "grok",
        None,
        "Chat: [Grok](/developers/models/grok-4.6)\n| grok-4.6 | chat |\n| grok-99 | other |",
    );
    assert_eq!(s.first()["providers"]["grok"]["recommended"], "grok-4.6");
}
#[test]
fn preview_smaller_and_aliases_are_held() {
    let s = Sources::new();
    for id in ["gpt-7-preview", "gpt-7-mini", "gpt-7-latest"] {
        s.openai(id);
        assert_eq!(
            s.first()["providers"]["openAI"]["reason"],
            "unsupported-tier"
        );
    }
}
#[test]
fn duplicated_recommendation_is_ambiguous() {
    let s = Sources::new();
    let path = s.file("openAI", None);
    let text = fs::read_to_string(&path).unwrap();
    fs::write(path, format!("{text}\n{text}")).unwrap();
    assert_eq!(
        s.first()["providers"]["openAI"]["reason"],
        "ambiguous-field"
    );
}
#[test]
fn paid_endpoints_and_redirects_have_no_route() {
    for url in [
        "https://api.openai.com/v1/models",
        "https://api.anthropic.com/v1/messages",
        "https://api.x.ai/v1/chat/completions",
        "http://docs.x.ai/developers/models",
        "https://evil.test/models",
        "https://user:pass@docs.x.ai/developers/models",
    ] {
        assert!(docs::path(url, None).is_err());
        assert!(docs::path("openAI", Some(&format!("gpt-{url}"))).is_err());
    }
}
#[test]
fn missing_sources_cannot_count_as_no_updates() {
    let report = Sources::empty().first();
    assert_eq!(report["health"], "degraded");
    for row in report["providers"].as_object().unwrap().values() {
        assert_eq!(row["reason"], "missing-overview");
    }
}
#[test]
fn changed_recommendation_starts_a_new_observation() {
    let s = Sources::new();
    s.openai("gpt-7-astra");
    let first = s.first();
    s.openai("gpt-8-astra");
    let (next, report) = s.evaluate(&first, &json!({}), START + 7 * DAY);
    assert_eq!(next, base());
    assert_eq!(
        report["providers"]["openAI"]["firstSeenEpoch"],
        START + 7 * DAY
    );
    assert_eq!(
        report["providers"]["openAI"]["state"],
        "awaiting-comparison"
    );
}
#[test]
fn fetcher_has_no_credentials_or_inference_route() {
    let source = include_str!("docs.rs");
    for forbidden in [
        "Authorization",
        "api.openai.com",
        "api.anthropic.com",
        "api.x.ai",
        "generativelanguage.googleapis.com",
        "probe_body",
        "--location",
        "--data",
        "env::var",
    ] {
        assert!(!source.contains(forbidden), "{forbidden}");
    }
    assert!(source.contains(".env_clear()"));
}
#[test]
fn bad_schema_and_cross_provider_models_rejected() {
    let mut bad = base();
    bad["schemaVersion"] = json!(3);
    assert!(!decision::valid(&bad));
    for (provider, _) in decision::ACTIVE {
        let mut bad = base();
        bad[provider]["primary"] = json!(if provider == "grok" {
            "gpt-6-astra"
        } else {
            "grok-4.6"
        });
        assert!(!decision::valid(&bad));
    }
}

#[test]
fn google_outage_is_visible_but_does_not_veto_proven_active_models() {
    let s = Sources::new();
    s.openai("gpt-7-astra");
    let first = s.first();
    s.put("google", None, "unavailable");
    let (next, report) = s.evaluate(&first, &comparison(&first), START + 7 * DAY);
    assert_eq!(
        report["providers"]["google"]["state"],
        "discovery-unavailable"
    );
    assert_eq!(report["providers"]["google"]["reason"], "missing-field");
    assert_eq!(report["health"], "ok");
    assert_eq!(next["openAI"]["primary"], "gpt-7-astra");
    assert!(next.get("google").is_none());
}

#[test]
fn google_matches_modalities_only_within_the_selected_model() {
    let s = Sources::new();
    s.put(
        "google",
        None,
        "Start with `gemini-helium` for tasks\n*   *Model ID* `gemini-helium`",
    );
    let detail="*   *Model code* `gemini-helium`\n*   *Context* **1M**\n*   *Modalities* **Text, Image, Video**\n\n*   *Model code* `gemini-other`\n*   *Modalities* **Text, Image, Audio**";
    s.put("google", Some("gemini-helium"), detail);
    assert_eq!(s.first()["providers"]["google"]["state"], "discovery-only");
    for bad in [
        detail.replace("Text, Image, Video", "Text"),
        format!("{detail}\n{detail}"),
        detail.replace("helium", "helium-extra"),
    ] {
        s.put("google", Some("gemini-helium"), &bad);
        assert_eq!(
            s.first()["providers"]["google"]["state"],
            "discovery-unavailable"
        );
    }
}

#[test]
fn opus_56_needs_reviewed_adapter_before_promotion() {
    let s = Sources::new();
    s.put("claude",None,"If you're unsure which model to use, start with [Claude](https://platform.claude.com/docs/en/models/opus-5-6/overview)\n| Claude API ID | `claude-opus-5-6` |");
    s.put("claude",Some("claude-opus-5-6"),"| Claude API | `claude-opus-5-6` |\n| Input → output | Text and images → text |\n| [Thinking](https://platform.claude.com/docs/en/build-with-claude/thinking) | Adaptive (always on) |");
    let first = s.first();
    assert_eq!(first["providers"]["claude"]["state"], "awaiting-comparison");
    let mut proof = json!({"claude":{"provider":"claude","candidate":"claude-opus-5-6","baseline":"claude-opus-5","digest":first["providers"]["claude"]["evidenceSHA256"],"firstSeenEpoch":START,"text":true,"image":true,"streaming":true,"recovery":true,"baselineQuality":1,"candidateQuality":2,"baselineMs":100,"candidateMs":95,"baselineCost":8,"candidateCost":7}});
    assert_eq!(s.evaluate(&first, &proof, START + 7 * DAY).0, base());
    proof["claude"]["adaptiveThinkingClientVerified"] = json!(true);
    assert_eq!(
        s.evaluate(&first, &proof, START + 7 * DAY).0["claude"]["primary"],
        "claude-opus-5-6"
    );
}
