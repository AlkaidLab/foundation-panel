import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import test from 'node:test'
import { runInNewContext } from 'node:vm'
import { computed, ref, shallowRef } from 'vue'
import { createLogTail } from 'foundation-ui/diagnostics'

function load(name, context) {
  const source = readFileSync(new URL(`./${name}.js`, import.meta.url), 'utf8')
    .replace(/^import .*\n/gm, '').replace(/^export /gm, '')
  return runInNewContext(source + '\n' + name, {
    AbortSignal, createLogTail, sunshine: { getProxyUrl: () => 'http://host' }, ...context,
  })
}

test('opening settings supersedes the startup config read without losing the newer in-flight request', async () => {
  const requests = []
  const writes = []
  const host = load('hostData', {
    fetch: () => { const gate = Promise.withResolvers(); requests.push(gate); return gate.promise },
    localStorage: { setItem: (_, value) => writes.push(value) },
  })
  const startup = host.refreshConfig()
  await new Promise(setImmediate)
  const fresh = host.refreshConfig({ fresh: true })
  await new Promise(setImmediate)
  assert.equal(requests.length, 2)
  requests[0].resolve(Response.json({ value: 'old' }))
  assert.equal(await startup, undefined)
  const shared = host.read('http://host', '/api/config')
  assert.equal(requests.length, 2)
  requests[1].resolve(Response.json({ value: 'new' }))
  assert.equal((await fresh).value, 'new')
  assert.equal((await shared).value, 'new')
  assert.deepEqual(writes, ['{"value":"new"}'])
})

test('a stalled host does not delay local diagnostics or their next revision', async () => {
  const host = Promise.withResolvers()
  const revisions = []
  let reads = 0
  const diagnostics = load('useDiagnostics', {
    computed, ref, shallowRef, watch() {}, onBeforeUnmount() {},
    createDiagnosticsRecords: () => (_, entries) => entries,
    invoke: (_, { since }) => { revisions.push(since); return [revisions.length, [revisions.length]] },
    fetch: () => { reads++; return host.promise },
  })()
  const first = diagnostics.refresh()
  await new Promise(setImmediate)
  assert.equal(diagnostics.records.value[0], 1)
  await diagnostics.refresh()
  assert.equal(diagnostics.records.value[0], 2)
  assert.deepEqual(revisions, [null, 1])
  assert.equal(reads, 1)
  host.resolve(new Response('host\n'))
  await first
  assert.equal(diagnostics.text.value, 'host\n')
})
