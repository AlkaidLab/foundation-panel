<template>
  <!-- 米塔 AI is a destination of the rail: the chat takes the whole pane (header, the conversation that scrolls, the input pinned at the bottom);
       its settings are pages behind the gear of the header -->
  <div v-if="!current" class="ai-shell">
    <header class="ai-head" :class="{ 'is-scrolled': scrolled }">
      <div class="ai-head__id">
        <h2 class="ai-head__title">{{ t.aiAssistant.title }}</h2>
        <p class="ai-head__line">{{ headLine }}</p>
      </div>
      <div class="ai-head__actions">
        <MIconButton v-if="chatHistory.length" icon="delete" :label="t.aiAssistant.clearHistory" @click="clearHistory" />
        <MIconButton icon="settings" :label="t.aiAssistant.modelConfig" @click="open('config')" />
      </div>
    </header>

    <div ref="chatContainer" class="ai-scroll" aria-live="polite" @wheel="handleChatWheel" @scroll.passive="scrolled = $event.target.scrollTop > 2">
      <div class="ai-col" data-wp-cover>
        <div v-if="chatHistory.length === 0 && !isLoading" class="ai-hint">
          <img src="/mita-pixel.png" :alt="t.aiAssistant.mitaName" class="ai-avatar ai-avatar--lg ai-avatar--pixel">
          <b>{{ t.aiAssistant.welcomeMsg }}</b>
          <MButton v-if="!config.enabled" variant="tonal" icon="settings" @click="open('config')">{{ t.aiAssistant.modelConfig }}</MButton>
          <div class="ai-examples">
            <button v-for="example in exampleQueries" :key="example" type="button" class="ai-example" :disabled="!config.enabled" @click="selectExample(example)">{{ example }}</button>
          </div>
        </div>
        <div v-for="(msg, idx) in chatHistory" :key="idx" class="ai-msg" :class="msg.role">
          <span v-if="msg.role === 'user'" class="ai-avatar ai-avatar--user"><MIcon name="person" /></span>
          <img v-else src="/mita-pixel.png" :alt="t.aiAssistant.mitaName" class="ai-avatar ai-avatar--pixel">
          <div class="ai-bubble">
            <div class="ai-text" v-html="messageHtml(msg)"></div>
            <div v-if="msg.parsedAction" class="ai-action">
              <MButton size="sm" variant="tonal" @click="applyAction(msg.parsedAction)">{{ getActionButtonText(msg.parsedAction) }}</MButton>
              <span>{{ getActionHint(msg.parsedAction) }}</span>
            </div>
            <div class="ai-footer">
              <span class="ai-time">{{ formatTime(msg.timestamp) }}</span>
              <MIconButton size="xs" icon="content_copy" :label="t.webStream.copy" @click="copyMessage(msg)" />
              <button v-if="msg.isError" type="button" class="ai-retry" :disabled="isLoading" @click="retryLastMessage">
                <MIcon name="refresh" />{{ t.aiAssistant.retry }}
              </button>
            </div>
          </div>
        </div>
        <div v-if="isLoading" class="ai-msg assistant"><img src="/mita-pixel.png" :alt="t.aiAssistant.mitaName" class="ai-avatar ai-avatar--pixel"><div class="ai-bubble"><MLoading size="28px" /></div></div>
      </div>
    </div>

    <div class="ai-dock">
      <div class="ai-composer">
        <textarea ref="chatInput" v-model="currentInput" rows="1" :placeholder="t.aiAssistant.inputPlaceholder" :disabled="!config.enabled" :aria-label="t.aiAssistant.inputPlaceholder" @keydown.enter.exact.prevent="handleSend"></textarea>
        <MButton icon="send" :loading="isLoading" :disabled="!config.enabled || !currentInput.trim()" @click="handleSend">{{ t.aiAssistant.send }}</MButton>
      </div>
    </div>
  </div>

  <MPage v-else :title="pageTitle" back :back-label="t.m3e.back" @back="back">
    <template v-if="current === 'config'">
      <MGroup>
        <MSwitchItem :model-value="config.enabled" icon="smart_toy" :title="t.aiAssistant.title" :text="config.enabled ? t.aiAssistant.enabled : t.aiAssistant.disabled" :disabled="isClearingApiKey || isToggling" :pending="isToggling" @update:model-value="setEnabled" />
        <MItem action icon="cloud" :title="t.aiAssistant.provider" :value="activeProviderLabel" @click="providerOpen = true" />
        <MPickSheet :model-value="config.provider" v-model:open="providerOpen" class="ai-picker ai-picker--provider" :title="t.aiAssistant.provider" :options="providers" v-bind="choiceLabels" @update:model-value="onProviderChange" />
        <MItem action icon="link" :title="t.aiAssistant.connection" :text="connectionLine" @click="open('connection')" />
        <MItem action icon="memory" :title="t.aiAssistant.model" :text="config.model || t.aiAssistant.modelPlaceholder" @click="open('model')" />
        <MItem action icon="tune" :title="t.settings.advanced" :text="activeProviderLabel" @click="open('advanced')" />
      </MGroup>
      <div class="m-actions-row">
        <MButton variant="tonal" icon="wifi" :loading="isLoading" @click="testConnection">{{ t.aiAssistant.testConnection }}</MButton>
        <MButton icon="save" :disabled="isClearingApiKey" @click="saveConfig()">{{ t.aiAssistant.saveConfig }}</MButton>
        <MChip v-if="isConnected" tone="ok" icon="check_circle">{{ t.aiAssistant.connected }}</MChip>
      </div>
    </template>

    <template v-else-if="current === 'connection'">
      <MGroup>
        <MFieldItem v-model="config.apiBase" :label="t.aiAssistant.apiUrl" :placeholder="basePlaceholder" />
        <MFieldItem v-model="config.apiKey" type="password" :label="t.aiAssistant.apiKey" :placeholder="config.apiKeyConfigured ? '••••••••' : 'sk-...'" :supporting="t.aiAssistant.apiKeyHint" />
        <MItem action icon="swap_horiz" :title="t.aiAssistant.apiProtocol" :value="protocolLabel" :disabled="config.provider === 'anthropic'" @click="protocolOpen = true" />
        <MPickSheet :model-value="config.compatibility" v-model:open="protocolOpen" class="ai-picker ai-picker--protocol" :title="t.aiAssistant.apiProtocol" :options="protocols" v-bind="choiceLabels" @update:model-value="changeProtocol" />
        <MItem v-if="config.apiKeyConfigured" action icon="delete" :title="t.aiAssistant.clearApiKey" :disabled="isClearingApiKey" @click="clearApiKey" />
      </MGroup>
      <div class="m-actions-row"><MButton icon="save" :disabled="isClearingApiKey" @click="saveConfig()">{{ t.aiAssistant.saveConfig }}</MButton></div>
    </template>

    <template v-else-if="current === 'advanced'">
      <MGroup>
        <MItem icon="cloud" :title="activeProviderLabel" :text="protocolLabel" />
        <MItem v-if="config.provider === 'opencode-go'" icon="forum" title="x-opencode-session" :text="labels.auto" />
        <MChoiceItem v-for="field in choices" :key="field.key" :title="field.title" :options="field.options"
          :model-value="config.providerOptions[field.key] || ''" :cancel-label="t.updateDialog.close"
          @update:model-value="setOption(field.key, $event)" />
        <template v-if="config.provider === 'openrouter' && !messagesProtocol">
          <MSwitchItem :title="labels.privacy" :model-value="config.providerOptions.dataCollection === 'deny'" @update:model-value="setOption('dataCollection', $event && 'deny')" />
          <MSwitchItem :title="labels.fallbacks" :model-value="config.providerOptions.fallbacks !== 'off'" @update:model-value="setOption('fallbacks', !$event && 'off')" />
        </template>
      </MGroup>
      <MGroup>
        <MSwitchItem :title="labels.omit" :model-value="!!config.providerOptions.omitTemperature" @update:model-value="setOption('omitTemperature', $event && 'on')" />
        <MFieldItem v-if="!config.providerOptions.omitTemperature" v-model="config.temperature" type="number" :min="0" :max="messagesProtocol ? 1 : 2" :step="0.1" :label="labels.temperature" :supporting="messagesProtocol ? '0 – 1' : '0 – 2'" />
        <MFieldItem v-model="config.max_tokens" type="number" :min="1" :max="1048576" :step="1" :label="labels.limit" supporting="1 – 1 048 576" />
      </MGroup>
      <div class="m-actions-row">
        <MButton variant="tonal" icon="restart_alt" @click="resetAdvanced">{{ t.timer.reset }}</MButton>
        <MButton icon="save" :disabled="isClearingApiKey" @click="saveConfig()">{{ t.aiAssistant.saveConfig }}</MButton>
      </div>
      <MGroup>
        <MSwitchItem icon="speed" :title="labels.abr" :text="abrNeedsSave && !abrAi.enabled ? labels.abrSaveFirst : labels.abrHint" :model-value="abrAi.enabled"
          :pending="abrSaving" :disabled="!abrReady || abrSaving || (abrNeedsSave && !abrAi.enabled)" @update:model-value="setAbrAi({ enabled: $event })" />
        <template v-if="abrAi.enabled">
          <MChoiceItem :title="labels.abrCooldown" :model-value="abrAi.cooldownSeconds" :options="abrChoices(abrAi.cooldownSeconds, [10, 30, 60, 120, 300, 600, 1800, 3600])"
            v-bind="choiceLabels" :cancel-label="t.updateDialog.close" :disabled="abrSaving" @update:model-value="setAbrAi({ cooldownSeconds: $event })" />
          <MChoiceItem :title="labels.abrHourly" :model-value="abrAi.hourlyLimit" :options="abrChoices(abrAi.hourlyLimit, [1, 3, 6, 12, 20, 30, 60, 120, 360])"
            v-bind="choiceLabels" :cancel-label="t.updateDialog.close" :disabled="abrSaving" @update:model-value="setAbrAi({ hourlyLimit: $event })" />
        </template>
        <MItem action icon="delete_sweep" :title="labels.abrClear" :text="labels.abrCacheHint"
          :disabled="abrSaving || abrClearing" @click="clearAbrCache" />
      </MGroup>
    </template>

    <template v-else-if="current === 'model'">
      <MGroup>
        <MFieldItem v-model="config.model" :label="t.aiAssistant.model" :placeholder="t.aiAssistant.modelPlaceholder" :supporting="t.aiAssistant.modelHint" />
        <MItem v-if="availableModels.length" action icon="list" :title="t.aiAssistant.availableModels" :value="config.model" @click="modelOpen = true" />
        <MPickSheet v-model="config.model" v-model:open="modelOpen" class="ai-picker ai-picker--model" :title="t.aiAssistant.availableModels" :options="modelOptions" v-bind="choiceLabels" />
        <MItem action icon="refresh" :title="t.aiAssistant.fetchModels" :text="t.aiAssistant.saveConfig + ' → ' + t.aiAssistant.fetchModels" :disabled="isFetchingModels || isClearingApiKey" @click="fetchRemoteModels" />
      </MGroup>
      <div class="m-actions-row"><MButton icon="save" @click="saveConfig()">{{ t.aiAssistant.saveConfig }}</MButton></div>
    </template>
  </MPage>
</template>

<script setup>
import { ref, nextTick, watch, computed, onMounted, onBeforeUnmount } from 'vue'
import MarkdownIt from 'markdown-it'
import { messageText } from '../composables/aiMessage.js'
import { ElMessage } from '../composables/notifyMessage.js'
import { MPage, MGroup, MItem, MPickSheet, MFieldItem, MSwitchItem, MChoiceItem, MButton, MIconButton, MChip, MIcon, MLoading, useSubpage } from 'foundation-ui/vue'
import { advancedChoices, DEFAULT_CONFIG } from '../composables/aiProviders.js'
import { useAiAssistant, AI_PROVIDERS } from '../composables/useAiAssistant.js'
import { useI18n } from '../desktop/i18n/index.js'
import { mitaOpened, MITA_PENDING_PROMPT } from '../composables/mitaState.js'

const { t } = useI18n()

const {
  config,
  needsConfiguration,
  isConnected,
  isLoading,
  isClearingApiKey,
  isToggling,
  setEnabled,
  abrAi,
  abrReady,
  abrSaving,
  abrClearing,
  abrNeedsSave,
  clearAbrCache,
  setAbrAi,
  isFetchingModels,
  chatHistory,
  currentInput,
  availableModels,
  onProviderChange,
  fetchRemoteModels,
  testConnection,
  sendMessage,
  retryLastMessage,
  applyAction,
  clearHistory,
  clearApiKey,
  saveConfig,
} = useAiAssistant()

const providerOpen = ref(false)
const protocolOpen = ref(false)
const modelOpen = ref(false)
const protocols = [
  { value: 'openai-chat', label: 'OpenAI Chat Completions' },
  { value: 'anthropic-messages', label: 'Anthropic Messages' },
]
const protocolLabel = computed(() => protocols.find((p) => p.value === config.compatibility)?.label)
const basePlaceholder = computed(() => AI_PROVIDERS.find((p) => p.value === config.provider)?.placeholder || DEFAULT_CONFIG.apiBase)
const messagesProtocol = computed(() => config.compatibility === 'anthropic-messages')
const labels = computed(() => t.value.aiAssistant.advanced)
function abrChoices(current, presets) {
  return [...new Set([...presets, current])].sort((a, b) => a - b).map(value => ({ value, label: String(value) }))
}
const choices = computed(() => Object.entries(advancedChoices(config)).map(([key, values]) => ({
  key,
  title: key === 'version' ? 'anthropic-version' : labels.value[key],
  options: ['', ...values].map((value) => ({
    value,
    label: optionLabel(value),
  })),
})))
function optionLabel(value) {
  if (!value) return labels.value.auto
  if (value === 'none') return t.value.aiAssistant.disabled
  if (value === 'bearer') return 'Authorization · Bearer'
  return labels.value[value] || t.value.aiAssistant[value] || value
}
function setOption(key, value) {
  if (value) config.providerOptions[key] = value
  else delete config.providerOptions[key]
}
function changeProtocol(value) {
  if (value === config.compatibility) return
  config.compatibility = value
  config.providerOptions = {}
  if (messagesProtocol.value && Number(config.temperature) > 1) config.temperature = DEFAULT_CONFIG.temperature
}
function resetAdvanced() {
  config.providerOptions = {}
  config.temperature = DEFAULT_CONFIG.temperature
  config.max_tokens = DEFAULT_CONFIG.max_tokens
}
const modelOptions = computed(() => availableModels.value.map((value) => ({ value, label: value })))
const choiceLabels = computed(() => ({
  searchLabel: t.value.m3e.search,
  emptyText: t.value.m3e.noResults,
  closeLabel: t.value.updateDialog.close,
}))
const providers = computed(() => AI_PROVIDERS.map(({ value, label }) => ({
  value,
  label: value === 'custom' ? t.value.aiAssistant.customProvider : label,
})))
// the caption bar's Mita button shows an unread answer only while the chat is closed
onMounted(() => {
  mitaOpened(true)
  let pending = ''
  try { pending = sessionStorage.getItem(MITA_PENDING_PROMPT) || ''; sessionStorage.removeItem(MITA_PENDING_PROMPT) } catch { /* nothing handed over */ }
  if (pending) { currentInput.value = pending; nextTick(handleSend) }
})
onBeforeUnmount(() => mitaOpened(false))
const chatContainer = ref(null)
const scrolled = ref(false) // the header gains its surface only when the conversation scrolls under it
const chatInput = ref(null)
const { current, open, back } = useSubpage('ai')
// the chat page opens first; a banner on it leads to the settings when the assistant is not set up yet
const connectionLine = computed(() => {
  let host = ''
  try { host = new URL(config.apiBase).host } catch { host = config.apiBase || '' }
  return [host, config.apiKeyConfigured ? '••••' : ''].filter(Boolean).join(' · ') || '—'
})
const headLine = computed(() => (config.enabled ? [activeProviderLabel.value, config.model].filter(Boolean).join(' · ') : t.value.aiAssistant.disabled))
const pageTitle = computed(() => ({ config: t.value.aiAssistant.modelConfig, connection: t.value.aiAssistant.connection, model: t.value.aiAssistant.model, advanced: t.value.settings.advanced }[current.value] || t.value.aiAssistant.title))
const markdown = new MarkdownIt({
  breaks: true,
  html: false,
  linkify: false,
  typographer: false,
})

const isChatting = computed(() => chatHistory.value.length > 0 || isLoading.value)
const activeProviderLabel = computed(
  () => providers.value.find((provider) => provider.value === config.provider)?.label || config.provider,
)

// 示例问题
const exampleQueries = computed(() => [
  t.value.aiAssistant.exampleQueries.addKeyboardCmd,
  t.value.aiAssistant.exampleQueries.closeGameBar,
  t.value.aiAssistant.exampleQueries.highPerfPlan,
  t.value.aiAssistant.exampleQueries.optimizeGame,
  t.value.aiAssistant.exampleQueries.toggleHdr,
  t.value.aiAssistant.exampleQueries.checkLogs,
  t.value.aiAssistant.exampleQueries.analyzeConnection,
])

/**
 * 获取操作按钮文案
 */
function getActionButtonText(action) {
  const map = {
    add_menu_cmd: t.value.aiAssistant.actions.addMenuCmd,
    add_prep_cmd: t.value.aiAssistant.actions.addPrepCmd,
    enhance_apps: t.value.aiAssistant.actions.enhanceApps,
    modify_config: t.value.aiAssistant.actions.modifyConfig,
  }
  return map[action.action] || t.value.aiAssistant.actions.apply
}

/**
 * 获取操作提示文案
 */
function getActionHint(action) {
  const appName = action.app_name || 'Desktop'
  const count = action.commands?.length || action.changes?.length || action.apps?.length || 0
  const map = {
    add_menu_cmd: t.value.aiAssistant.actionHints.addMenuCmd.replace('{count}', count).replace('{appName}', appName),
    add_prep_cmd: t.value.aiAssistant.actionHints.addPrepCmd.replace('{count}', count).replace('{appName}', appName),
    enhance_apps: t.value.aiAssistant.actionHints.enhanceApps.replace('{count}', count),
    modify_config: t.value.aiAssistant.actionHints.modifyConfig.replace('{count}', count),
  }
  return map[action.action] || ''
}

/**
 * 发送消息
 */
async function handleSend() {
  if (!currentInput.value.trim() || isLoading.value) return
  const accepted = await sendMessage(currentInput.value)
  if (!accepted) return
  await nextTick()
  scrollToBottom()
}

/**
 * 选择示例问题并交给用户确认
 */
function selectExample(text) {
  currentInput.value = text
  nextTick(() => chatInput.value?.focus())
}

/**
 * 滚动到底部
 */
function scrollToBottom() {
  if (chatContainer.value) {
    chatContainer.value.scrollTop = chatContainer.value.scrollHeight
  }
}

/**
 * Keep horizontal scrolling local to code blocks and support both a mouse
 * tilt wheel (deltaX) and Shift + wheel in WebView/Chromium.
 */
function handleChatWheel(event) {
  const rawDelta = Math.abs(event.deltaX) > 0.01 ? event.deltaX : event.shiftKey ? event.deltaY : 0
  if (!rawDelta) return

  const eventTarget = event.target instanceof Element ? event.target : null
  const codeBlock = eventTarget?.closest('pre')
  const scrollTarget = codeBlock?.scrollWidth > codeBlock?.clientWidth ? codeBlock : chatContainer.value
  if (!scrollTarget || scrollTarget.scrollWidth <= scrollTarget.clientWidth) return

  const multiplier = event.deltaMode === WheelEvent.DOM_DELTA_LINE
    ? 24
    : event.deltaMode === WheelEvent.DOM_DELTA_PAGE
      ? scrollTarget.clientWidth
      : 1
  const previousScrollLeft = scrollTarget.scrollLeft
  scrollTarget.scrollLeft += rawDelta * multiplier

  if (scrollTarget.scrollLeft !== previousScrollLeft) event.preventDefault()
}

/**
 * Render readable Markdown. Once an action is parsed, its machine-readable
 * JSON is represented by the action card instead of being dumped into chat.
 */
const rendered = new WeakMap()
function messageHtml(msg) {
  // Streaming updates edit the same message object in place.
  const { content, parsedAction } = msg
  const action = !!parsedAction
  const explanation = parsedAction?.explanation
  const cached = rendered.get(msg)
  if (cached && cached.content === content && cached.action === action && cached.explanation === explanation) return cached.html
  const html = markdown.render(messageText(msg))
  rendered.set(msg, { content, action, explanation, html })
  return html
}

async function copyMessage(msg) {
  try {
    await navigator.clipboard.writeText(messageText(msg))
    ElMessage.success(t.value.webStream.copied)
  } catch {
    ElMessage.warning(t.value.webStream.copyFailed)
  }
}

/**
 * 格式化时间
 */
function formatTime(ts) {
  if (!ts) return ''
  const d = new Date(ts)
  return `${d.getHours().toString().padStart(2, '0')}:${d.getMinutes().toString().padStart(2, '0')}`
}

// 自动滚动到底部
watch(
  () => chatHistory.value.length,
  () => {
    nextTick(scrollToBottom)
  },
)

</script>


<style src="./AiAssistant.css"></style>
