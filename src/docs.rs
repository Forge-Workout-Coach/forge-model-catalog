//! Official public documentation, live or saved. Never publishes a provider or calls inference.
use regex::Regex;
use std::{fs, path::Path};
type Result<T> = std::result::Result<T, &'static str>;

fn one<'a>(pattern: &str, doc: &'a str) -> Result<&'a str> {
    let re = Regex::new(pattern).map_err(|_| "invalid-rule")?;
    let mut found = re.captures_iter(doc);
    let value = found.next().and_then(|c| c.get(1)).ok_or("missing-field")?;
    if found.next().is_some() {
        return Err("ambiguous-field");
    }
    Ok(value.as_str())
}
fn candidate(provider: &str, overview: &str) -> Result<String> {
    let overview = overview.replace('’', "'");
    let id=match provider {
        "google"=>one(r"Start with \x60(gemini-[a-z0-9.-]+)\x60 for ",&overview)?.to_owned(),
        "openAI"=>one(r"(?m)^If you're not sure where to start, use \[[^\]\n]+\]\(/api/docs/models/(gpt-[a-z0-9.-]+)\), our flagship\b",&overview)?.to_owned(),
        "claude"=>format!("claude-{}",one(r"(?m)^If you're unsure which model to use, start with \[[^\]\n]+\]\(https://platform\.claude\.com/docs/en/models/([a-z0-9-]+)/overview\)",&overview)?),
        "grok"=>one(r"(?m)^Chat: +\[[^\]\n]+\]\(/developers/models/(grok-[a-z0-9.-]+)\) *$",&overview)?.to_owned(),
        _=>return Err("unknown-provider")
    };
    if id.len() > 128
        || id.contains("..")
        || id.split('-').any(|x| {
            matches!(
                x,
                "" | "preview" | "experimental" | "beta" | "mini" | "nano" | "latest"
            )
        })
    {
        return Err("unsupported-tier");
    }
    Ok(id)
}
#[cfg(test)]
fn profile(provider: &str, id: &str, overview: &str, detail: &str) -> Result<()> {
    check_profile(provider, id, overview, detail, &mut Vec::new())
}
fn check_profile(
    provider: &str,
    id: &str,
    overview: &str,
    detail: &str,
    missing: &mut Vec<&'static str>,
) -> Result<()> {
    let (found, requirements): (&str, &[(&str, &str)]) = match provider {
        "google" => {
            // AI Studio uses both bold and code markup. A modality in the next
            // model's card must never qualify the selected model.
            let marker = Regex::new(r"(?m)^[ \t]*(?:\*[ \t]+)?\*Model code\* ").unwrap();
            let mut hits = marker.split(detail).skip(1).filter(|card| {
                let line = card.lines().next().unwrap_or("").trim();
                line == format!("**{id}**") || line == format!("\x60{id}\x60")
            });
            let card = hits.next().ok_or("id-mismatch")?;
            let mut modes = card
                .lines()
                .skip(1)
                .take_while(|line| !line.trim().is_empty() && !line.contains("{% /section %}"))
                .filter_map(|line| {
                    line.trim()
                        .trim_start_matches("*   ")
                        .strip_prefix("*Modalities* **")
                });
            if hits.next().is_some()
                || !modes
                    .next()
                    .is_some_and(|m| m.starts_with("Text, Image,") && m.ends_with("**"))
                || modes.next().is_some()
            {
                return Err("request-profile-unproven");
            }
            return Ok(());
        }
        "openAI" => (
            one(r"(?m)^Model ID: *\x60([a-z0-9.-]+)\x60 *$", detail)?,
            &[
                (
                    "text_and_image_input",
                    r"(?m)^- Input modalities: text, image(?:, audio)? *$",
                ),
                (
                    "chat_completions",
                    r"(?m)^\| Chat Completions \| \x60v1/chat/completions\x60 \| Supported \| *$",
                ),
                ("streaming", r"(?m)^- streaming *$"),
                (
                    "low_reasoning_effort",
                    r"(?m)^(?:For a fixed \[reasoning effort\]\(/api/docs/guides/reasoning#reasoning-effort\), choose |reasoning\.effort supports )\x60low\x60",
                ),
            ],
        ),
        "grok" => (
            one(
                r"(?m)^- \*\*Model name:\*\* \x60([a-z0-9.-]+)\x60 *$",
                detail,
            )?,
            &[
                (
                    "text_and_image_input",
                    r"(?m)^- \*\*Modalities:\*\* text, image → text *$",
                ),
                (
                    "low_reasoning_effort",
                    r"(?m)^- \*\*Reasoning efforts \(supported\):\*\* \x60low\x60",
                ),
            ],
        ),
        "claude" => {
            let actual = one(r"(?m)^\| Claude API \| \x60([a-z0-9-]+)\x60 \| *$", detail)?;
            if actual != id || !overview.contains(&format!("\x60{id}\x60")) {
                return Err("id-mismatch");
            }
            if id == "claude-opus-5-6" {
                let thinking = one(
                    r"(?m)^\| \[Thinking\]\(https://platform\.claude\.com/docs/en/build-with-claude/thinking\) \| ([^|\n]+) \| *$",
                    detail,
                )?;
                if thinking != "Adaptive (always on)"
                    || !detail
                        .lines()
                        .any(|l| l.trim() == "| Input → output | Text and images → text |")
                {
                    missing.push("adaptive_text_and_image");
                    return Err("request-profile-unproven");
                }
                return Ok(());
            }
            if detail.contains("Adaptive (always on)")
                || detail.contains("Adaptive thinking is always on")
            {
                missing.push("thinking_disabled_at_low_effort");
                return Err("app-disables-required-thinking");
            }
            (
                actual,
                &[
                    (
                        "text_and_image_input",
                        r"(?m)^\| Input → output \| Text and images → text \| *$",
                    ),
                    (
                        "thinking_disabled_at_low_effort",
                        r"(?i)(?:thinking can be disabled only at effort|Disabling thinking requires effort) \x60high\x60 or below",
                    ),
                ],
            )
        }
        _ => return Err("unknown-provider"),
    };
    if found != id {
        return Err("id-mismatch");
    }
    for &(name, pattern) in requirements {
        if !Regex::new(pattern).unwrap().is_match(detail) {
            missing.push(name);
        }
    }
    if !missing.is_empty() {
        return Err("request-profile-unproven");
    }
    Ok(())
}
pub fn path(provider: &str, id: Option<&str>) -> Result<String> {
    if provider == "google" {
        return Ok(if id.is_some() {
            "aistudio.google.com/docs/models.md"
        } else {
            "aistudio.google.com/docs/latest-model.md"
        }
        .into());
    }
    let (root, prefix, tail) = match provider {
        "openAI" => ("developers.openai.com/api/docs/models", "gpt-", ""),
        "claude" => ("platform.claude.com/docs/en/models", "claude-", "/overview"),
        "grok" => ("docs.grok.com/developers/models", "grok-", ""),
        _ => return Err("unknown-provider"),
    };
    let suffix = if let Some(id) = id {
        let model = id.strip_prefix(prefix).ok_or("id-mismatch")?;
        if model.is_empty()
            || id.len() > 128
            || model.starts_with('.')
            || model.contains("..")
            || !model
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'.')
        {
            return Err("invalid-id");
        }
        format!("/{}", if provider == "claude" { model } else { id })
    } else {
        String::new()
    };
    Ok(format!("{root}{suffix}{tail}.md"))
}
fn response(bytes: &[u8]) -> Result<&str> {
    let body = bytes
        .strip_suffix(b"\n200")
        .ok_or("unexpected-http-status")?;
    if body.len() > 2_000_000 {
        return Err("oversized-document");
    }
    let text = std::str::from_utf8(body).map_err(|_| "invalid-encoding")?;
    if text.len() < 100
        || text
            .chars()
            .take(1000)
            .collect::<String>()
            .to_ascii_lowercase()
            .contains("<html")
    {
        return Err("not-documentation");
    }
    Ok(text)
}
fn read_doc(dir: &Path, provider: &str, model: Option<&str>) -> Result<String> {
    let route = path(provider, model)?;
    if dir != Path::new("--live") {
        return fs::read_to_string(dir.join(route.replace('/', "_"))).map_err(|_| {
            if model.is_some() {
                "missing-detail"
            } else {
                "missing-overview"
            }
        });
    }
    let out = std::process::Command::new("/usr/bin/curl")
        .env_clear()
        .args([
            "-q",
            "--proto",
            "=https",
            "--silent",
            "--fail",
            "--max-time",
            "20",
            "--max-filesize",
            "2000000",
            "--user-agent",
            "ForgeModelCatalog/3.0",
            "--write-out",
            "\n%{http_code}",
        ])
        .arg(format!("https://{route}"))
        .output()
        .map_err(|_| "curl-missing")?;
    if !out.status.success() {
        return Err(match out.status.code() {
            Some(28) => "docs-timeout",
            Some(63) => "oversized-document",
            Some(22) => "http-error",
            _ => "docs-transport",
        });
    }
    response(&out.stdout).map(str::to_owned)
}
pub struct Report {
    pub listed: Vec<String>,
    pub recommended: String,
    pub digest: String,
    pub missing: Vec<&'static str>,
    pub hold: Option<&'static str>,
}

fn listed(provider: &str, source: &str) -> Vec<String> {
    let pattern = match provider {
        "google" => {
            r"(?m)^[ \t]*(?:\*[ \t]+)?\*Model ID\* (?:\*\*)?\x60(gemini-[a-z0-9.-]+)\x60(?:\*\*)?[ \t]*$"
        }
        "openAI" => r"(?m)^- \[[^\]\n]+\]\(/api/docs/models/(gpt-[a-z0-9.-]+)\.md\)",
        "claude" => r"\x60(claude-[a-z0-9-]+)\x60",
        "grok" => r"(?m)^\| (grok-[a-z0-9.-]+) ",
        _ => return vec![],
    };
    let lines = source
        .lines()
        .filter(|l| provider != "claude" || l.starts_with("| Claude API ID |"))
        .collect::<Vec<_>>()
        .join("\n");
    let mut ids = Regex::new(pattern)
        .unwrap()
        .captures_iter(&lines)
        .map(|c| c[1].to_owned())
        .filter(|id| id.len() <= 128)
        .collect::<Vec<_>>();
    ids.sort();
    ids.dedup();
    ids
}
fn digest(a: &str, b: &str) -> Result<String> {
    use std::{
        io::Write,
        process::{Command, Stdio},
    };
    let mut child = Command::new("/usr/bin/openssl")
        .env_clear()
        .args(["dgst", "-sha256", "-binary"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|_| "hash-start")?;
    let write = writeln!(child.stdin.as_mut().unwrap(), "{a}")
        .and_then(|_| child.stdin.take().unwrap().write_all(b.as_bytes()));
    let output = child.wait_with_output().map_err(|_| "hash-read")?;
    if write.is_err() || !output.status.success() || output.stdout.len() != 32 {
        return Err("hash-failed");
    }
    Ok(output.stdout.iter().map(|v| format!("{v:02x}")).collect())
}
pub fn check(dir: &Path, p: &str) -> Result<Report> {
    let overview = read_doc(dir, p, None)?;
    let listed = listed(p, &overview);
    let id = candidate(p, &overview)?;
    if !listed.contains(&id) {
        return Err("recommendation-unlisted");
    }
    let detail = read_doc(dir, p, Some(&id))?;
    let hash = digest(&overview, &detail)?;
    let mut missing = Vec::new();
    let hold = check_profile(p, &id, &overview, &detail, &mut missing).err();
    Ok(Report {
        missing,
        listed,
        recommended: id,
        digest: hash,
        hold,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn recommendation_does_not_follow_redirects_or_guess() {
        let line = "Chat: [Grok](/developers/models/grok-4.7)";
        assert_eq!(candidate("grok", line).unwrap(), "grok-4.7");
        for bad in [
            format!("{line}\n{line}"),
            line.replace("/developers", "https://example.org/developers"),
            line.replace("4.7", "4.7-preview"),
        ] {
            assert!(candidate("grok", &bad).is_err())
        }
    }
    #[test]
    fn claude_requires_compatible_thinking() {
        let overview="If you’re unsure which model to use, start with [Claude](https://platform.claude.com/docs/en/models/opus-5-5/overview)\n\x60claude-opus-5-5\x60";
        let id = candidate("claude", overview).unwrap();
        let detail="| Claude API | \x60claude-opus-5-5\x60 |\n| Input → output | Text and images → text |\nAdaptive thinking is always on";
        assert_eq!(
            profile("claude", &id, overview, detail),
            Err("app-disables-required-thinking")
        );
    }
    #[test]
    fn low_must_be_a_supported_choice() {
        let detail="Model ID: \x60gpt-6\x60\n- Input modalities: text, image\n| Chat Completions | \x60v1/chat/completions\x60 | Supported |\n- streaming\nFor a fixed [reasoning effort](/api/docs/guides/reasoning#reasoning-effort), choose \x60low\x60";
        assert!(profile("openAI", "gpt-6", "", detail).is_ok());
        for bad in [
            detail.replace("choose", "do not choose"),
            detail.replace("Supported", "Unsupported"),
            detail.replace("gpt-6", "gpt-5"),
            detail.replace("text, image", "text"),
        ] {
            assert!(profile("openAI", "gpt-6", "", &bad).is_err())
        }
    }
}

#[cfg(test)]
mod source_tests {
    use super::*;
    #[test]
    fn reject_redirects_and_interstitials() {
        for bad in [
            "",
            "short\n200",
            &("x".repeat(101) + "\n302"),
            &("<HTML>".repeat(25) + "\n200"),
            &("x".repeat(2_000_001) + "\n200"),
        ] {
            assert!(response(bad.as_bytes()).is_err());
        }
        let body = "docs".repeat(40);
        assert_eq!(response(format!("{body}\n200").as_bytes()).unwrap(), body);
    }
    #[test]
    fn urls_are_fixed_except_validated_model_path() {
        assert_eq!(
            path("grok", None).unwrap(),
            "docs.grok.com/developers/models.md"
        );
        assert_eq!(
            path("claude", Some("claude-opus-5-5")).unwrap(),
            "platform.claude.com/docs/en/models/opus-5-5/overview.md"
        );
        for bad in [
            "/foo",
            "..",
            "//example.com",
            "gpt-a?key",
            "gpt-test%2f",
            "gpt-5\n",
        ] {
            assert!(path("openAI", Some(bad)).is_err());
        }
        assert!(path("other", None).is_err());
    }
}

#[cfg(test)]
mod google_tests {
    use super::*;
    #[test]
    fn only_the_documented_general_default_is_accepted() {
        let s = "Start with `gemini-4-hydrogen` for fast, dependable coding.";
        let id = candidate("google", s).unwrap();
        assert_eq!(id, "gemini-4-hydrogen");
        assert_eq!(
            path("google", None).unwrap(),
            "aistudio.google.com/docs/latest-model.md"
        );
        assert_eq!(
            path("google", Some(&id)).unwrap(),
            "aistudio.google.com/docs/models.md"
        );
        let doc =
            "  *   *Model code* **gemini-4-hydrogen**\n  *   *Modalities* **Text, Image, Audio**";
        assert!(profile("google", &id, s, doc).is_ok());
        assert!(profile("google", &id, s, &doc.replace("Text, Image", "Text")).is_err());
        for input in [
            s.repeat(2),
            s.replace("hydrogen", "preview"),
            s.replace("Start with", "Also see"),
        ] {
            assert!(candidate("google", &input).is_err());
        }
    }
}

#[test]
fn held_profile_names_all_missing_requirements() {
    let mut missing = vec![];
    assert!(check_profile(
        "grok",
        "grok-4.7",
        "",
        "- **Model name:** `grok-4.7`",
        &mut missing
    )
    .is_err());
    assert_eq!(missing, ["text_and_image_input", "low_reasoning_effort"]);
    missing.clear();
    assert!(check_profile(
        "claude",
        "claude-7",
        "`claude-7`",
        "| Claude API | `claude-7` |\nAdaptive thinking is always on",
        &mut missing
    )
    .is_err());
    assert_eq!(missing, ["thinking_disabled_at_low_effort"]);
}
