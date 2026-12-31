import assert from 'node:assert/strict'
import test from 'node:test'
import { readFileSync } from 'node:fs'
import { runInNewContext } from 'node:vm'
import { effectScope, nextTick, onScopeDispose, reactive, shallowRef, watch } from 'vue'
import { postToFrame } from './frameOrigin.js'

const script = readFileSync(new URL('../../../src-tauri/inject-script.js', import.meta.url), 'utf8')

test('remote grants cover the injected WebUI integration without unrelated host commands', () => {
  const permissions = JSON.parse(readFileSync(new URL('../../../src-tauri/webui-permissions.json', import.meta.url), 'utf8'))
  for (const [, command] of script.matchAll(/\binvoke\('([^']+)'/g)) {
    assert.ok(permissions.includes(`allow-${command.replaceAll('_', '-')}`), command)
  }
  for (const command of ['launch-game', 'capture-screenshot', 'install-update', 'restart-as-admin', 'quick-share-folder', 'list-file-mappings', 'update-file-mapping', 'delete-file-mapping']) {
    assert.ok(!permissions.includes(`allow-${command}`), command)
  }
})

function createHarness({ pathname = '/config', hash = '', embedded = true, storage = new Map() } = {}) {
  const messages = []
  const listeners = {}
  const tabs = []
  const location = { pathname, search: '', hash, ancestorOrigins: ['http://tauri.localhost'] }
  const document = {
    referrer: 'http://tauri.localhost/',
    readyState: 'complete',
    documentElement: { dataset: {}, getAttribute: () => null, style: {} },
    body: {},
    querySelectorAll: () => tabs,
    querySelector: () => logoutButton,
  }
  let logoutButton = null
  let mutations
  const historyCalls = []
  const history = {
    state: { from: 'panel-settings' },
    replaceState: (...args) => {
      historyCalls.push(args)
      location.hash = ''
    },
  }
  const window = {
    addEventListener: (type, handler) => {
      listeners[type] = handler
    },
  }
  window.parent = embedded ? { postMessage: (...args) => messages.push(args) } : window
  window.postMessage = (...args) => messages.push(args)
  runInNewContext(script, {
    Event,
    window,
    document,
    location,
    history,
    URL,
    localStorage: { getItem: key => storage.get(key), setItem: (key, value) => storage.set(key, value) },
    MutationObserver: class {
      constructor(callback) {
        mutations = callback
      }
      observe() {}
    },
  })
  const sendContext = (overrides = {}) =>
    listeners.message({
      source: window.parent,
      origin: 'http://tauri.localhost',
      data: { type: 'native-navigation-context', source: 'sunshine-control-panel', unified: true },
      ...overrides,
    })
  return {
    window,
    document,
    messages,
    tabs,
    history,
    historyCalls,
    location,
    sendContext,
    mutate: () => mutations?.(),
    setLogoutButton: (button) => {
      logoutButton = button
    },
  }
}

test('only the trusted native parent enables embedded navigation', () => {
  const h = createHarness()
  assert.equal(h.messages.at(-1)[0].type, 'native-navigation-context-request')
  assert.equal(h.messages.at(-1)[1], 'http://tauri.localhost')
  h.sendContext({ source: {} })
  h.sendContext({ origin: 'https://evil.example' })
  h.sendContext({ data: { type: 'native-navigation-context', source: 'other', unified: true } })
  assert.equal(h.document.documentElement.dataset.sunshineNavigation, undefined)
  h.sendContext()
  assert.equal(h.document.documentElement.dataset.sunshineNavigation, 'unified')
  const standalone = createHarness({ embedded: false })
  assert.equal(
    standalone.messages.some(([message]) => message.type === 'native-navigation-context-request'),
    false,
  )
  standalone.sendContext()
  assert.equal(standalone.document.documentElement.dataset.sunshineNavigation, undefined)
})

test('an embedded page follows the full panel locale and a reload does not trigger another reload', () => {
  const key = 'foundation-ui.locale'
  const storage = new Map([[key, 'en']])
  for (const locale of ['fr', 'zh_TW', 'pt_BR']) {
    const data = { type: 'locale-sync', locale }
    const frame = createHarness({ storage })
    let reloads = 0
    frame.location.reload = () => { reloads++ }
    frame.sendContext({ data, source: {} })
    frame.sendContext({ data, origin: 'https://example.org' })
    assert.equal(reloads, 0)
    frame.sendContext({ data })
    assert.equal(storage.get(key), locale)
    assert.equal(reloads, 1)
    const reopened = createHarness({ storage })
    reopened.location.reload = () => assert.fail('the language already matches')
    reopened.sendContext({ data })
  }
})

test('the Panel no longer drives the WebUI log out: #logout opens nothing and leaves the address alone', () => {
  const h = createHarness({ pathname: '/password', hash: '#logout' })
  h.setLogoutButton({ click: () => assert.fail('the Panel must not click the WebUI log out') })
  h.sendContext()
  h.mutate()
  assert.equal(h.historyCalls.length, 0)
  assert.doesNotMatch(script, /logout/i, 'the injected script has no log out branch left')
})

test('embedded config tabs scroll horizontally without moving the page and restore the original behavior on revocation', () => {
  const h = createHarness()
  const scrolls = []
  const list = {
    scrollWidth: 1000,
    clientWidth: 300,
    scrollLeft: 20,
    getBoundingClientRect: () => ({ left: 0 }),
    scrollTo: (options) => scrolls.push(options),
  }
  const original = () => assert.fail('vertical scrolling must not run in embedded mode')
  const tab = {
    scrollIntoView: original,
    closest: () => list,
    getBoundingClientRect: () => ({ left: 270, width: 80 }),
  }
  h.tabs.push(tab)
  h.sendContext()
  tab.scrollIntoView({ behavior: 'smooth', block: 'nearest' })
  assert.equal(scrolls[0].left, 180)
  assert.equal(scrolls[0].behavior, 'smooth')
  list.scrollWidth = 300
  tab.scrollIntoView()
  assert.equal(scrolls.length, 1)
  h.mutate()
  h.sendContext({ data: { type: 'native-navigation-context', source: 'sunshine-control-panel', unified: false } })
  assert.equal(tab.scrollIntoView, original)
  assert.equal(h.document.documentElement.dataset.sunshineNavigation, undefined)
})

test('only the trusted parent can pause a retained frame and repeated messages are inert', () => {
  const { sendContext, document, window } = createHarness()
  const changes = []
  document.dispatchEvent = (event) => changes.push([event.type, !!document.hidden])
  const data = { type: 'foundation-frame-visible', visible: false }
  sendContext({ data, source: {} })
  sendContext({ data, origin: 'https://other.example' })
  sendContext({ data: { ...data, visible: 1 } })
  assert.deepEqual(changes, [])
  sendContext({ data })
  sendContext({ data })
  assert.equal(document.visibilityState, 'hidden')
  sendContext({ data: { ...data, visible: true } })
  assert.deepEqual(changes, [['visibilitychange', true], ['visibilitychange', false]])
  assert.equal(Object.hasOwn(document, 'hidden'), false)
  const native = []
  window.__setWebviewVisibility = (visible) => native.push(visible)
  sendContext({ data })
  assert.deepEqual(native, [false])
})

test('the Web host forwards both window and route visibility to the same embedded document', async (t) => {
  const child = createHarness({ pathname: '/remote-connect' })
  const changes = []
  child.document.dispatchEvent = () => changes.push(!!child.document.hidden)
  child.location.reload = () => assert.fail('visibility must not reload the document')
  const iframe = Object.freeze({
    src: 'http://127.0.0.1:48081/remote-connect',
    contentWindow: { postMessage: (data, origin) => {
      assert.equal(origin, 'http://127.0.0.1:48081')
      child.sendContext({ data })
    } },
  })
  const document = new EventTarget()
  const setHidden = (hidden) => {
    document.hidden = hidden
    document.dispatchEvent(new Event('visibilitychange'))
  }
  const props = reactive({ page: 'web-remote-connect' })
  const host = Object.assign(new EventTarget(), { querySelector: () => iframe })
  const source = readFileSync(new URL('../components/PanelWebHost.vue', import.meta.url), 'utf8')
    .split('<script setup>')[1].split('</script>')[0].replace(/^import .*\n/gm, '')
  let mount
  const scope = effectScope()
  t.after(() => scope.stop())
  const hostRef = scope.run(() => runInNewContext(source + '\nhost', {
    ref: shallowRef, watch, nextTick, inject: () => null, defineProps: () => props,
    onMounted: fn => { mount = fn }, onBeforeUnmount: onScopeDispose,
    postToFrame, document, window: new EventTarget(), setTimeout, clearTimeout, performance,
    MutationObserver: class { observe() {} disconnect() {} },
  }))
  hostRef.value = host
  document.hidden = true
  mount()
  setHidden(false)
  setHidden(true)
  setHidden(true)
  props.page = ''
  await nextTick()
  setHidden(false)
  assert.deepEqual(changes, [true, false, true], 'the window returned to a native page')
  props.page = 'web-remote-connect'
  await nextTick()
  assert.deepEqual(changes, [true, false, true, false])
  scope.stop()
  setHidden(true)
  assert.equal(changes.length, 4)
})
