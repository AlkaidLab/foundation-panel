import { BUTTON } from './controllerButtons.js'

const CHANNEL = 'foundation-desktop-panel-visit'

// Only the big-screen window which opened this visit can bring itself back.
// A newly mounted panel announces itself in case it missed the initial offer.
export function offerPanelReturn(returnToDesktop) {
  const channel = new BroadcastChannel(CHANNEL)
  let closed = false
  let returning = false
  function close() {
    if (closed) return
    closed = true
    channel.postMessage('ended')
    channel.close()
    window.removeEventListener('focus', close)
    window.removeEventListener('pagehide', close)
  }
  channel.onmessage = async ({ data }) => {
    if (data === 'ready') channel.postMessage('offered')
    if (data !== 'back' || returning || document.hasFocus()) return
    returning = true
    try {
      await returnToDesktop()
      close()
    } catch {
      returning = false // A failed activation can be retried with B.
    }
  }
  channel.postMessage('offered')
  window.addEventListener('focus', close)
  window.addEventListener('pagehide', close)
  return close
}

export function listenForPanelReturn(setAvailable) {
  const channel = new BroadcastChannel(CHANNEL)
  let timer = null
  const held = new Set()
  function stop() {
    clearInterval(timer)
    timer = null
    held.clear()
    setAvailable(false)
  }
  function poll() {
    if (!document.hasFocus()) { held.clear(); return }
    const pads = Array.from(navigator.getGamepads?.() || []).filter(pad => pad?.connected)
    for (const index of held) {
      if (!pads.some(pad => pad.index === index)) held.delete(index)
    }
    for (const pad of pads) {
      if (pad.buttons[BUTTON.B]?.pressed) held.add(pad.index)
      else if (held.delete(pad.index)) channel.postMessage('back')
    }
  }
  channel.onmessage = ({ data }) => {
    if (data === 'offered' && timer === null) {
      timer = setInterval(poll, 32)
      setAvailable(true)
    }
    if (data === 'ended') stop()
  }
  channel.postMessage('ready')
  return {
    back: () => channel.postMessage('back'),
    dispose() { stop(); channel.close() },
  }
}
