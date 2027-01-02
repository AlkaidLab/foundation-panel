import './_testing/foundationUi.mjs'
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import test from 'node:test'
import { effectScope } from 'vue'

const { useGuideAutoOpen } = await import('./useGuideAutoOpen.js')
const { ROUTES, useRouter } = await import('./useRouter.js')
const { GUIDE_DISMISSED_KEY } = await import('./guideData.js')
const settle = () => new Promise(setImmediate)

function setup(t, check) {
  t.mock.timers.enable({ apis: ['setTimeout'] })
  const router = useRouter()
  router.goHome()
  const scope = effectScope()
  const start = scope.run(() => useGuideAutoOpen(router, { check }))
  t.after(() => scope.stop())
  return { router, start, stop: () => scope.stop(), retry: () => t.mock.timers.tick(8000) }
}

test('a slow startup check and its retry never overlap or replace a guide already on the account step', async (t) => {
  const answer = Promise.withResolvers()
  let calls = 0
  const { router, start, retry } = setup(t, () => { calls++; return answer.promise })
  start()
  start()
  retry()
  assert.equal(calls, 1)
  router.navigate(ROUTES.WELCOME)
  const entry = router.nav.top.value
  router.navigate(ROUTES.WELCOME)
  answer.resolve(true)
  await settle()
  assert.equal(calls, 1)
  assert.equal(router.nav.top.value, entry)
  router.goBack()
  assert.equal(router.nav.current.value, ROUTES.HOME)
})

test('a failed check that outlasts the retry delay gets one more chance to open the guide', async (t) => {
  const answer = Promise.withResolvers()
  let calls = 0
  const { router, start, retry } = setup(t, () => ++calls === 1 ? answer.promise : true)
  start()
  retry()
  assert.equal(calls, 1)
  answer.resolve(false)
  await settle()
  assert.equal(router.nav.current.value, ROUTES.WELCOME)
  router.goBack()
  retry()
  assert.equal(calls, 2)
  assert.equal(router.nav.current.value, ROUTES.HOME)
})

test('opening and leaving the guide retires an outstanding check even without session storage', async (t) => {
  const answer = Promise.withResolvers()
  const { router, start, retry } = setup(t, () => answer.promise)
  start()
  router.navigate(ROUTES.WELCOME)
  router.goBack()
  answer.resolve(true)
  retry()
  await settle()
  assert.equal(router.nav.current.value, ROUTES.HOME)
})

for (const reason of ['dismissal', 'unmount', 'navigation']) {
  test(`an answer after ${reason} cannot open the guide`, async (t) => {
    const answer = Promise.withResolvers()
    const { router, start, stop, retry } = setup(t, () => answer.promise)
    start()
    if (reason === 'dismissal') {
      globalThis.window = { sessionStorage: { getItem: key => key === GUIDE_DISMISSED_KEY ? '1' : null } }
      t.after(() => { delete globalThis.window })
    }
    if (reason === 'unmount') stop()
    if (reason === 'navigation') router.navigate(ROUTES.WEB_REMOTE_CONNECT)
    const entry = router.nav.top.value
    answer.resolve(true)
    retry()
    await settle()
    assert.equal(router.nav.top.value, entry)
  })
}

test('the installer gets the first chance to start a fresh guide, even on a welcome URL', (t) => {
  const { router, start } = setup(t, () => assert.fail('the guide is already open'))
  router.navigate(ROUTES.WELCOME)
  start()
  const frame = readFileSync(new URL('../components/SunshineFrame.vue', import.meta.url), 'utf8')
  assert.match(frame, /if \(!await takeStartGuide\(\)\) \{\s+if \(welcomeRequested\) openWelcome\(\)\s+else sidebarMenuRef\.value\?\.checkGuideOnStartup/)
  const sidebar = readFileSync(new URL('../components/SidebarMenu.vue', import.meta.url), 'utf8')
  assert.match(sidebar, /armStartGuide\(\)\s+guideRun\.value \+= 1\s+openWelcome\(\)/)
  assert.match(sidebar, /<Welcome [^>]*:key="guideRun"/)
})
