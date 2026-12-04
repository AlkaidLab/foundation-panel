import { ref } from 'vue'
import { isTauriRuntime, tauriInvoke } from './useTauri.js'

export const DESKTOP_SETTINGS_KEY = 'sunshine-desktop-settings'
export const DESKTOP_SETTINGS_UPDATED = 'desktop-settings-updated'

export const defaultDesktopSettings = {
  autoStart: true,
  startMinimized: true,
  autoStartSunshine: true,
  notifications: true,
  connectionNotify: true,
  updateNotify: true,
  devMode: false,
  logLevel: 'info',
  textContextEnabled: true,
  clipboardFilesEnabled: true,
  clipboardSyncEnabled: true,
  // a change of the monitor's scale gives the window its size in DIPs back (src-tauri windows/lifecycle/display.rs); no switch on a page yet: set in the settings file
  keepWindowSizeOnDpiChange: false,
}

export const desktopSettings = ref({ ...defaultDesktopSettings })
export const desktopSettingsStatus = ref(null)

function normalize(settings = {}) {
  return {
    ...defaultDesktopSettings,
    ...settings,
    logLevel: ['error', 'warn', 'info', 'debug', 'trace'].includes(settings.logLevel)
      ? settings.logLevel
      : defaultDesktopSettings.logLevel,
  }
}

function persistLocal(settings) {
  try {
    localStorage.setItem(DESKTOP_SETTINGS_KEY, JSON.stringify(settings))
  } catch {
    // ignore storage failures
  }
}

/** The reason of a failed command: a Tauri command that returns Err(String) rejects with the bare string, not an Error. */
export function failureReason(error) {
  return String(error?.message || (typeof error === 'string' ? error : '')).trim()
}

function loadLocal() {
  try {
    const saved = localStorage.getItem(DESKTOP_SETTINGS_KEY)
    return saved ? normalize(JSON.parse(saved)) : { ...defaultDesktopSettings }
  } catch {
    return { ...defaultDesktopSettings }
  }
}

export async function loadDesktopSettings() {
  try {
    const response = await tauriInvoke('get_desktop_settings')
    desktopSettings.value = normalize(response.settings)
    desktopSettingsStatus.value = response.status || null
    persistLocal(desktopSettings.value)
  } catch {
    desktopSettings.value = loadLocal()
    desktopSettingsStatus.value = null
  }
  return desktopSettings.value
}

export async function saveDesktopSettings(nextSettings) {
  const normalized = normalize(nextSettings)
  if (!(await isTauriRuntime())) {
    desktopSettings.value = normalized
    desktopSettingsStatus.value = 'local'
    persistLocal(desktopSettings.value)
    window.dispatchEvent(new CustomEvent(DESKTOP_SETTINGS_UPDATED, { detail: desktopSettings.value }))
    return { settings: desktopSettings.value, status: desktopSettingsStatus.value }
  }

  const previous = { ...desktopSettings.value }
  let response = null
  try {
    response = await tauriInvoke('save_desktop_settings', { settings: normalized })
    desktopSettings.value = normalize(response.settings)
    desktopSettingsStatus.value = response.status || null
  } catch (e) {
    desktopSettings.value = previous
    throw e
  }
  persistLocal(desktopSettings.value)
  window.dispatchEvent(new CustomEvent(DESKTOP_SETTINGS_UPDATED, { detail: desktopSettings.value }))
  return response
}

export async function requestNotificationPermission(settings = desktopSettings.value) {
  if (!settings.notifications || !('Notification' in window)) return false
  if (Notification.permission === 'granted') return true
  if (Notification.permission === 'denied') return false
  return (await Notification.requestPermission()) === 'granted'
}

export function showDesktopNotification(title, body, settings = desktopSettings.value) {
  if (!settings.notifications || !('Notification' in window) || Notification.permission !== 'granted') {
    return false
  }
  new Notification(title, { body })
  return true
}
