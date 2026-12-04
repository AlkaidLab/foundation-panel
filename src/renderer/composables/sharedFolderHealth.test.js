import assert from 'node:assert/strict'
import test from 'node:test'
import { useNotify } from 'foundation-ui/notify'
import { updateFolderNotice } from './sharedFolderHealth.js'
import { requestPanelPage, panelPartWanted } from './panelParts.js'

test('folder notice opens sharing, stays dismissed and clears on recovery', () => {
  const notify = useNotify()
  const strings = { folderMissing: 'Missing', sharedFolders: 'Folders', title: 'Sharing' }
  const id = 'unavailable-shared-folders'
  const rows = [{ id: 'photos', status: 'missing' }, { id: 'legacy-host' }]
  let route
  const update = rows => updateFolderNotice(notify, rows, strings, () => { route = requestPanelPage('file-sharing') })
  update(rows)
  assert.equal(notify.state.systems[id].text, 'photos · Missing')
  notify.state.systems[id].actions[0].onClick()
  assert.equal(route, 'panel-settings')
  assert.equal(panelPartWanted.value, 'sharing')
  notify.dismissSystem(id)
  update(rows)
  assert.equal(notify.state.systems[id], undefined)
  update([{ id: 'photos', status: 'ready' }])
  update(rows)
  assert.ok(notify.state.systems[id])
  update([])
  assert.equal(notify.state.systems[id], undefined)
})
