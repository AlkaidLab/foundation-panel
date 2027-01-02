import test from 'node:test'
import assert from 'node:assert/strict'
import { createNotifyStore } from 'foundation-ui/notify'
import { hasUpdate } from './updateCheckError.js'
import { matchesVersion, normalizeVersion, shouldAnnounce, updateBell } from './updateNotice.js'

const version = 'v2027.101.202248.杂鱼'
const newer = 'v2027.102.120000.杂鱼'

test('skipping a version hides its reminders but keeps the manual check and later releases', () => {
  const skipped = normalizeVersion(version)
  const info = { version, is_latest: false }
  assert.equal(hasUpdate(info), true)
  assert.equal(shouldAnnounce(info, skipped), false)
  assert.equal(matchesVersion(version.slice(1), skipped), true)
  assert.equal(shouldAnnounce({ version: newer }, skipped), true)
  assert.equal(shouldAnnounce({ version: newer, is_latest: true }, skipped), false)
  assert.equal(shouldAnnounce(null, skipped), false)
})

test('dismissing the bell survives a fresh store and does not hide the next release', () => {
  const data = new Map()
  const storage = { getItem: key => data.get(key), setItem: (key, value) => data.set(key, value) }
  let notify = createNotifyStore()
  const show = v => updateBell(notify, storage, v, 'Update', 'View', () => {})
  show(version)
  assert.equal(notify.clearable.value.length, 1)
  notify.dismissSystem('update')
  notify = createNotifyStore()
  show(version.slice(1))
  assert.equal(notify.systemCount.value, 0)
  show(newer)
  assert.equal(notify.systemCount.value, 1)
  notify.dismissSystem('update')

  // Switching channels and reopening the window must preserve both dismissals.
  notify = createNotifyStore()
  show(version)
  assert.equal(notify.systemCount.value, 0)
  show(newer.replace(/^v/, 'V'))
  assert.equal(notify.systemCount.value, 0)
  show('v2027.103.120000')
  assert.equal(notify.systemCount.value, 1)
  show('')
  assert.equal(notify.systemCount.value, 0)
})
