import assert from 'node:assert/strict'
import test from 'node:test'
import { messageText, parseAction } from './aiMessage.js'

const action = { action: 'modify_config', changes: [{ key: 'fps', value: 60 }], explanation: '调整帧率' }
const json = JSON.stringify(action)
const fence = (text) => '```json\n' + text + '\n```'

for (const [format, instruction] of [['bare', json], ['fenced', fence(json)]]) {
  test(`${format} action alone uses the card explanation`, () => {
    const parsedAction = parseAction(instruction)
    assert.deepEqual(parsedAction, action)
    assert.equal(messageText({ content: instruction, parsedAction }), action.explanation)
  })

  test(`${format} action keeps surrounding Markdown and unparsed user input`, () => {
    const content = '**Plan**\n' + instruction + '\n- 60 FPS'
    assert.equal(messageText({ content, parsedAction: parseAction(content) }), '**Plan**\n\n- 60 FPS')
    assert.equal(messageText({ content }), content)
  })
}

test('only the parsed block is removed, leaving other JSON examples intact', () => {
  const example = fence('{"fps": 60}')
  const content = fence(json) + '\n' + example
  assert.equal(messageText({ content, parsedAction: parseAction(content) }), example)
  assert.equal(parseAction(example), null)
  assert.equal(messageText({ content: example }), example)
})
