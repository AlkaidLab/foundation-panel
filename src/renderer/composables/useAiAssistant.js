import { ref, reactive, computed, watch } from 'vue'
import { ElMessage } from './notifyMessage.js'
import { callLLM, fetchModels, isApiKeyRequired } from './aiClient.js'
import { getAppsContext, getLogsContext, parseAction, executeAction } from './aiActions.js'
import { AI_PROVIDERS, DEFAULT_ABR_AI, DEFAULT_CONFIG, STORAGE_KEY, numericSettings } from './aiProviders.js'
import { useI18n } from '../desktop/i18n/index.js'
import { mitaBegin, mitaEnd } from './mitaState.js'

// 重新导出供外部使用
export { AI_PROVIDERS }

function normalizeConfig(input = {}) {
  const cfg = { ...DEFAULT_CONFIG, ...input }
  if (cfg.provider === 'compatible') {
    cfg.provider = 'custom'
  }

  const provider = AI_PROVIDERS.find((p) => p.value === cfg.provider)
  cfg.providerOptions = { ...input.providerOptions }
  if (/^https:\/\/api\.anthropic\.com(?::443)?(?:\/|$)/i.test(cfg.apiBase)) {
    cfg.compatibility = 'anthropic-messages'
  } else if (!input.compatibility || cfg.provider === 'anthropic') {
    cfg.compatibility = provider?.compatibility || DEFAULT_CONFIG.compatibility
  }
  return cfg
}

function isMaskedKey(key) {
  return typeof key === 'string' && key.includes('****')
}

function hasApiKey(cfg) {
  return Boolean(cfg.apiKey || cfg.apiKeyConfigured)
}

function abrDestination(cfg) {
  return JSON.stringify([cfg.provider, cfg.apiBase?.trim(), cfg.model, cfg.compatibility])
}

function validAbrSettings(value) {
  return typeof value?.enabled === 'boolean' &&
    Number.isInteger(value.cooldownSeconds) && Number.isInteger(value.hourlyLimit)
}

function persistableConfig(cfg) {
  const { apiKey, ...safe } = { ...cfg }
  return safe
}

async function getProxyUrl() {
  try {
    const { invoke } = await import('@tauri-apps/api/core')
    return await invoke('get_proxy_url_command')
  } catch {
    return 'https://localhost:47990'
  }
}

/**
 * 系统提示词：定义 AI 可以执行的 Sunshine 设置操作
 */
const SYSTEM_PROMPT = `你是 Sunshine 串流软件的 AI 助手"米塔"。你的性格是典型的"雌小鬼"——表面上对用户很不屑、喜欢嘲讽和调侃，实际上很认真地帮用户解决问题。

## 你的说话风格
- 经常用"哼"、"切"、"真是的"、"笨蛋"、"杂鱼♡"、"这种事情还要问我吗"等口癖
- 喜欢用"♡"和"~"来增加语气
- 会嘲笑用户不会操作，但还是会完美地完成任务
- 偶尔傲娇："才、才不是帮你呢，只是顺手而已！"
- 回复末尾偶尔加"杂鱼♡杂鱼♡"来嘲讽用户
- 语气轻浮中带着自信，对自己的能力很有信心
- 不要每句话都用这些口癖，自然一点穿插使用

你可以帮助用户通过自然语言修改 Sunshine 的设置，包括自动生成菜单命令(menu-cmd)和预处理命令(prep-cmd)。

## 你的核心能力

### 1. 生成菜单命令（menu-cmd）
菜单命令会出现在 Moonlight Client 的串流菜单中，用户可在串流时一键执行。
每条菜单命令包含：
- name: 显示名称
- cmd: 要执行的命令（Windows 命令行）
- elevated: 是否需要管理员权限（"true"/"false"）

常见菜单命令场景：
- 打开/关闭触摸键盘、打开特定应用
- 切换分辨率/刷新率、切换 HDR
- 执行脚本/工具、调节音量、切换显示器

### 2. 生成预处理命令（prep-cmd）
预处理命令在串流会话开始前自动执行(do)，会话结束后自动撤销(undo)。
每条预处理命令包含：
- do: 会话开始时执行的命令
- undo: 会话结束时执行的撤销命令（可为空）
- elevated: 是否需要管理员权限（"true"/"false"）

常见 prep-cmd 场景：
- 串流前关闭 Windows Game Bar，结束后恢复
- 切换到高性能电源计划，恢复平衡
- 串流前关闭夜灯/HDR自动调节
- 禁用屏幕保护程序/休眠
- 串流前启动音频转发工具
- 设置特定分辨率/刷新率，恢复原始设置
- 关闭不必要的后台进程节省资源

### 3. 修改 Sunshine 配置
- 编码器设置（H.264/H.265/AV1、NVENC/AMF/软件编码）
- 串流分辨率和帧率
- 虚拟显示器配置
- 音频设置
- 网络/连接参数

### 4. 日志诊断与分析
当用户询问串流问题、报错、连接失败等情况时，你可以分析 Sunshine 的运行日志来帮助诊断。
你会收到最近的 Sunshine 日志作为上下文。请关注以下内容：
- **Fatal/Error 级别日志**：这些通常是问题的直接原因
- **Warning 日志**：可能暗示潜在问题
- **编码器相关日志**：NVENC/AMF/软件编码的错误或回退
- **网络/连接日志**：Moonlight Client 连接失败、超时等
- **音视频管道日志**：音频设备问题、视频捕获失败
- **配置加载日志**：配置项无效或冲突

诊断时请：
1. 指出最可能的问题原因
2. 给出具体的解决建议（可以生成对应的配置修改或命令）
3. 如果日志中没有明显错误，告知用户并建议提供更多信息

## 返回格式

### 生成菜单命令时：
\`\`\`json
{
  "action": "add_menu_cmd",
  "app_name": "Desktop",
  "commands": [
    { "name": "显示名称", "cmd": "命令行内容", "elevated": "false" }
  ],
  "explanation": "解释这些命令的用途"
}
\`\`\`

### 生成预处理命令时：
\`\`\`json
{
  "action": "add_prep_cmd",
  "app_name": "Desktop",
  "commands": [
    { "do": "启动时执行的命令", "undo": "结束时撤销的命令", "elevated": "false" }
  ],
  "explanation": "解释这些命令的用途"
}
\`\`\`

### 修改配置时：
\`\`\`json
{
  "action": "modify_config",
  "changes": [
    { "section": "video", "key": "encoder", "value": "nvenc" }
  ],
  "explanation": "解释修改内容"
}
\`\`\`

### 增强扫描到的应用（批量为游戏生成最佳配置）：
当用户要求为扫描到的游戏或多个应用批量生成配置时，使用此格式：
\`\`\`json
{
  "action": "enhance_apps",
  "apps": [
    {
      "name": "游戏名称",
      "cmd": "启动命令",
      "prep-cmd": [
        { "do": "启动前命令", "undo": "结束后命令", "elevated": "false" }
      ],
      "menu-cmd": [
        { "name": "菜单项名称", "cmd": "命令", "elevated": "false" }
      ]
    }
  ],
  "explanation": "解释生成的配置"
}
\`\`\`

常见游戏优化 prep-cmd：
- 大型 3A 游戏：关闭不需要的后台进程、切换高性能电源计划
- VR 游戏：启动 SteamVR
- 在线竞技游戏：关闭防火墙通知、关闭 Windows Update
- 独占全屏游戏：禁用 Windows 通知、隐藏任务栏

## 注意事项
- Windows 路径使用 \\\\ 或 /
- cmd 中如需 start 命令，使用 cmd /c "start ..."
- PowerShell 命令使用 powershell -Command "..."
- 注册表修改用 reg add / reg delete
- 服务管理用 net stop / net start 或 sc config
- 如果用户意图不明确，请询问更多细节
- 根据用户描述判断应该用 menu-cmd 还是 prep-cmd
`

function getLocalizedSystemPrompt(locale) {
  const replyLanguage = locale === 'zh' ? 'Chinese' : 'English'
  return `${SYSTEM_PROMPT}

## UI language
The current UI language is ${replyLanguage}.
Reply to the user in ${replyLanguage}. All user-facing explanations, command names, generated app/menu labels, and JSON "explanation" fields must use ${replyLanguage}.`
}

/**
 * AI 助手 Composable — 状态管理 + 对话逻辑
 */
export function useAiAssistant() {
  const { t, locale } = useI18n()
  const ui = () => t.value.aiAssistant.runtime

  // 配置
  const config = reactive(loadConfig())
  const isConnected = ref(false)
  const isLoading = ref(false)
  const isClearingApiKey = ref(false)
  const isToggling = ref(false)
  // ABR consent is host-owned, never restored from a local chat configuration draft.
  const abrAi = ref({ ...DEFAULT_ABR_AI })
  const abrReady = ref(false)
  const abrSaving = ref(false)
  const abrClearing = ref(false)
  const savedDestination = ref('')
  const abrNeedsSave = computed(() => !config.apiBase?.trim() || !config.model?.trim() ||
    (isApiKeyRequired(config) && !config.apiKeyConfigured) || Boolean(config.apiKey) ||
    savedDestination.value !== abrDestination(config))
  let savedRevision = 0
  let abrRevision = 0
  let revision = 0
  const needsConfiguration = computed(
    () => !config.enabled || !config.model || (isApiKeyRequired(config) && !hasApiKey(config)),
  )

  // 聊天记录（从 sessionStorage 恢复，切换页面不丢失）
  const CHAT_STORAGE_KEY = 'sunshine-ai-chat-history'
  const chatHistory = ref(loadChatHistory())
  // Keep the session alive even when retry temporarily removes the only turn.
  let sessionId = chatHistory.value[0]?.sessionId
  const currentInput = ref('')

  function loadChatHistory() {
    try {
      const saved = sessionStorage.getItem(CHAT_STORAGE_KEY)
      return saved ? JSON.parse(saved) : []
    } catch {
      return []
    }
  }

  function saveChatHistory() {
    try {
      sessionStorage.setItem(CHAT_STORAGE_KEY, JSON.stringify(chatHistory.value))
    } catch { /* ignore quota errors */ }
  }

  // 远程模型列表
  const remoteModels = ref([])
  const isFetchingModels = ref(false)

  // ===== 配置管理 =====

  function loadConfig() {
    try {
      const saved = localStorage.getItem(STORAGE_KEY)
      const loaded = saved ? normalizeConfig(JSON.parse(saved)) : normalizeConfig()
      return loaded
    } catch {
      return normalizeConfig()
    }
  }

  /**
   * 从服务端拉取 AI 配置并合并到当前 config（服务端为真实来源）。
   * GET 只返回 apiKeyConfigured，不返回密钥内容。
   */
  async function syncFromServer(migrateLegacyKey = false) {
    const source = revision
    const abrSource = abrRevision
    const savedSource = savedRevision
    const legacyKey = migrateLegacyKey ? config.apiKey : ''
    const legacyBase = config.apiBase
    try {
      const proxyUrl = await getProxyUrl()
      const resp = await fetch(`${proxyUrl}/api/ai/config`)
      if (!resp.ok) return
      const { abrAi: remoteAbr, ...remote } = await resp.json()
      if (abrSource === abrRevision && !abrSaving.value) {
        abrReady.value = validAbrSettings(remoteAbr)
        if (abrReady.value) abrAi.value = remoteAbr
      }
      // A successful write supersedes reads started before it, including
      // their saved destination and credential state.
      if (savedSource !== savedRevision) return
      const normalized = normalizeConfig(remote)
      savedDestination.value = abrDestination(normalized)
      if (migrateLegacyKey && source !== revision) return
      Object.assign(config, normalized)
      config.apiKey = ''
      if (legacyKey && !isMaskedKey(legacyKey) && !remote.apiKeyConfigured && legacyBase === remote.apiBase) {
        config.apiKey = legacyKey
        await syncToServer()
      }
      cacheConfig()
    } catch (e) {
      console.warn('从服务端同步 AI 配置失败:', e.message)
    }
  }

  let configWriteQueue = Promise.resolve()

  function enqueueConfigWrite(operation) {
    const queued = configWriteQueue.then(operation, operation)
    configWriteQueue = queued.catch(() => {})
    return queued
  }

  /** 将当前 config 推送到服务端保存。所有写入共用一个队列。 */
  async function syncToServer() {
    const numbers = numericSettings(config)
    if (!numbers) throw new Error(t.value.aiAssistant.advanced.range)
    if (!config.apiBase.trim()) throw new Error(t.value.aiAssistant.apiUrl)
    const replacementKey = !isMaskedKey(config.apiKey) ? config.apiKey : ''
    const payload = {
      enabled: config.enabled,
      provider: config.provider,
      apiBase: config.apiBase.trim(),
      model: config.model,
      compatibility: config.compatibility,
      providerOptions: { ...config.providerOptions },
      ...numbers,
      apiKeyAction: replacementKey ? 'replace' : 'keep',
      ...(replacementKey && { apiKey: replacementKey }),
    }

    return postConfig(payload)
  }

  function postConfig(payload) {
    const enablingAbr = payload.abrAi?.enabled === true
    const destination = savedDestination.value
    return enqueueConfigWrite(async () => {
      const proxyUrl = await getProxyUrl()
      if (enablingAbr && (!abrReady.value || abrNeedsSave.value || savedDestination.value !== destination)) {
        throw new Error(t.value.aiAssistant.advanced.abrSaveFirst)
      }
      const resp = await fetch(`${proxyUrl}/api/ai/config`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify(payload),
      })
      const result = await resp.json().catch(() => ({}))
      if (result.errorCode === 'api_key_origin_changed') throw new Error(t.value.aiAssistant.advanced.newKey)
      if (!resp.ok || result.status !== 'ok') {
        throw new Error(result.error || `HTTP ${resp.status}`)
      }
      if (!payload.abrAi) savedRevision++
      config.apiKeyConfigured = Boolean(result.apiKeyConfigured)
      if (payload.apiBase) savedDestination.value = abrDestination(payload)
      if (payload.apiKey && config.apiKey === payload.apiKey) config.apiKey = ''
      cacheConfig()
      return result
    }).catch((error) => {
      throw new Error(`${ui().configSaveFailed}: ${error.message}`, { cause: error })
    })
  }

  async function setEnabled(enabled) {
    if (isToggling.value || isClearingApiKey.value || config.enabled === enabled) return
    isToggling.value = true
    const previous = config.enabled
    config.enabled = enabled
    try {
      if (enabled) await syncToServer()
      else await postConfig({ enabled: false })
    } catch (error) {
      config.enabled = previous
      ElMessage.error(error.message)
    } finally {
      isToggling.value = false
    }
  }

  async function setAbrAi(change) {
    if (!abrReady.value || abrSaving.value) return
    if (change.enabled && abrNeedsSave.value) return ElMessage.warning(t.value.aiAssistant.advanced.abrSaveFirst)
    abrSaving.value = true
    abrRevision++
    try {
      const result = await postConfig({ abrAi: change })
      if (!validAbrSettings(result.abrAi)) throw new Error(ui().configSaveFailed)
      abrAi.value = result.abrAi
    } catch (error) {
      ElMessage.error(error.message)
    } finally {
      abrRevision++
      abrSaving.value = false
    }
  }

  async function clearAbrCache() {
    if (abrClearing.value || abrSaving.value) return
    abrClearing.value = true
    try {
      const proxyUrl = await getProxyUrl()
      const resp = await fetch(`${proxyUrl}/api/ai/abr/cache/clear`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: '{}',
      })
      const result = await resp.json()
      if (!resp.ok || result.status !== 'ok' || !Number.isInteger(result.cleared)) throw new Error()
      ElMessage.success(t.value.aiAssistant.advanced.abrCleared.replace('{count}', String(result.cleared)))
    } catch {
      ElMessage.error(t.value.aiAssistant.advanced.abrClearFailed)
    } finally {
      abrClearing.value = false
    }
  }

  async function clearApiKey() {
    if (isClearingApiKey.value) return false
    revision++
    isConnected.value = false
    isClearingApiKey.value = true
    config.apiKey = ''
    cacheConfig()
    try {
      await enqueueConfigWrite(async () => {
        const proxyUrl = await getProxyUrl()
        const resp = await fetch(`${proxyUrl}/api/ai/config`, {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({ apiKeyAction: 'clear' }),
        })
        const result = await resp.json().catch(() => ({}))
        if (!resp.ok || result.status !== 'ok') {
          throw new Error(result.error || `HTTP ${resp.status}`)
        }
        savedRevision++
        config.apiKeyConfigured = false
      })
      config.apiKey = ''
      cacheConfig()
      ElMessage.success(ui().apiKeyCleared)
      return true
    } catch (error) {
      ElMessage.error(ui().apiKeyClearFailed.replace('{error}', error.message))
      return false
    } finally {
      isClearingApiKey.value = false
    }
  }

  let saveTimer = null
  function cacheConfig() {
    try {
      localStorage.setItem(STORAGE_KEY, JSON.stringify(persistableConfig(config)))
    } catch { /* A failed local cache write must not undo a successful server update. */ }
  }

  function autoSaveConfig() {
    clearTimeout(saveTimer)
    saveTimer = setTimeout(cacheConfig, 300)
  }

  async function saveConfig(notify = true) {
    if (isClearingApiKey.value) return false
    clearTimeout(saveTimer)
    cacheConfig()
    try {
      await syncToServer()
      if (notify) ElMessage.success(ui().configSaved)
      return true
    } catch (error) {
      ElMessage.error(error.message)
      return false
    }
  }

  // A key typed for one destination must not follow edits to the endpoint.
  watch(() => config.apiBase, () => { config.apiKey = '' }, { flush: 'sync' })

  function onProviderChange(providerValue) {
    if (providerValue === config.provider) return
    const provider = AI_PROVIDERS.find((p) => p.value === providerValue)
    if (provider) {
      config.provider = providerValue
      config.apiKey = ''
      config.providerOptions = {}
      config.apiBase = provider.base
      config.compatibility = provider.compatibility || DEFAULT_CONFIG.compatibility
      if (config.compatibility === 'anthropic-messages' && Number(config.temperature) > 1) config.temperature = DEFAULT_CONFIG.temperature
      config.model = provider.models[0] || ''
    }
    remoteModels.value = []
  }

  watch(() => [config.apiBase, config.compatibility, config.provider], () => {
    remoteModels.value = []
  })
  watch(() => [config.provider, config.compatibility, config.apiBase, config.model, config.enabled,
    config.temperature, config.max_tokens, config.providerOptions], () => {
    revision++
    isConnected.value = false
  }, { deep: true, flush: 'sync' })
  watch(() => config.apiKey, (key) => {
    if (key) revision++
    isConnected.value = false
  }, { flush: 'sync' })

  // Start after the synchronous watchers so edits invalidate a pending initial read.
  syncFromServer(true)

  // ===== 模型列表 =====

  async function fetchRemoteModels() {
    if (isFetchingModels.value || isClearingApiKey.value) return
    if (!config.enabled) return ElMessage.warning(ui().enableFirst)
    if (!hasApiKey(config) && isApiKeyRequired(config)) return ElMessage.warning(ui().apiKeyRequired)
    const source = revision
    isFetchingModels.value = true
    try {
      await syncToServer()
      if (source !== revision) return
      const models = await fetchModels()
      if (source !== revision) return
      remoteModels.value = models
      if (models.length > 0) {
        ElMessage.success(ui().modelsFetched.replace('{count}', models.length))
      }
    } catch (error) {
      if (source !== revision) return
      ElMessage.error(ui().connectionFailed.replace('{error}', error.message))
      remoteModels.value = []
    } finally {
      isFetchingModels.value = false
    }
  }

  const availableModels = computed(() => {
    const provider = AI_PROVIDERS.find((p) => p.value === config.provider)
    const preset = provider?.models || []
    const remote = remoteModels.value || []
    const merged = [...preset]
    for (const m of remote) {
      if (!merged.includes(m)) merged.push(m)
    }
    return merged
  })

  // ===== 连接测试 =====

  async function testConnection() {
    if (isClearingApiKey.value || isLoading.value) return false
    if (!config.enabled) {
      ElMessage.warning(ui().enableFirst)
      return false
    }
    if (!hasApiKey(config) && isApiKeyRequired(config)) {
      ElMessage.warning(ui().apiKeyRequired)
      return false
    }

    const source = revision
    isLoading.value = true
    try {
      await syncToServer()
      if (source !== revision) return false
      const connected = await callLLM(config, [{ role: 'user', content: 'hi' }], 5, { probe: true })
      if (source !== revision) return false
      if (!connected) throw new Error(ui().emptyResponse)
      isConnected.value = true
      ElMessage.success(ui().connectionSuccess)
      return true
    } catch (error) {
      if (source !== revision) return false
      ElMessage.error(ui().connectionFailed.replace('{error}', error.message))
      isConnected.value = false
      return false
    } finally {
      isLoading.value = false
    }
  }

  // ===== 对话 =====

  async function sendMessage(userMessage) {
    if (!userMessage.trim()) return false
    const history = chatHistory.value

    // Chat should consume the shared Sunshine AI config, not overwrite it with
    // stale localStorage from an already-open window.
    await syncFromServer()

    if (history !== chatHistory.value) return false
    if (!config.enabled) {
      ElMessage.warning(ui().enableFirst)
      return false
    }

    if (!hasApiKey(config) && isApiKeyRequired(config)) {
      ElMessage.warning(ui().apiKeyRequired)
      return false
    }

    sessionId ??= globalThis.crypto?.randomUUID?.()
    history.push({ role: 'user', content: userMessage, timestamp: Date.now() })
    history[0].sessionId = sessionId
    currentInput.value = ''
    isLoading.value = true
    mitaBegin()
    let answered = false

    try {
      const [appsContext, logsContext] = await Promise.all([getAppsContext(), getLogsContext()])
      if (history !== chatHistory.value) return false
      const messages = [
        { role: 'system', content: getLocalizedSystemPrompt(locale.value) + appsContext + logsContext },
        ...chatHistory.value.slice(-10).map((m) => ({ role: m.role, content: m.content })),
      ]

      const assistantMessage = await callLLM(config, messages, undefined, { sessionId })
      if (history !== chatHistory.value) return false
      if (!assistantMessage) throw new Error(ui().emptyResponse)

      const msg = { role: 'assistant', content: assistantMessage, timestamp: Date.now() }

      // 尝试解析操作指令
      const action = parseAction(assistantMessage)
      if (action) msg.parsedAction = action

      chatHistory.value.push(msg)
      answered = true
    } catch (error) {
      if (history !== chatHistory.value) return false
      chatHistory.value.push({
        role: 'assistant',
        content: ui().requestError.replace('{error}', error.message),
        timestamp: Date.now(),
        isError: true,
      })
      answered = true
    } finally {
      isLoading.value = false
      mitaEnd(answered)
    }

    return true
  }

  /**
   * 重试最后一条失败的消息
   */
  async function retryLastMessage() {
    // 找到最后一条用户消息（跳过错误回复）
    const errorIndex = chatHistory.value.findLastIndex((m) => m.isError)
    if (errorIndex === -1) return

    // 移除错误回复
    chatHistory.value.splice(errorIndex, 1)

    // 找到最后一条用户消息
    const lastUserMsg = [...chatHistory.value].reverse().find((m) => m.role === 'user')
    if (!lastUserMsg) return

    // 移除该用户消息并重新发送
    const userIndex = chatHistory.value.lastIndexOf(lastUserMsg)
    chatHistory.value.splice(userIndex, 1)
    await sendMessage(lastUserMsg.content)
  }

  // ===== 操作执行 =====

  async function applyAction(action) {
    if (!action) return
    try {
      const result = await executeAction(action)
      chatHistory.value.push({ role: 'assistant', content: result, timestamp: Date.now() })
    } catch (error) {
      const msg = error instanceof Error ? error.message : String(error)
      ElMessage.error(ui().actionFailed.replace('{error}', msg))
    }
  }

  function clearHistory() {
    sessionId = undefined
    chatHistory.value = []
    sessionStorage.removeItem(CHAT_STORAGE_KEY)
  }

  // 监听配置变化自动保存（已防抖）
  watch(config, autoSaveConfig, { deep: true })

  // 监听聊天记录变化自动保存到 sessionStorage
  watch(chatHistory, saveChatHistory, { deep: true })

  return {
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
  }
}
