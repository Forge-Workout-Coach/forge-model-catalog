const test = require('node:test');
const assert = require('node:assert/strict');
const { plan } = require('./cloud_catalog_alert.cjs');
const bad = { health: 'degraded', providers: { grok: { reason: 'changed_document', retained: 'grok-4.6' } } };
test('first failure creates actionable alert', () => {
  const result = plan(bad, true, null, 'https://example.test/run');
  assert.equal(result.action, 'create');
  assert.match(result.body, /grok-4.6/);
  assert.match(result.body, /changed_document/);
  assert.match(result.body, /Do not add paid API keys/);
});
test('repeat failure updates one open issue', () => assert.equal(plan(bad, true, { number: 1 }, 'run').action, 'update'));
test('successful recovery closes with evidence', () => assert.equal(plan({ health: 'ok' }, false, { number: 1 }, 'run').action, 'close'));
test('healthy run creates no notification spam', () => assert.equal(plan({ health: 'ok' }, false, null, 'run').action, 'none'));
test('workflow failure cannot be hidden by stale healthy status', () => assert.equal(plan({ health: 'ok' }, true, null, 'run').action, 'create'));
test('test alert is explicitly labeled', () => assert.match(plan(bad, true, null, 'run', true).body, /Alert-path test/));
test('same blocker with a new run URL stays quiet', () => {
  const first = plan(bad, false, null, 'run1');
  assert.equal(plan(bad, false, first, 'run2').action, 'none');
  const next = { providers: { grok: {reason: 'timeout'} } };
  assert.equal(plan(next, false, first, 'run2').action, 'update');
});
test('publication failure does not claim a stale scan is current', () => {
  const change = plan({health: 'ok', providers:{grok:{state:'promoted'}}}, true, null, 'run');
  assert.doesNotMatch(change.body, /promoted/);
  assert.match(change.body, /workflow/);
});
