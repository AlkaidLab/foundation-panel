import assert from 'node:assert/strict'
import test from 'node:test'
import { nextTick } from 'vue'
import { useSearchFocus } from './searchFocus.js'

// Import just the state composable without loading the browser UI entry point.
const { useUnifiedSearch } = await import(new URL('./useUnifiedSearch.js', import.meta.resolve('foundation-ui/vue')))
const docs = ['Alpha', 'Beta'].map(title => ({ id: title, type: 'action', title, quick: true }))
const key = key => ({ key, preventDefault() {} })

test('opening and editing keep UIA on the field while Enter still chooses the first result', async () => {
  const chosen = []
  const search = useUnifiedSearch({ docs, shortcuts: false, onChoose: doc => chosen.push(doc.id) })
  const { view } = useSearchFocus(search)
  search.show()
  await nextTick()
  assert.equal(view.rows.value.length, 0)
  assert.equal(view.quick.value.length, 2)
  view.onKey(key('ArrowDown'))
  assert.equal(view.rows.value[view.active.value].doc.id, 'Beta')
  view.query.value = 'Alpha'
  await nextTick()
  assert.equal(view.rows.value.length, 0)
  assert.equal(search.rows.value.length, 1)
  view.onKey(key('Enter'))
  assert.deepEqual(chosen, ['Alpha'])
})

test('pressing the field again exits list navigation even without another focus event', async () => {
  const search = useUnifiedSearch({ docs, shortcuts: false })
  const { view, onPointerDown } = useSearchFocus(search)
  search.show()
  await nextTick()
  view.onKey(key('ArrowUp'))
  assert.equal(view.rows.value[view.active.value].doc.id, 'Beta')
  onPointerDown({ target: { closest: selector => selector.includes('.m-usearch__input') } })
  assert.equal(view.rows.value.length, 0)
  assert.equal(view.open.value, true)
  view.onKey(key('ArrowDown'))
  assert.equal(view.rows.value[view.active.value].doc.id, 'Alpha')
  view.onKey(key('Escape'))
  await nextTick()
  assert.equal(view.open.value, false)
  assert.equal(view.rows.value.length, 0)
})
