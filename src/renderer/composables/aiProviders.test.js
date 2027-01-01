import assert from 'node:assert/strict'
import test from 'node:test'
import { AI_PROVIDERS, DEFAULT_CONFIG, advancedChoices, numericSettings } from './aiProviders.js'
import { callLLM, fetchModels } from './aiClient.js'
import { DESKTOP_LOCALES } from '../desktop/i18n/merge.js'

test('the active protocol selects compatible advanced controls', () => {
  const choices = (provider, compatibility) => Object.keys(advancedChoices({ provider, compatibility }))
  assert.deepEqual(choices('custom'), ['auth', 'tokens', 'effort'])
  assert.deepEqual(choices('custom', 'anthropic-messages'), ['auth', 'version'])
  assert.deepEqual(choices('deepseek'), ['thinking'])
  assert.deepEqual(choices('qwen'), ['thinking'])
  assert.deepEqual(choices('gemini'), ['effort'])
  assert.ok(advancedChoices({ provider: 'openai' }).effort.includes('none'))
  assert.deepEqual(choices('openrouter'), [])
  assert.equal(AI_PROVIDERS.find((p) => p.value === 'opencode-go').base, 'https://opencode.ai/inference/go/v1')
})

test('numeric settings preserve zero and reject values outside the selected protocol', () => {
  assert.deepEqual(numericSettings({ temperature: '0', max_tokens: '900' }), { temperature: 0, max_tokens: 900 })
  for (const change of [{ temperature: '' }, { temperature: 3 }, { max_tokens: 1.1 }, { max_tokens: -1 },
    { temperature: 1.1, compatibility: 'anthropic-messages' }]) {
    assert.equal(numericSettings({ ...DEFAULT_CONFIG, ...change }), null)
  }
})

test('discovery and chat use the local proxy without exposing credentials or routing options', async (t) => {
  const bodies = []
  t.mock.method(globalThis, 'fetch', async (url, options = {}) => {
    if (url.endsWith('/api/ai/models')) {
      assert.equal(options.headers, undefined)
      return Response.json({ data: [{ id: 'claude-example' }] })
    }
    assert.ok(url.endsWith('/api/ai/chat/completions'))
    bodies.push(JSON.parse(options.body))
    return Response.json({ choices: [{ message: { content: 'ok' } }] })
  })
  assert.deepEqual(await fetchModels(), ['claude-example'])
  const cfg = { ...DEFAULT_CONFIG, temperature: 0, max_tokens: 900, apiKey: 'test-key', providerOptions: { effort: 'low' } }
  const sessionId = '7842412a-ac4c-44b0-91e5-b1a74813971b'
  await callLLM(cfg, [], undefined, { sessionId })
  await callLLM(cfg, [], 5)
  assert.equal(bodies[0].temperature, 0)
  assert.equal(bodies[0].sunshine_session_id, sessionId)
  assert.ok(!('sunshine_session_id' in bodies[1]))
  assert.equal(bodies[0].max_tokens, 900)
  assert.equal(bodies[1].max_tokens, 5)
  assert.ok(!('apiKey' in bodies[0]) && !('providerOptions' in bodies[0]))
})

test('connection probes reject empty success pages but accept a truncated reasoning turn', async (t) => {
  const replies = [
    new Response('<html>Gateway</html>'),
    Response.json({ choices: [{ message: { content: '' }, finish_reason: 'stop' }] }),
    Response.json({ choices: [{ message: { content: null }, finish_reason: 'length' }] }),
    Response.json({ choices: [{ message: { content: 'hello' } }] }),
  ]
  t.mock.method(globalThis, 'fetch', async () => replies.shift())
  for (const expected of [false, false, true, true]) {
    assert.equal(await callLLM(DEFAULT_CONFIG, [], 5, { probe: true }), expected)
  }
})

test('every desktop language has advanced AI labels', async () => {
  const { en } = await import('../desktop/i18n/en.js')
  for (const code of DESKTOP_LOCALES) {
    const t = (await import(`../desktop/i18n/${code}.js`))[code]
    assert.ok(t.settings.advanced && t.timer.reset && t.updateDialog.close, code)
    for (const key of Object.keys(en.aiAssistant.advanced)) assert.ok(t.aiAssistant.advanced[key]?.trim(), code + '.' + key)
  }
})
