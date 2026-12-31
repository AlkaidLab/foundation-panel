function matchAction(message) {
  try {
    const jsonMatch = message.match(/```json\s*([\s\S]*?)\s*```/) || message.match(/(\{[\s\S]*"action"[\s\S]*\})/)
    if (!jsonMatch) return null

    const action = JSON.parse(jsonMatch[1])
    const validActions = ['add_menu_cmd', 'add_prep_cmd', 'modify_config', 'enhance_apps']
    if (validActions.includes(action.action)) return { action, index: jsonMatch.index, length: jsonMatch[0].length }
    return null
  } catch {
    return null
  }
}

export function parseAction(message) {
  return matchAction(message)?.action ?? null
}

// Only an action already shown as a card is omitted from the rendered and copied Markdown.
export function messageText({ content, parsedAction }) {
  if (!content || !parsedAction) return content || ''
  const match = matchAction(content)
  if (!match || match.action.action !== parsedAction.action) return content
  const text = (content.slice(0, match.index) + content.slice(match.index + match.length)).trim()
  return text || parsedAction.explanation || ''
}
