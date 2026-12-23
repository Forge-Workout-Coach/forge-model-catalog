# Forge model catalog

This public repository contains model metadata only. The Rust scout reads public
documentation from OpenAI, Anthropic, xAI and Google. It uses no API keys, runs
no inference and receives no athlete data. The workflow runs on standard Linux
runners in public repositories only. GitHub schedules can be delayed.

## Discovery and release

The scout looks every 15 minutes for an explicit recommendation corroborated by
a current listing and model details. It rejects ambiguous names, unsupported
profiles, redirects and unexpected responses. Google appears in the discovery
report only. Nothing in this repository grants review authority or establishes
that an account can use a model.

A failure for any active provider retains the previous catalog. Google discovery failures appear in status.json and the workflow warnings without blocking active providers. A complete scan
must find a matching recommendation on separate observations at least six days
apart, as before. It must also have a reviewed entry in comparisons.json for
that observation. Missing evidence leaves the candidate pending. An invalid
comparison holds publication. The previous primary becomes the first fallback.

For each provider key (openAI, grok or claude), bind the comparison to provider,
baseline, candidate, firstSeenEpoch and digest (the evidenceSHA256 value from
status.json). Include verified true values for text, image, streaming and
recovery. For claude-opus-5-6, also require adaptiveThinkingClientVerified set to true after verifying deployed clients support always-on thinking and text block extraction. Supply unsigned integer baselineQuality and candidateQuality scores
on the same scale and test set, baselineMs and candidateMs for the same latency
measure, and baselineCost and candidateCost in the same units for the same
workload. Scores and latencies must be positive. Only equal or better quality
with no increase in time or cost qualifies. Submit aggregate results by reviewed
pull request. Keep prompts, raw output, private code and credentials out.

## Operations

Run cargo test --locked and node --test test_cloud_catalog_*.cjs.
The Rust tests cover all 13 contracts from the previous updater using offline fixtures.

    cargo run --locked -- --live cloud_model_policy.json comparisons.json status.json

This prints the proposed policy and health report. Replace --live with a saved
documentation folder to replay offline. Filenames are the host and path with
slashes replaced by underscores. Only the trusted main workflow uses --publish.
The workflow commits changes together and leaves a daily heartbeat when the
report is unchanged. The run log records every observation. A failed build or
fetch cannot establish freshness.

A degraded check retains existing model IDs and reports the cause on one
GitHub issue. The first failure and changes in cause notify the assignees.
Set the Actions variable CATALOG_MAINTAINER to a GitHub login for an organization.
The Forge repository defaults to TayosHub. A newly configured maintainer receives
the active alert even if its cause is unchanged. Other repeats stay quiet.
Recovery requires a consistent fresh scan and successful publication.
A source outage restarts observation. Bind replacement comparison evidence to
the new firstSeenEpoch in status.json. A stale comparison holds publication.
Manual test_alert exercises the notification without publishing. Restore the
prior catalog and remove the matching comparison to roll a selection back.
