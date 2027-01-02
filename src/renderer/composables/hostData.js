import { createLogTail } from 'foundation-ui/diagnostics'
import { sunshine } from '../tauri-adapter.js'

// The ONE place the panel's own renderer reads the host from. Today: a native probe of the host, and the host's HTTP API through the panel's proxy, with the last answer of
// the configuration kept so the shell draws from it at once. The dedicated channel (card panel-host-channel: hostChannel.subscribe/call) replaces the inside of this file when it lands.
const KEEP = Object.freeze({ config: 'foundation.panel.host-config' })
const storage = () => { try { return globalThis.localStorage ?? null } catch { return null } }

// Share only outstanding reads. A visit after an edit must see the new data.
const pending = new Map()
let configVersion = 0
let logHost, readLogs
export const hostData = {
  read(base, path, { fresh = false } = {}) {
    const url = base.replace(/\/$/, '') + path
    if (fresh || !pending.has(url)) {
      const request = fetch(url, { signal: AbortSignal.timeout(10000) }).then((response) => {
        if (!response.ok) throw new Error(`HTTP ${response.status}`)
        return response.json()
      }).finally(() => {
        if (pending.get(url) === request) pending.delete(url)
      })
      pending.set(url, request)
    }
    return pending.get(url)
  },
  logTail(base) {
    const host = base.replace(/\/$/, '')
    if (host !== logHost) {
      logHost = host
      readLogs = createLogTail((_offset, headers) => fetch(`${host}/api/logs`, {
        headers, signal: AbortSignal.timeout(10000),
      }))
    }
    return readLogs()
  },
  /** One probe of the host by the panel's own process: it waits for the host inside the call (readiness handshake) and answers the HTTP status. */
  probe: (timeoutMs) => sunshine.probeHost(timeoutMs),
  /** The kept answer of a topic, synchronously, or null. */
  peek(topic) {
    try { const value = JSON.parse(storage()?.getItem(KEEP[topic]) || 'null'); return value && typeof value === 'object' ? value : null } catch { return null }
  },
  /** The fresh configuration of the host; kept for the next start. Rejects when the host does not answer. */
  async refreshConfig({ fresh = false } = {}) {
    if (fresh) configVersion++
    const version = configVersion
    const base = String((await sunshine.getProxyUrl()) || '').replace(/\/$/, '')
    if (version !== configVersion) return
    const value = await hostData.read(base, '/api/config', { fresh })
    if (version !== configVersion) return
    try { if (value && typeof value === 'object') storage()?.setItem(KEEP.config, JSON.stringify(value)) } catch { /* storage unavailable or full */ }
    return value
  },
}
