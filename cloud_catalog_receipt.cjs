// Only read a scan created in this job's private scratch directory.
// The tracked status supplies history, never evidence that this run succeeded.
const fs = require('node:fs');
const path = require('node:path');
const { isDeepStrictEqual: equal } = require('node:util');
const providers = ['openAI','claude','grok','google'];
const validation = 'official_documentation_and_offline_evidence';

function receipt({ previous = {}, fresh, catalog, outcome, synthetic = false, now = new Date().toISOString() }) {
  const active = ['promoted', 'observing', 'unchanged', 'awaiting-comparison'];
  const states = providers.map(p => fresh?.providers?.[p]?.state);
  const healthy = fresh?.health === 'ok';
  const advisory = fresh?.providers?.google;
  const googleComplete = advisory?.state === 'discovery-only' ||
    (advisory?.state === 'discovery-unavailable' &&
      typeof advisory.reason === 'string' && advisory.reason.trim().length > 0);
  const activeStates = states.filter((_, i) => providers[i] !== 'google');
  const complete = fresh && typeof fresh.checkedAt === 'string' && Number.isFinite(Date.parse(fresh.checkedAt)) &&
    fresh.validation === validation && fresh.liveAPITested === false &&
    googleComplete && activeStates.every(state => active.includes(state) ||
      (!healthy && ['held', 'publication-held'].includes(state))) &&
    (healthy ? fresh.lastSuccessfulCheckAt === fresh.checkedAt :
      activeStates.includes('held') && !activeStates.includes('promoted'));
  if (!synthetic && complete && outcome === 'success' &&
      ['ok','degraded'].includes(fresh.health)) return fresh;
  return {
    checkedAt: now, health: 'degraded', lastSuccessfulCheckAt: previous.lastSuccessfulCheckAt || null,
    validation, liveAPITested: false,
    providers: Object.fromEntries(providers.map(p => [p, {
      state: 'held', ...(catalog[p]?.primary ? {retained: catalog[p].primary} : {}),
      reason: synthetic ? 'synthetic_alert_test' : 'workflow_failed_before_fresh_status'
    }]))
  };
}

function prepare(dir, outcome, synthetic) {
  const load = file => JSON.parse(fs.readFileSync(file, 'utf8'));
  const catalog = load('cloud_model_policy.json');
  const previous = load('status.json');
  let scan;
  if (outcome === 'success') {
    try { scan = load(path.join(dir, 'scan.json')); } catch { /* invalid receipt */ }
  }
  const result = receipt({previous, fresh: scan?.report, catalog, outcome, synthetic});
  const save = (file, obj) => fs.writeFileSync(file, JSON.stringify(obj, null, 2) + '\n');
  const valid = result === scan?.report;
  if (valid) {
    const staged = load(path.join(dir, 'cloud_model_policy.json'));
    const status = load(path.join(dir, 'status.json'));
    if (!equal(scan.policy, staged) || (result.health !== 'ok' && !equal(staged, catalog)) ||
        (!equal(status, result) && !(equal(status, previous) && equal(staged, catalog) &&
          equal(result.providers, previous.providers) && result.health === previous.health &&
          result.checkedAt.slice(0,10) === previous.checkedAt?.slice(0,10)))) {
      throw Error('Staged catalog or status does not match this scan');
    }
    if (!equal(catalog, staged)) fs.copyFileSync(path.join(dir, 'cloud_model_policy.json'), 'cloud_model_policy.json');
    if (!equal(previous, status)) fs.copyFileSync(path.join(dir, 'status.json'), 'status.json');
  } else if (!synthetic && (!equal(previous.providers, result.providers) ||
      previous.health !== 'degraded' || previous.checkedAt?.slice(0,10) !== result.checkedAt.slice(0,10))) {
    save('status.json', result);
  }
  save(path.join(dir, 'alert.json'), result);
  return {health: result.health, valid};
}
if (require.main === module) {
  const outcome = process.env.CHECK_OUTCOME;
  const result = prepare(process.argv[2], outcome, process.env.TEST_ALERT === 'true');
  console.log('health=' + result.health);
  if (outcome === 'success' && !result.valid) process.exitCode = 1;
}
module.exports = {receipt, prepare};
