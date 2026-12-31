import test from 'node:test'
import assert from 'node:assert/strict'
import { createTrayWheelHandler } from './trayWheel.js'

function pager(handler = createTrayWheelHandler()) {
  let page = 1
  const tabs = [0, 1, 2].map(i => ({
    click() { page = i },
    get nextElementSibling() { return tabs[i + 1] },
    get previousElementSibling() { return tabs[i - 1] },
  }))
  const menu = { querySelector: selector => selector.includes('dots') ? tabs[page] : null }
  return (deltaX, timeStamp, extra = {}) => {
    let prevented = false
    handler({ target: { closest: () => menu }, deltaX, deltaY: 0, deltaMode: 0, timeStamp,
      preventDefault() { prevented = true }, ...extra })
    return [page, prevented]
  }
}

test('horizontal wheel moves one page in either direction without wrapping', () => {
  const wheel = pager()
  assert.deepEqual(wheel(100, 0), [2, true])
  assert.deepEqual(wheel(100, 200), [2, true])
  assert.deepEqual(wheel(-100, 210), [1, true])
  assert.deepEqual(wheel(-1, 220, { deltaMode: 1 }), [0, true])
  assert.deepEqual(wheel(-1, 230, { deltaMode: 2 }), [0, true])
})

test('smooth deltas accumulate, momentum cannot skip pages, reopening resets the gesture', () => {
  const handler = createTrayWheelHandler()
  const wheel = pager(handler)
  assert.deepEqual(wheel(-40, 0), [0, true])
  assert.deepEqual(wheel(12, 10), [0, true])
  assert.deepEqual(wheel(15, 20), [1, true])
  assert.deepEqual(wheel(50, 50), [1, true])
  assert.deepEqual(pager(handler)(50, 60), [2, true])
  assert.deepEqual(wheel(50, 250), [2, true])
})

test('vertical scroll, zoom, dragging, editing and other menus keep their own behavior', () => {
  const wheel = pager()
  for (const extra of [{ deltaY: 110 }, { ctrlKey: true }, { metaKey: true }, { buttons: 1 },
    { defaultPrevented: true }, { target: { closest: () => null } },
    { target: { closest: () => ({ querySelector: () => ({}) }) } }]) {
    assert.deepEqual(wheel(100, 0, extra), [1, false])
  }
})
