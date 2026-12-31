import test from 'node:test'
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { createNav, V1, V3 } from 'foundation-ui/tray'
import { trayWheel } from '../../../scripts/trayWheel.js'
import { onTrayWheel } from './trayWheel.js'

function pager(model = V3, editing = false) {
  const nav = createNav(model)
  nav.go(1)
  const menu = { nav, editing, go: (i) => nav.go(i) }
  return (deltaX, timeStamp, extra = {}) => {
    let prevented = false
    onTrayWheel({ deltaX, deltaY: 0, deltaMode: 0, timeStamp,
      preventDefault() { prevented = true }, ...extra }, menu)
    return [nav.index, prevented]
  }
}

test('the popup binds wheel to the keyed menu and uses its exposed navigation', () => {
  const read = path => readFileSync(new URL('../../../' + path, import.meta.url), 'utf8')
  const dir = 'node_modules/foundation-ui/src/vue/'
  const file = dir + 'MTrayPopup.vue'
  const popup = trayWheel().transform(read(file), file)
  assert.match(popup, /<MTrayMenu :key="gen" ref="wheelMenu" @wheel="onTrayWheel\(\$event, wheelMenu\)"/)
  const menu = read(dir + 'MTrayMenu.vue')
  assert.match(menu, /defineExpose\(\{[^}]*\bnav\b[^}]*\bgo\b[^}]*\bediting\b/)
})

test('two horizontal notches 80 ms apart advance twice even in pixel mode', () => {
  for (const extra of [{ wheelDeltaX: -120 }, {}]) {
    const wheel = pager()
    assert.deepEqual(wheel(-40, 0), [0, true])
    assert.deepEqual(wheel(100, 200, extra), [1, true])
    assert.deepEqual(wheel(100, 280, extra), [2, true])
  }
})

test('whole wheel ticks can repeat faster than the fallback pause', () => {
  const wheel = pager()
  wheel(100, 0)
  assert.deepEqual(wheel(-100, 200, { wheelDeltaX: 120 }), [1, true])
  assert.deepEqual(wheel(-100, 235, { wheelDeltaX: 120 }), [0, true])
})

test('continuous, fractional and decaying pixel input stay in one gesture', () => {
  for (const [gap, second, extra] of [[16, 100, {}], [80, 100, { wheelDeltaX: -60 }], [80, 70, {}]]) {
    const wheel = pager()
    wheel(-40, 0)
    assert.deepEqual(wheel(100, 200, extra), [1, true])
    assert.deepEqual(wheel(second, 200 + gap, extra), [1, true])
    assert.deepEqual(wheel(second, 280 + gap, extra), [1, true])
  }
})

test('tiny reversals do not rearm momentum, deliberate reversals still work', () => {
  const wheel = pager()
  assert.deepEqual(wheel(-40, 0), [0, true])
  assert.deepEqual(wheel(40, 200), [1, true])
  assert.deepEqual(wheel(-1, 215), [1, true])
  assert.deepEqual(wheel(30, 230), [1, true])
  assert.deepEqual(wheel(-12, 240), [1, true])
  assert.deepEqual(wheel(-12, 250), [0, true])
})

test('horizontal wheel moves one page in either direction without wrapping', () => {
  const wheel = pager()
  assert.deepEqual(wheel(100, 0), [2, true])
  assert.deepEqual(wheel(100, 200), [2, true])
  assert.deepEqual(wheel(-100, 210), [1, true])
  assert.deepEqual(wheel(-1, 220, { deltaMode: 1 }), [0, true])
  assert.deepEqual(wheel(-1, 230, { deltaMode: 2 }), [0, true])
})

test('smooth deltas accumulate, momentum cannot skip pages, reopening resets the gesture', () => {
  const wheel = pager()
  assert.deepEqual(wheel(-40, 0), [0, true])
  assert.deepEqual(wheel(12, 10), [0, true])
  assert.deepEqual(wheel(15, 20), [1, true])
  assert.deepEqual(wheel(50, 50), [1, true])
  assert.deepEqual(pager()(50, 60), [2, true])
  assert.deepEqual(wheel(50, 250), [2, true])
})

test('vertical scroll, zoom, dragging, editing and other menus keep their own behavior', () => {
  const wheel = pager()
  assert.deepEqual(pager(V1)(100, 0), [0, false])
  assert.deepEqual(pager(V3, true)(100, 0), [1, false])
  for (const extra of [{ deltaY: 110 }, { ctrlKey: true }, { metaKey: true }, { buttons: 1 },
    { defaultPrevented: true }]) {
    assert.deepEqual(wheel(100, 0, extra), [1, false])
  }
})
