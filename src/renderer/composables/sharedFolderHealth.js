import { ref } from 'vue'
import { fileMapping } from '../tauri-adapter.js'

export const sharedFolders = ref([])
export const sharedFolderListError = ref(null)
let generation = 0

export async function refreshSharedFolders() {
  const request = ++generation
  try {
    const rows = await fileMapping.list()
    if (request !== generation) return
    sharedFolders.value = rows
    sharedFolderListError.value = null
  } catch (error) {
    if (request === generation) sharedFolderListError.value = error ?? new Error()
  }
}

export function forgetSharedFolder(id) {
  ++generation
  sharedFolders.value = sharedFolders.value.filter(row => row.id !== id)
}

export function folderProblem(row, strings) {
  switch (row.status) {
    case undefined:
    case null:
    case 'ready': return ''
    case 'missing': return strings.folderMissing
    case 'not_directory': return strings.folderIsFile
    case 'needs_confirmation': return strings.confirmFolder
    default: return strings.folderUnavailable
  }
}

export function updateFolderNotice(notify, rows, strings, openSharing) {
  const id = 'unavailable-shared-folders'
  const problems = rows.filter(row => folderProblem(row, strings))
  if (!problems.length) return notify.clearSystem(id)
  notify.system(id, {
    title: strings.title,
    text: problems.map(row => (row.name || row.id) + ' · ' + folderProblem(row, strings)).join('、'),
    tone: 'warn', dismissible: true,
    revision: JSON.stringify(problems.map(row => [row.id, row.status]).sort()),
    actions: [{ id: 'open-sharing', label: strings.sharedFolders, onClick: openSharing }],
  })
}
