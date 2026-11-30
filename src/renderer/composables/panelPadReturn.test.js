import assert from 'node:assert/strict'
import test from 'node:test'
import { listenForPanelReturn, offerPanelReturn } from './panelPadReturn.js'
import { BUTTON } from './controllerButtons.js'

test('a visit survives a cold panel start and returns once on B release while the panel owns focus', async t => {
  const receivers = new Set()
  const originalChannel = globalThis.BroadcastChannel
  t.after(() => { globalThis.BroadcastChannel = originalChannel })
  globalThis.BroadcastChannel = class {
    constructor() { receivers.add(this) }
    postMessage(data) {
      for (const other of receivers) if (other !== this) queueMicrotask(() => other.onmessage?.({ data }))
    }
    close() { receivers.delete(this) }
  }
  let poll
  t.mock.method(globalThis, 'setInterval', callback => { poll = callback; return 1 })
  t.mock.method(globalThis, 'clearInterval', () => { poll = null })
  const pad = { index: 0, connected: true, buttons: [] }
  const previous = ['document', 'window', 'navigator'].map(key => [key, Object.getOwnPropertyDescriptor(globalThis, key)])
  let focused = true
  Object.defineProperties(globalThis, {
    document: { configurable: true, value: { hasFocus: () => focused } },
    window: { configurable: true, value: new EventTarget() },
    navigator: { configurable: true, value: { getGamepads: () => [pad] } },
  })
  t.after(() => {
    for (const [key, descriptor] of previous) {
      if (descriptor) Object.defineProperty(globalThis, key, descriptor)
      else delete globalThis[key]
    }
  })
  let available = false
  let returns = 0
  const flush = () => new Promise(resolve => setImmediate(resolve))
  const ordinary = listenForPanelReturn(value => { available = value })
  await flush()
  assert.equal(available, false)
  assert.equal(poll, undefined)
  ordinary.dispose()
  const end = offerPanelReturn(async () => { returns++ })
  const panel = listenForPanelReturn(value => { available = value })
  t.after(() => { end(); panel.dispose() })
  await flush()
  assert.equal(available, true)
  pad.buttons[BUTTON.B] = { pressed: true }
  poll()
  poll()
  assert.equal(returns, 0)
  pad.buttons[BUTTON.B].pressed = false
  poll()
  focused = false // sender (the panel) had focus, receiver (the desktop) does not
  await flush()
  assert.equal(returns, 1)
  assert.equal(available, false)
  assert.equal(poll, null)
})
