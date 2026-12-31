// MTrayPopup remounts the menu on every open, giving each opening its own gesture.
const gestures = new WeakMap()
const gestureGap = 120
const turnDistance = 24

export function onTrayWheel(event, menu) {
  const { deltaX, deltaY, deltaMode, timeStamp } = event
  if (event.defaultPrevented || event.ctrlKey || event.metaKey || event.buttons) return
  if (Math.abs(deltaX) <= Math.abs(deltaY)) return
  if (menu?.nav.model.kind !== 'pager' || menu.editing) return
  event.preventDefault()

  const direction = Math.sign(deltaX)
  if (deltaMode === 0) {
    let gesture = gestures.get(menu)
    if (!gesture || timeStamp - gesture.last > gestureGap) {
      gesture = { turned: 0, distance: 0 }
      gestures.set(menu, gesture)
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
