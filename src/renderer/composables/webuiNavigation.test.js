import assert from 'node:assert/strict'
import test from 'node:test'
import { getWebuiPage, isWebuiNavigationPath } from './webuiNavigation.js'

test('sidebar tracks WebUI aliases, nested pages, and query/hash navigation', () => {
  assert.equal(getWebuiPage('/index.html')?.id, 'overview')
  assert.equal(getWebuiPage('/apps.html?sort=name')?.id, 'apps')
  assert.equal(getWebuiPage('/config#input')?.id, 'stream-settings')
  assert.equal(getWebuiPage('/apps/edit')?.id, 'apps')
  assert.equal(getWebuiPage('/pin')?.id, 'pairing')
  assert.equal(getWebuiPage('/remote-connect')?.id, 'remote-connect')
  assert.equal(getWebuiPage('/apps-malicious'), null)
  assert.equal(getWebuiPage('/password'), null)
})

test('shell can request only known local destinations', () => {
  for (const path of ['/', '/apps', '/pin', '/pin#pairing', '/pin#pairing-qr', '/pin#pairing-remote', '/remote-connect', '/config', '/password', '/troubleshooting'])
    assert.equal(isWebuiNavigationPath(path), true)
  for (const path of [
    'https://evil.example',
    '//evil.example',
    '/config/../../logout',
    '/unknown',
    '/pin#pairing?unexpected=1',
    '/pin#pairing-remote?invite=unexpected',
    '/password#logout',
    '/password#logout-now',
    '/password?redirect=https://evil.example',
    null,
  ])
    assert.equal(isWebuiNavigationPath(path), false)
})

test('remote approval accepts only a specific local request', () => {
  const path = `/pin?remoteApproval=${'a'.repeat(64)}`
  assert.equal(isWebuiNavigationPath(path), true)
  assert.equal(isWebuiNavigationPath(path + '&approve=true'), false)
  assert.equal(isWebuiNavigationPath('/pin?remoteApproval=../config'), false)
})

test('a place in the stream settings is a known destination, anything else after /config# is not', () => {
  for (const path of ['/config#tab=general', '/config#tab=display&sub=hdr&focus=hdr_prep', '/config#tab=network&focus=port'])
    assert.equal(isWebuiNavigationPath(path), true)
  for (const path of ['/config#tab=../logout', '/config#tab=display&sub=a b', '/config#tab=audio&focus=x;y', '/config#tab=', '/apps#tab=display'])
    assert.equal(isWebuiNavigationPath(path), false)
})
