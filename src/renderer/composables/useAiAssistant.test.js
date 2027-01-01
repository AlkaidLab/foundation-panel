import assert from 'node:assert/strict'
import test from 'node:test'
import { setImmediate } from 'node:timers/promises'
import 'vue'
import { DEFAULT_CONFIG } from './aiProviders.js'
import { ElMessage } from './notifyMessage.js'

globalThis.localStorage = { getItem: () => null, setItem() {} }
globalThis.document = { documentElement: {} }
globalThis.window = {
  addEventListener() {}, dispatchEvent() {},
  matchMedia: () => ({ addEventListener() {}, matches: false }),
  __TAURI_INTERNALS__: { transformCallback: () => 1, invoke: async () => null },
}
const { useAiAssistant } = await import('./useAiAssistant.js')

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
