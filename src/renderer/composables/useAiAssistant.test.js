import assert from 'node:assert/strict'
import test from 'node:test'
import { setImmediate } from 'node:timers/promises'
import 'vue'
import { DEFAULT_ABR_AI, DEFAULT_CONFIG } from './aiProviders.js'
import { ElMessage } from './notifyMessage.js'

globalThis.localStorage = { getItem: () => null, setItem() {} }
globalThis.document = { documentElement: {} }
globalThis.window = {
  addEventListener() {}, dispatchEvent() {},
  matchMedia: () => ({ addEventListener() {}, matches: false }),
  __TAURI_INTERNALS__: { transformCallback: () => 1, invoke: async () => null },
}
const { useAiAssistant } = await import('./useAiAssistant.js')
const configured = { ...DEFAULT_CONFIG, enabled: true, apiKeyConfigured: true, abrAi: DEFAULT_ABR_AI }

test('bitrate assistance is opt-in and only sends the selected field, independent of chat drafts', async (t) => {
  const writes = []
  const defaults = { enabled: false, cooldownSeconds: 60, hourlyLimit: 12 }
  t.mock.method(globalThis, 'fetch', async (_, options) => {
    if (!options) return Response.json(configured)
    const update = JSON.parse(options.body)
    writes.push(update)
    return Response.json({ status: 'ok', apiKeyConfigured: true, abrAi: { ...defaults, ...update.abrAi } })
  })
  const { config, abrAi, setAbrAi, saveConfig } = useAiAssistant()
  await setImmediate()
  assert.deepEqual(abrAi.value, defaults)
  config.max_tokens = ''
  await setAbrAi({ enabled: true })
  assert.equal(abrAi.value.enabled, true)
  config.apiKey = 'unsaved'
  await setAbrAi({ hourlyLimit: 3 })
  assert.equal(config.apiKey, 'unsaved')
  assert.equal(abrAi.value.enabled, false, 'honours a concurrent disable on the host')
  assert.equal(abrAi.value.hourlyLimit, 3)
  assert.deepEqual(writes, [{ abrAi: { enabled: true } }, { abrAi: { hourlyLimit: 3 } }])
  config.max_tokens = 900
  config.apiKey = ''
  await saveConfig(false)
  assert.ok(!('abrAi' in writes[2]))
})

test('a pending destination cannot opt the saved provider into bitrate requests', async (t) => {
  const warning = t.mock.method(ElMessage, 'warning', () => {})
  const fetch = t.mock.method(globalThis, 'fetch', async () => Response.json(configured))
  const { config, setAbrAi, abrAi } = useAiAssistant()
  await setImmediate()
  config.apiBase = 'https://new.test/v1'
  await setAbrAi({ enabled: true })
  assert.equal(fetch.mock.callCount(), 1)
  assert.equal(warning.mock.callCount(), 1)
  assert.equal(abrAi.value.enabled, false)
})

test('ABR requires a valid host response and a saved model and credential unless keyless', async (t) => {
  t.mock.method(ElMessage, 'warning', () => {})
  let host
  const fetch = t.mock.method(globalThis, 'fetch', async () => Response.json(host))
  for (const change of [{ apiKeyConfigured: false }, { model: ' ' }, { abrAi: undefined }, { abrAi: {} }]) {
    host = { ...configured, ...change }
    const assistant = useAiAssistant()
    await setImmediate()
    await assistant.setAbrAi({ enabled: true })
    assert.equal(assistant.abrAi.value.enabled, false)
  }
  assert.equal(fetch.mock.callCount(), 4)
  host = { ...configured, provider: 'ollama', apiBase: 'http://localhost:11434/v1', apiKeyConfigured: false }
  const local = useAiAssistant()
  await setImmediate()
  assert.equal(local.abrNeedsSave.value, false)
})

test('an old initialization response cannot undo a saved destination', async (t) => {
  let finish
  const pending = new Promise(resolve => { finish = resolve })
  t.mock.method(globalThis, 'fetch', async (_, options) => options
    ? Response.json({ status: 'ok', apiKeyConfigured: true }) : pending)
  const assistant = useAiAssistant()
  await setImmediate()
  assistant.config.model = 'new-model'
  assert.equal(await assistant.saveConfig(false), true)
  finish(Response.json({ ...configured, apiKeyConfigured: false }))
  await setImmediate()
  assert.equal(assistant.abrReady.value, true)
  assert.equal(assistant.abrNeedsSave.value, false)
  assert.equal(assistant.config.model, 'new-model')
})

test('a queued enable is rejected if an earlier save changes the host model', async (t) => {
  const errors = t.mock.method(ElMessage, 'error', () => {})
  const writes = []
  let finish
  const pending = new Promise(resolve => { finish = resolve })
  t.mock.method(globalThis, 'fetch', async (_, options) => {
    if (!options) return Response.json(configured)
    writes.push(JSON.parse(options.body))
    return pending
  })
  const assistant = useAiAssistant()
  await setImmediate()
  assistant.config.model = 'different-model'
  const save = assistant.saveConfig(false)
  assistant.config.model = configured.model
  assert.equal(assistant.abrNeedsSave.value, false)
  const enable = assistant.setAbrAi({ enabled: true })
  finish(Response.json({ status: 'ok', apiKeyConfigured: true }))
  await Promise.all([save, enable])
  assert.equal(writes.length, 1)
  assert.equal(writes[0].model, 'different-model')
  assert.equal(assistant.abrAi.value.enabled, false)
  assert.equal(errors.mock.callCount(), 1)
})

test('cache clearing is independent of chat and configuration and reports failures', async (t) => {
  const success = t.mock.method(ElMessage, 'success', () => {})
  const error = t.mock.method(ElMessage, 'error', () => {})
  const writes = []
  t.mock.method(globalThis, 'fetch', async (url, options) => {
    if (!options) return Response.json(DEFAULT_CONFIG)
    writes.push({ url, ...options })
    return writes.length === 1 ? Response.json({ status: 'ok', cleared: 7 }) : new Response('', { status: 403 })
  })
  const { config, clearAbrCache, chatHistory, abrClearing } = useAiAssistant()
  await setImmediate()
  config.apiKey = 'unsaved'
  chatHistory.value.push({ role: 'user', content: 'hello' })
  await Promise.all([clearAbrCache(), clearAbrCache()])
  assert.equal(writes.length, 1)
  assert.ok(writes[0].url.endsWith('/api/ai/abr/cache/clear'))
  assert.equal(writes[0].method, 'POST')
  assert.equal(writes[0].body, '{}')
  assert.match(success.mock.calls[0].arguments[0], /7/)
  await clearAbrCache()
  assert.equal(success.mock.callCount(), 1)
  assert.equal(error.mock.callCount(), 1)
  assert.equal(abrClearing.value, false)
  assert.equal(chatHistory.value.length, 1)
  assert.equal(config.apiKey, 'unsaved')
})

test('a failed bitrate update leaves the saved switch and cooldown unchanged', async (t) => {
  const errors = t.mock.method(ElMessage, 'error', () => {})
  const saved = { enabled: true, cooldownSeconds: 120, hourlyLimit: 6 }
  t.mock.method(globalThis, 'fetch', async (_, options) => options
    ? Response.json({ status: 'error', error: 'write failed' })
    : Response.json({ ...DEFAULT_CONFIG, abrAi: saved }))
  const { abrAi, abrSaving, setAbrAi } = useAiAssistant()
  await setImmediate()
  await setAbrAi({ enabled: false })
  assert.equal(errors.mock.callCount(), 1)
  assert.deepEqual(abrAi.value, saved)
  assert.equal(abrSaving.value, false)
})

test('initial configuration does not replace credentials or an endpoint edited during the read', async (t) => {
  let finish
  const pending = new Promise(resolve => { finish = resolve })
  const fetch = t.mock.method(globalThis, 'fetch', () => pending)
  const { config } = useAiAssistant()
  config.apiBase = 'https://gateway.test/v1'
  config.apiKey = 'draft'
  finish(Response.json(DEFAULT_CONFIG))
  await setImmediate()
  assert.equal(fetch.mock.callCount(), 1)
  assert.equal(config.apiBase, 'https://gateway.test/v1')
  assert.equal(config.apiKey, 'draft')
})

test('turning off only writes enabled even with invalid drafts, enabling still validates', async (t) => {
  const writes = []
  t.mock.method(ElMessage, 'error', () => {})
  t.mock.method(globalThis, 'fetch', async (_, options) => {
    if (!options) return Response.json({ ...DEFAULT_CONFIG, enabled: true, apiBase: 'https://api.anthropic.com:443/v1', provider: 'custom' })
    writes.push(JSON.parse(options.body))
    return Response.json({ status: 'ok', apiKeyConfigured: false })
  })
  const { config, setEnabled } = useAiAssistant()
  await setImmediate()
  assert.equal(config.compatibility, 'anthropic-messages')
  config.max_tokens = ''
  config.apiKey = 'draft'
  await setEnabled(false)
  assert.equal(config.enabled, false)
  assert.equal(config.apiKey, 'draft')
  await setEnabled(true)
  assert.equal(config.enabled, false)
  assert.deepEqual(writes, [{ enabled: false }])
})
