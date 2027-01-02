import { ref, computed, onMounted, onUnmounted } from 'vue'
import { isFrameEvent, postToFrame, sunshineFrame } from './frameOrigin.js'
import { ElMessage, UPDATE_CHECK_MESSAGE } from './notifyMessage.js'
import { useRouter, ROUTES } from './useRouter.js'
import { useI18n } from '../desktop/i18n/index.js'
import { formatMessage } from '../shared/format-message.js'
import { CHANNEL_CHOSEN_KEY, CHANNEL_EVENT, rememberChannel } from './updateChannel.js'
import { isCurrentVersionUnknown, isPrereleaseUnavailable, updateCheckFailureText } from './updateCheckError.js'
import { normalizeVersion, shouldAnnounce } from './updateNotice.js'

const STORAGE_KEYS = {
  SKIPPED_VERSION: 'sunshine-skipped-version',
  INCLUDE_PRERELEASE: 'sunshine-include-prerelease',
  THEME: 'sunshine-theme',
}

const THEME = {
  DARK: 'dark',
  LIGHT: 'light',
}

/**
 * 向 iframe 发送消息
 */
const postMessageToIframes = (message) => {
  postToFrame(sunshineFrame(), message)
}

/**
 * 获取 Tauri invoke 函数
 */
const getInvoke = async () => {
  const { invoke } = await import('@tauri-apps/api/core')
  return invoke
}

/**
 * 安全地从 localStorage 读取布尔值
 */
const getStoredBoolean = (key, defaultValue = false) => {
  const value = localStorage.getItem(key)
  return value !== null ? value === 'true' : defaultValue
}

/**
 * 侧边栏状态管理 Composable
 */
export function useSidebarState() {
  const router = useRouter()
  const { t } = useI18n()

  // 状态定义
  const isCollapsed = ref(false)
  const isDark = ref(true)
  const themeMode = ref('system')
  const systemTheme = window.matchMedia('(prefers-color-scheme: dark)')
  const isMaximized = ref(false)
  const isAdmin = ref(true)
  const showUpdateDialog = ref(false)
  const updateInfo = ref(null)
  const currentVersion = ref('0.0.0')
  const skippedVersion = ref(localStorage.getItem(STORAGE_KEYS.SKIPPED_VERSION) || '')
  const includePrerelease = ref(false)

  // 清理函数存储
  const cleanupFns = []

  // 计算属性
  const currentTheme = computed(() => (isDark.value ? THEME.DARK : THEME.LIGHT))

  /**
   * 同步主题到 DOM 和 localStorage
   */
  const syncTheme = () => {
    document.documentElement?.setAttribute('data-bs-theme', currentTheme.value)
    localStorage.setItem(STORAGE_KEYS.THEME, themeMode.value)
    document.documentElement.style.colorScheme = currentTheme.value
  }

  /**
   * 切换主题
   */
  const setTheme = (mode) => {
    if (!['light', 'dark', 'system'].includes(mode)) return
    themeMode.value = mode
    isDark.value = mode === 'system' ? systemTheme.matches : mode === THEME.DARK
    syncTheme()
    postMessageToIframes({ type: 'theme-sync', theme: currentTheme.value })
  }

  /**
   * 切换折叠状态
   */
  const toggleCollapse = () => {
    isCollapsed.value = !isCollapsed.value
  }

  // 导航方法
  const openVddSettings = () => router.navigate(ROUTES.VDD_SETTINGS)
  const openWelcome = () => router.navigate(ROUTES.WELCOME)
  const openWebStream = () => router.navigate(ROUTES.WEB_STREAM)
  const openAiAssistant = () => router.navigate(ROUTES.AI_ASSISTANT)
  const openControllers = () => router.navigate(ROUTES.GAMEPAD)
  // RTX HDR 的定向入口也进入公共 HDR 管理页；具体实现由页面内的组件卡片负责。
  const openRtxHdr = () => router.navigate(ROUTES.HDR_ENHANCED)

  const syncSkippedVersion = async () => {
    try {
      const invoke = await getInvoke()
      await invoke('set_skipped_update', { version: skippedVersion.value })
    } catch (error) {
      console.warn('Failed to sync skipped update with the tray', error)
    }
  }

  const skipVersion = (version) => {
    if (!version) return
    const normalized = normalizeVersion(version)
    skippedVersion.value = normalized
    localStorage.setItem(STORAGE_KEYS.SKIPPED_VERSION, normalized)
    void syncSkippedVersion()
    ElMessage.info(formatMessage(t.value.toolActions.versionSkipped, { version }))
  }

  /**
   * 初始化 beta 更新偏好
   */
  // the first-run guide chooses the channel too (updateChannel.js): the window follows
  if (typeof window !== 'undefined') window.addEventListener(CHANNEL_EVENT, (event) => { includePrerelease.value = !!event.detail })

  const initIncludePrerelease = async () => {
    try {
      const invoke = await getInvoke()
      const savedPreference = localStorage.getItem(STORAGE_KEYS.INCLUDE_PRERELEASE)

      if (savedPreference !== null) {
        const value = savedPreference === 'true'
        includePrerelease.value = value
        await invoke('set_include_prerelease_preference', { include: value })
      } else {
        includePrerelease.value = await invoke('get_include_prerelease_preference')
        localStorage.setItem(STORAGE_KEYS.INCLUDE_PRERELEASE, includePrerelease.value.toString())
      }
    } catch (error) {
      console.error('加载内测偏好设置失败:', error)
      includePrerelease.value = getStoredBoolean(STORAGE_KEYS.INCLUDE_PRERELEASE)
    }
  }

  /**
   * 设置是否包含预发布版本的偏好
   */
  const setIncludePrerelease = async (value) => {
    includePrerelease.value = value
    // a storage that refuses (full) must not keep the native side from being saved
    rememberChannel(value)

    try {
      const invoke = await getInvoke()
      await invoke('set_include_prerelease_preference', { include: value })
    } catch (error) {
      console.error('保存内测偏好设置失败:', error)
    }
  }

  /**
   * 初始化管理员状态
   */
  const initAdminStatus = async () => {
    try {
      const invoke = await getInvoke()
      isAdmin.value = await invoke('is_running_as_admin')
      console.log(isAdmin.value ? '✅ 当前以管理员权限运行' : '⚠️ 当前未以管理员权限运行')
    } catch (error) {
      console.error('检测管理员权限失败:', error)
    }
  }

  /**
   * 初始化主题
   */
  const initTheme = () => {
    const savedTheme = localStorage.getItem(STORAGE_KEYS.THEME)
    setTheme(['light', 'dark', 'system'].includes(savedTheme) ? savedTheme : 'system')
    const handleSystemTheme = () => {
      if (themeMode.value === 'system') setTheme('system')
    }
    systemTheme.addEventListener('change', handleSystemTheme)
    cleanupFns.push(() => systemTheme.removeEventListener('change', handleSystemTheme))
  }

  /**
   * 初始化窗口状态
   */
  const initWindowState = async () => {
    try {
      const { getCurrentWebviewWindow } = await import('@tauri-apps/api/webviewWindow')
      isMaximized.value = await getCurrentWebviewWindow().isMaximized()
    } catch (error) {
      console.error('检测窗口状态失败:', error)
    }
  }

  /**
   * 初始化版本信息
   */
  const initVersion = async () => {
    try {
      const invoke = await getInvoke()
      currentVersion.value = (await invoke('get_sunshine_version')) || 'Unknown'
    } catch (error) {
      console.error('获取 Sunshine 版本失败:', error)
      currentVersion.value = 'Unknown'
    }
  }

  /**
   * 初始化事件监听
   */
  const initEventListeners = async () => {
    // iframe 主题请求监听
    const handleMessage = (event) => {
      if (event.data?.type === 'request-theme' && isFrameEvent(event, sunshineFrame())) {
        postMessageToIframes({ type: 'theme-sync', theme: currentTheme.value })
      }
    }
    window.addEventListener('message', handleMessage)
    cleanupFns.push(() => window.removeEventListener('message', handleMessage))

    // Tauri 事件监听
    const { listen } = await import('@tauri-apps/api/event')

    const showUpdate = (payload) => {
      updateInfo.value = payload
      showUpdateDialog.value = true
    }
    cleanupFns.push(await listen('update-available', ({ payload }) => {
      if (shouldAnnounce(payload, skippedVersion.value)) showUpdate(payload)
    }))
    // A check requested from the tray always gets an answer, even for a skipped version.
    cleanupFns.push(await listen('manual-update-result', ({ payload }) => showUpdate(payload)))

    const unlistenCheckResult = await listen('update-check-result', ({ payload }) => {
      const { error } = payload
      if (error) {
        console.error('Update check failed:', error)
        const text = updateCheckFailureText(error, t.value.toolActions)
        if (isPrereleaseUnavailable(error) || isCurrentVersionUnknown(error)) ElMessage.warning({ message: text, id: UPDATE_CHECK_MESSAGE })
        else ElMessage.error({ message: text, id: UPDATE_CHECK_MESSAGE })
      }
    })
    cleanupFns.push(unlistenCheckResult)

    const unlistenInstallResult = await listen('update-install-result', ({ payload }) => {
      const version = payload?.target_version || ''
      if (payload?.success) {
        ElMessage.success(t.value.updateDialog.installResultSuccess.replace('{version}', version))
      } else {
        const message = payload?.message || t.value.updateDialog.installResultUnknown
        ElMessage.warning(t.value.updateDialog.installResultFailed.replace('{error}', message))
      }
    })
    cleanupFns.push(unlistenInstallResult)
  }

  /**
   * 初始化状态
   */
  const initState = async () => {
    initTheme()
    // 优先初始化偏好设置，确保后端在检查更新前能读取到正确的偏好
    await initIncludePrerelease()
    // 然后并行初始化其他状态
    await Promise.all([initAdminStatus(), initWindowState(), initVersion(), initEventListeners()])

    // `--hidden` 启动时主窗口是按需创建的；等监听器就绪后再启动一次幂等的自动检查，
    // 确保发现更新时原生对话框能够接收到事件。
    try {
      const invoke = await getInvoke()
      await syncSkippedVersion()
      await invoke('start_update_checker_when_ui_ready')
    } catch (error) {
      console.error('启动自动更新检查失败:', error)
    }
  }

  onMounted(initState)

  onUnmounted(() => {
    cleanupFns.forEach((fn) => fn?.())
    cleanupFns.length = 0
  })

  return {
    // 状态
    isCollapsed,
    themeMode,
    isMaximized,
    isAdmin,
    showUpdateDialog,
    updateInfo,
    currentVersion,
    skippedVersion,
    includePrerelease,
    router,

    // 方法
    setTheme,
    toggleCollapse,
    openVddSettings,
    openWelcome,
    openWebStream,
    openAiAssistant,
    openControllers,
    openRtxHdr,
    skipVersion,
    setIncludePrerelease,
  }
}
