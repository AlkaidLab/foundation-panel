// Native pages never navigate the Web frame. PanelWebHost pauses its existing
// document so edits survive, and a cold start stays blank until a Web request.
import { isRemoteApprovalPath } from './webuiNavigation.js'

export const BLANK = 'about:blank'
export const isBlank = (url) => !url || url === BLANK

export function routeChanged({ to }, frame, { urlOf, webPathOf, routeForWebPath }) {
  const wanted = webPathOf(to)
  if (wanted) {
    // a Web page: the frame shows it, whatever it was doing (asleep from the overview, left blank by a window that was hidden)
    if (!isBlank(frame.url)) return null
    const path = frame.currentPath && routeForWebPath(frame.currentPath) === to ? frame.currentPath : wanted
    const url = urlOf(path)
    return url ? { kind: 'show', url, currentPath: path } : null
  }
  return null
}

/** A page of the Web UI is asked for (`path`, maybe with a hash). Returns { currentPath, url } where `url` is null when the frame stays as it is. */
export function webuiNavigated(path, frame, { urlOf }) {
  if (path === frame.currentPath && !isBlank(frame.url) && !isRemoteApprovalPath(path)) return { currentPath: path, url: null }
  return { currentPath: path, url: urlOf(path) || null }
}

// The pages of the Web that the frame shows. They are one document: a frame whose Web says that it can be told the page (`foundation-frame-go-ready`) swaps the view when told, no new address, no new document.
export const FRAMED_PATHS = Object.freeze(['/pin', '/remote-connect', '/apps', '/config', '/downloads', '/password'])
const pathnameOf = (path) => String(path || '').split(/[?#]/, 1)[0].replace(/\.html$/, '').replace(/\/$/, '') || '/'
/**
 * Whether a request for `path` is answered inside the open frame: the frame has said that it can be told the page (`goReady`), it shows a framed page of the Web (`currentPath`, not blank) and the request is for another framed page.
 * The same page again (a place inside /config is a message of its own) and anything else take the frame to a new address, as before.
 */
export function framePageGo(path, { goReady, url, currentPath }) {
  if (!goReady || isBlank(url) || !/^https?:\/\//.test(url)) return false
  const from = pathnameOf(currentPath), to = pathnameOf(path)
  return from !== to && FRAMED_PATHS.includes(from) && FRAMED_PATHS.includes(to)
}
