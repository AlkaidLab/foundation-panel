// Each opening mounts a new menu. Reuse its tabs for animation and focus.
export function createTrayWheelHandler() {
  const gestures = new WeakMap()
  return (event) => {
    const { deltaX, deltaY, deltaMode, timeStamp } = event
    if (event.defaultPrevented || event.ctrlKey || event.metaKey || event.buttons) return
    if (Math.abs(deltaX) <= Math.abs(deltaY)) return
    const menu = event.target.closest?.('.m-tray-host .m-tray')
    const active = menu?.querySelector('.m-tray__dots [role="tab"][aria-selected="true"]')
    if (!active || menu.querySelector('.m-tray__foot [aria-pressed="true"]')) return
    event.preventDefault()

    // Line/page wheels report discrete steps. Pixel input can include
    // smooth trackpad motion and a long tail of small deltas.
    const direction = Math.sign(deltaX)
    if (deltaMode === 0) {
      let gesture = gestures.get(menu)
      if (!gesture || timeStamp - gesture.last > 120 || gesture.direction !== direction) {
        gesture = { direction, distance: 0, turned: false }
        gestures.set(menu, gesture)
      }
      gesture.last = timeStamp
      gesture.distance += Math.abs(deltaX)
      if (gesture.turned || gesture.distance < 24) return
      gesture.turned = true
    }
    const next = direction > 0 ? active.nextElementSibling : active.previousElementSibling
    next?.click()
  }
}
