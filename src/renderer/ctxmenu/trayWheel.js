// MTrayPopup remounts the menu on every open, giving each opening its own gesture.
const gestures = new WeakMap()
const gestureGap = 120
const turnDistance = 24
const repeatGap = 50

// WebView2 can report mouse notches in pixels. A whole Windows wheel tick
// (120 units) is a hint, not a device ID. Without it, require a pause
// between identical horizontal pulses before treating them as separate steps.
function pixelStep({ deltaX, deltaY, wheelDeltaX }) {
  if (deltaY || Math.abs(deltaX) < turnDistance) return 0
  if (wheelDeltaX && wheelDeltaX % 120 !== 0) return 0
  return Math.abs(deltaX)
}

export function onTrayWheel(event, menu) {
  const { deltaX, deltaY, deltaMode, timeStamp } = event
  if (event.defaultPrevented || event.ctrlKey || event.metaKey || event.buttons) return
  if (Math.abs(deltaX) <= Math.abs(deltaY)) return
  if (menu?.nav.model.kind !== 'pager' || menu.editing) return
  event.preventDefault()

  const direction = Math.sign(deltaX)
  if (deltaMode === 0) {
    let gesture = gestures.get(menu)
    const step = pixelStep(event)
    const gap = gesture ? timeStamp - gesture.last : Infinity
    const repeat = step && step === gesture?.step && (event.wheelDeltaX || gap >= repeatGap)
    if (!gesture || gap > gestureGap || repeat) {
      gesture = { turned: 0, distance: 0, step }
      gestures.set(menu, gesture)
    } else {
      // Once the stream looks smooth, keep its whole tail together.
      gesture.step = 0
    }
    gesture.last = timeStamp
    // Ignore momentum in the committed direction. Only a sustained reversal
    // can change it; a small opposite delta must not unlock another page.
    if (direction === gesture.turned) {
      gesture.distance = 0
      return
    }
    gesture.distance += deltaX
    if (Math.abs(gesture.distance) < turnDistance) return
    gesture.turned = direction
    gesture.distance = 0
  } else {
    // Line and page events are discrete steps.
    gestures.delete(menu)
  }
  menu.go(menu.nav.index + direction)
}
