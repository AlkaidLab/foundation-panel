import { hasUpdate } from './updateCheckError.js'

const DISMISSED = 'sunshine-dismissed-update-notice'
export const normalizeVersion = (version) => version?.replace(/^[vV]/, '') || ''
export const matchesVersion = (version, saved) => !!saved && normalizeVersion(version) === saved
export const shouldAnnounce = (info, skipped) => hasUpdate(info) && !matchesVersion(info.version, skipped)

// Closing the bell notification only silences this version in the notification list.
// Skipping a release also suppresses the automatic sheet, home and tray.
export function updateBell(notify, storage, version, title, label, open) {
  const key = `${DISMISSED}:${normalizeVersion(version)}`
  // Also respect the single version saved by earlier builds.
  if (!version || storage.getItem(key) === '1' || matchesVersion(version, storage.getItem(DISMISSED))) {
    notify.clearSystem('update')
    return
  }
  notify.system('update', {
    tone: 'info', icon: 'system_update_alt', dismissible: true, revision: version, title,
    actions: [{ id: 'open', label, onClick: open }],
    onDismiss: () => storage.setItem(key, '1'),
  })
}
