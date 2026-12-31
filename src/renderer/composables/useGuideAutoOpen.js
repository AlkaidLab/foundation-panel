import { onScopeDispose, watch } from 'vue'
import { readProgress } from 'foundation-ui/vue/guide.js'
import { sunshine } from '../tauri-adapter.js'
import { panelVersion } from './panelVersion.js'
import { GUIDE_DISMISSED_KEY, GUIDE_STORAGE_KEY, shouldOpenGuide } from './guideData.js'

function dismissed() {
  try { return window.sessionStorage.getItem(GUIDE_DISMISSED_KEY) === '1' } catch { return false }
}

const checkHost = async () => shouldOpenGuide({
  proxyUrl: () => sunshine.getProxyUrl(),
  progress: readProgress(null, GUIDE_STORAGE_KEY),
  version: await panelVersion(),
})

// The frame starts this check once the proxy and any pending installer request have been handled.
// Leaving the startup page (including opening and closing the guide) retires even an outstanding answer.
export function useGuideAutoOpen(router, { retryMs = 8000, check = checkHost } = {}) {
  let started = false
  let stopped = false
  let timer
  const stop = () => {
    stopped = true
    clearTimeout(timer)
  }
  watch(router.nav.current, stop, { flush: 'sync', once: true })
  onScopeDispose(stop)

  const allowed = () => !stopped && router.nav.current.value !== router.ROUTES.WELCOME && !dismissed()
  const ask = async () => {
    if (!allowed()) return
    const needed = await check()
    if (needed && allowed()) router.navigate(router.ROUTES.WELCOME)
  }
  return () => {
    if (started || !allowed()) return
    started = true
    const first = ask()
    // A slow first check may still be running when the retry comes due.
    timer = setTimeout(async () => { await first; await ask() }, retryMs)
  }
}
