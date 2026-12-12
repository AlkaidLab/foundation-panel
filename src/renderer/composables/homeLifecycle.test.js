import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import test from 'node:test'
import { runInNewContext } from 'node:vm'
import * as plan from './pollPlan.js'

// Exercise real mount and disposal callbacks with a delayed host and no native side.
function mount() {
  const source = readFileSync(new URL('./usePanelHome.js', import.meta.url), 'utf8')
    .replace(/^import .*\n/gm, '').replace(/^export /gm, '')
  const gate = Promise.withResolvers()
  const calls = [], timers = new Set()
  const document = new EventTarget(), window = new EventTarget()
  let start, stop, reads = 0, signal
  const context = {
    ...plan, document, window, AbortController,
    reactive: (v) => v, ref: (value) => ({ value }), computed: (read) => ({ get value() { return read() } }),
    onMounted: (fn) => { start = fn }, onBeforeUnmount: (fn) => { stop = fn },
    setTimeout: (fn) => { timers.add(fn); return fn }, clearTimeout: (fn) => timers.delete(fn),
    setVisibleInterval: (fn) => { timers.add(fn); return fn }, clearVisibleInterval: (fn) => timers.delete(fn),
    sunshine: { getProxyUrl: () => 'http://host', getVersion: () => 'test' },
    hostData: { read: () => null, logTail: () => null },
    invoke: (cmd) => { calls.push(cmd); return null },
    fetch: async (_, init) => {
      signal = init.signal
      reads++
      if (reads === 1) await gate.promise
      return { ok: true, json: () => ({ sessions: [] }) }
    },
  }
  runInNewContext(source + '\nusePanelHome()', context)
  const mounted = start()
  return { mounted, stop, gate, timers, calls, reads: () => reads, aborted: () => signal.aborted,
    wake() { window.dispatchEvent(new Event('focus')); document.dispatchEvent(new Event('visibilitychange')) } }
}

test('a late first read after disposal cannot register listeners or revive polling', async () => {
  const page = mount()
  await new Promise(setImmediate)
  assert.equal(page.reads(), 1)
  page.stop()
  assert.equal(page.aborted(), true)
  page.gate.resolve()
  await page.mounted
  page.wake()
  assert.equal(page.reads(), 1)
  assert.ok(!page.calls.includes('system_load'))
  assert.equal(page.timers.size, 0)
})

test('focus and visibility share a poll and disposal during it prevents rescheduling', async () => {
  const page = mount()
  page.gate.resolve()
  await page.mounted
  assert.equal(page.timers.size, 2)
  page.wake()
  assert.equal(page.reads(), 2)
  page.stop()
  await new Promise(setImmediate)
  assert.equal(page.timers.size, 0)
})
