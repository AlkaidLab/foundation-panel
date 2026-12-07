<script setup>
import { computed, onMounted, ref, unref, watch } from 'vue'
import { useNotify, MButton, MChoiceItem, MDialog, MExpertItem, MFooter, MGroup, MIcon, MItem, MPathItem, MSection, MSeg, MSheet, MSwitchItem, useAppearance } from 'foundation-ui/vue'
import { useI18n } from '../../desktop/i18n/index.js'
import { defaultDesktopSettings, desktopSettings, failureReason, loadDesktopSettings, saveDesktopSettings } from '../../desktop/composables/useDesktopSettings.js'
import { bigScreenSettings, defaultBigScreenSettings, setBigScreenSetting } from '../../desktop/composables/useBigScreenSettings.js'
import { useLaunchHelpers } from '../../desktop/composables/useLaunchHelpers.js'
import { useDesktopPet } from '../../composables/useDesktopPet.js'
import { INTERVAL_PRESETS, JITTER_PRESETS, VISION_INTERVAL_PRESETS, usePetSpeech } from '../../composables/usePetSpeech.js'
import { usePanelPart } from '../../composables/panelParts.js'
import { panelExpertTexts } from '../../composables/panelExpertTexts.js'
import { isTauriRuntime } from '../../desktop/composables/useTauri.js'
import { openBigScreenWithNotice } from '../../composables/openBigScreen.js'
import { fillHint } from '../../desktop/composables/padGlyphs.js'
import { padType } from '../../desktop/composables/padType.js'
import { fileMapping, sunshine } from '../../tauri-adapter.js'
import { DEFAULT_PIN_PROMPT, createPinPromptStore, pinPromptOptions } from '../../composables/pinPrompt.js'

const props = defineProps({ locale: { type: String, default: 'zh' } })
const { t, locale, toggleLocale } = useI18n()
const st = computed(() => t.value.settings)
const fs = computed(() => t.value.fileSharing)
const settings = desktopSettings
const hasTauri = ref(false)
const notice = ref('')
const openDesktop = () => openBigScreenWithNotice((m) => { notice.value = m }, t.value.sidebar.openBigScreenFailed)
// short results go to the one snackbar of the window
watch(notice, (message) => { if (message) { useNotify().snack(message); notice.value = '' } })
const sheet = ref('')
const open = (id) => { sheet.value = id }
// how many switches of a group are on, for the row that opens it (`{n} / {total}`)
const onCount = (rows, source) => { const o = unref(source) || {}; return `${rows.filter(([key]) => Boolean(o[key])).length} / ${rows.length}` }
const bigOn = computed(() => bigScreen.value.filter(([key]) => Boolean(unref(bigScreenSettings)?.[key])).length + (autoLaunchDesktop.value ? 1 : 0))
const closeSheet = (value) => { if (!value) sheet.value = '' }
// the toolbar menu's 桌宠设置 opens the pet sheet here
usePanelPart('pet', () => open('pet'))
// The big screen opens the tool paths here.
usePanelPart('helpers', () => open('helpers'))

// where a pairing request asks for its PIN: the host's own setting, shared with the Web UI of the host (composables/pinPrompt.js)
const pinPromptStore = createPinPromptStore({ proxyUrl: async () => { const ready = await sunshine.waitForProxyReady(); return ready?.success && ready.data ? ready.data : sunshine.getProxyUrl() } })
const pinPrompt = ref(DEFAULT_PIN_PROMPT)
const pinPromptChoices = computed(() => pinPromptOptions(st.value))
async function setPinPrompt(value) {
  const before = pinPrompt.value
  pinPrompt.value = value
  try { pinPrompt.value = await pinPromptStore.write(value) } catch (e) { pinPrompt.value = before; notice.value = `${st.value.saveError || st.value.updateError || ''} ${failureReason(e)}`.trim() }
}

onMounted(async () => {
  hasTauri.value = await isTauriRuntime()
  void pinPromptStore.read().then((value) => { pinPrompt.value = value })
  loadDesktopLaunch()
  await loadDesktopSettings()
})

async function set(key, value) {
  try { await saveDesktopSettings({ ...settings.value, [key]: value }) } catch (e) { notice.value = `${st.value.saveError || st.value.updateError || ''} ${failureReason(e)}`.trim() }
}
const startup = computed(() => [['autoStart', st.value.autoStart, st.value.autoStartDesc], ['startMinimized', st.value.startMinimized, st.value.startMinimizedDesc], ['autoStartSunshine', st.value.autoStartSunshine, st.value.autoStartSunshineDesc]])
const notifications = computed(() => [['notifications', st.value.desktopNotifications, st.value.desktopNotificationsDesc], ['connectionNotify', st.value.connectionNotify, st.value.connectionNotifyDesc], ['updateNotify', st.value.updateNotify, st.value.updateNotifyDesc]])
const bigScreen = computed(() => [['autoYieldOnLaunch', st.value.autoYield, st.value.autoYieldDesc], ['gamepadCursorEnabled', st.value.gamepadCursor, fillHint(st.value.gamepadCursorDesc, padType.value)], ['oskAutoOpen', st.value.oskAutoOpen, fillHint(st.value.oskAutoOpenDesc, padType.value)], ['navSounds', st.value.navSounds, st.value.navSoundsDesc]])

// ---- open the Desktop UI when a client starts the Desktop application (an entry of its `detached` commands in apps.json) ----
const GUI_DESKTOP_CMD = '.\\assets\\gui\\sunshine-gui.exe --desktop'
const isDesktopApp = (app) => ['Desktop', '桌面'].includes(app.name)
const isGuiCmd = (cmd) => cmd.includes('sunshine-gui') && (cmd.includes('--desktop') || cmd.includes('-d'))
const autoLaunchDesktop = ref(false)
const hostJson = async (path, init) => { const base = await sunshine.getProxyUrl(); return (await fetch(`${base}${path}`, init)).json() }
async function loadDesktopLaunch() {
  try {
    const resp = await hostJson('/api/apps')
    const app = (resp.apps || resp || []).find(isDesktopApp)
    autoLaunchDesktop.value = !!app && (app.detached || []).some(isGuiCmd)
  } catch { /* the host is not reachable: the switch stays off */ }
}
async function setDesktopLaunch(on) {
  const before = autoLaunchDesktop.value
  autoLaunchDesktop.value = on
  try {
    const resp = await hostJson('/api/apps')
    const apps = resp.apps || resp || []
    const index = apps.findIndex(isDesktopApp)
    if (index < 0) throw new Error('Desktop')
    const detached = (apps[index].detached || []).filter((cmd) => !isGuiCmd(cmd))
    if (on) detached.push(GUI_DESKTOP_CMD)
    const result = await hostJson('/api/apps', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ apps, editApp: { ...apps[index], detached, index } }) })
    if (String(result.status) !== 'true') throw new Error(result.error || '')
  } catch (e) { autoLaunchDesktop.value = before; notice.value = `${t.value.stream?.msg?.launchModeSaveFailed || 'Could not save'} ${e?.message || ''}`.trim() }
}

// ---- launch helpers: the path of each tool ----
const { templates, getGlobalPath, setGlobalPath } = useLaunchHelpers(t)
const helpers = computed(() => templates.value.filter((x) => x.id !== 'custom' && x.params?.some((p) => p.key === 'path')))
const browseTool = (id) => async () => {
  try {
    const { open: pick } = await import('@tauri-apps/plugin-dialog')
    const path = await pick({ filters: [{ name: t.value.launchHelper?.executableFiles || 'Executables', extensions: ['exe', 'bat', 'cmd', 'lnk', 'com', 'scr'] }, { name: t.value.launchHelper?.allFiles || 'All files', extensions: ['*'] }] })
    return typeof path === 'string' ? path : ''
  } catch { return '' }
}

// ---- desktop pet ----
const { petEnabled, isObserving, observeInterval, pokeFailed, startObserving, stopObserving, setIntervalSeconds, poke } = useDesktopPet()
const consent = ref(false)
// the speech of the pet (what the old pet window had besides the desktop observation)
const speech = usePetSpeech()
const speechSeconds = computed(() => INTERVAL_PRESETS.map((v) => ({ value: v, label: v >= 60 ? `${v / 60} ${t.value.petTool.unitMin}` : `${v} ${t.value.petTool.unitSec}` })))
const jitterOptions = computed(() => JITTER_PRESETS.map((v) => ({ value: v, label: `${v}%` })))
const shortcutText = computed(() => (speech.shortcut.value.error ? t.value.petTool.toolbarShortcutStateError : speech.shortcut.value.enabled && !speech.shortcut.value.registered && !speech.shortcut.value.pending ? t.value.petTool.toolbarShortcutUnavailable : t.value.petTool.toolbarShortcutDesc))
const historyTime = (ts) => { const d = new Date(ts); return Number.isNaN(d.getTime()) ? '' : `${String(d.getHours()).padStart(2, '0')}:${String(d.getMinutes()).padStart(2, '0')}` }
const petSeconds = computed({ get: () => Math.round(observeInterval.value / 1000), set: (v) => setIntervalSeconds(Number(v)) })
const intervals = computed(() => VISION_INTERVAL_PRESETS.map((value) => ({ value, label: value >= 60 ? `${value / 60} ${t.value.petTool.unitMin}` : `${value} ${t.value.petTool.unitSec}` })))
const togglePet = (on) => { if (!on) stopObserving(); else consent.value = true }
const acceptPet = () => { consent.value = false; startObserving() }

// ---- appearance: export and import (what the old theme editor offered as theme export and import) ----
const ap = useAppearance()
const picker = ref(null)
const KEYS = ['background', 'source', 'url', 'color', 'preset', 'custom', 'mode', 'dim', 'blur']
function exportAppearance() {
  const data = Object.fromEntries(KEYS.map((k) => [k, ap.state[k]]).filter(([, v]) => v !== undefined))
  const a = document.createElement('a')
  a.href = URL.createObjectURL(new Blob([JSON.stringify(data, null, 2)], { type: 'application/json' }))
  a.download = 'foundation-appearance.json'
  a.click()
  setTimeout(() => URL.revokeObjectURL(a.href), 1000)
}
async function importAppearance(event) {
  const file = event.target.files?.[0]
  event.target.value = ''
  if (!file) return
  try {
    const data = JSON.parse(await file.text())
    await ap.set(Object.fromEntries(KEYS.filter((k) => k in data).map((k) => [k, data[k]])))
  } catch (e) { notice.value = `${t.value.themeEditor.importFailed} ${e?.message || ''}`.trim() }
}

// ---- 高级 (expert) ----
const X = computed(() => panelExpertTexts(props.locale))
const logOptions = computed(() => ['error', 'warn', 'info', 'debug'].map((value) => ({ value, label: value.toUpperCase() })))
const reset = (key) => set(key, defaultDesktopSettings[key])
const resetAll = async () => {
  try {
    const result = await saveDesktopSettings({ ...defaultDesktopSettings })
    if (result.status?.fileMappingMenuRegistered !== undefined && !result.settings.fileMappingMenuEnabled) {
      await fileMapping.installMenu()
      await loadDesktopSettings()
    }
  } catch (e) { notice.value = [st.value.saveError, failureReason(e)].filter(Boolean).join(' '); return }
  for (const [k, v] of Object.entries(defaultBigScreenSettings)) setBigScreenSetting(k, v)
  notice.value = st.value.resetSuccess
}
</script>

<template>
  <MSection :title="st.appearance">
    <MGroup>
      <MItem action icon="download" :title="t.themeEditor.exportTheme" data-panel-option="themeExport" @click="exportAppearance" />
      <MItem action icon="upload_file" :title="t.themeEditor.importTheme" data-panel-option="themeImport" @click="picker.click()" />
    </MGroup>
    <input ref="picker" type="file" accept="application/json,.json" hidden @change="importAppearance" />
  </MSection>
  <MSection>
    <MGroup>
      <MItem action icon="power_settings_new" :title="st.startup" data-panel-option="startup" @click="open('startup')"><template #trail><span class="m-item__count">{{ onCount(startup, settings) }}</span></template></MItem>
      <MItem action icon="notifications" :title="st.notifications" data-panel-option="notifications" @click="open('notifications')"><template #trail><span class="m-item__count">{{ onCount(notifications, settings) }}</span></template></MItem>
      <MItem action icon="tv" :title="t.sidebar.openBigScreen" data-panel-option="openBigScreen" @click="openDesktop"><template #trail><MIcon name="open_in_new" /></template></MItem>
      <MItem action icon="tv_gen" :title="st.bigScreen" data-panel-option="bigScreen" @click="open('bigscreen')"><template #trail><span class="m-item__count">{{ bigOn }} / {{ bigScreen.length + 1 }}</span></template></MItem>
    </MGroup>
  </MSection>
  <MSection>
    <MGroup>
      <MItem action icon="bolt" :title="st.launchAssistant" data-panel-option="launchAssistant" @click="open('helpers')" />
      <MItem action icon="pets" :title="st.pet" :text="speech.masterEnabled.value ? st.petOn : st.petOff" data-panel-option="pet" @click="open('pet')" />
      <MItem action icon="tune" :title="st.advanced" data-panel-option="advanced" @click="open('expert')" />
    </MGroup>
  </MSection>

  <MSheet :model-value="sheet === 'startup'" :title="st.startup" side="end" :close-label="fs.close" @update:model-value="closeSheet">
    <MGroup>
      <MSwitchItem v-for="[key, name, info] in startup" :key="key" :model-value="Boolean(settings[key])" :title="name" :info="info" :data-panel-option="key" @update:model-value="set(key, $event)" />
    </MGroup>
  </MSheet>
  <MSheet :model-value="sheet === 'notifications'" :title="st.notifications" side="end" :close-label="fs.close" @update:model-value="closeSheet">
    <MGroup>
      <MSwitchItem v-for="[key, name, info] in notifications" :key="key" :model-value="Boolean(settings[key])" :title="name" :info="info" :disabled="key === 'connectionNotify' && !settings.notifications" :data-panel-option="key" @update:model-value="set(key, $event)" />
      <MChoiceItem :model-value="pinPrompt" icon="dialpad" :title="st.pinPrompt" :help="st.pinPromptDesc" :options="pinPromptChoices" :cancel-label="t.common.cancel" data-panel-option="pinPrompt" @update:model-value="setPinPrompt" />
    </MGroup>
  </MSheet>
  <MSheet :model-value="sheet === 'bigscreen'" :title="st.bigScreen" side="end" :close-label="fs.close" @update:model-value="closeSheet">
    <MGroup>
      <MSwitchItem :model-value="autoLaunchDesktop" :title="t.stream.autoLaunchDesktopUI" :info="t.stream.autoLaunchDesktopUIDesc" data-panel-option="autoLaunchDesktop" @update:model-value="setDesktopLaunch" />
      <MSwitchItem v-for="[key, name, info] in bigScreen" :key="key" :model-value="Boolean(bigScreenSettings[key])" :title="name" :info="info" :data-panel-option="key" @update:model-value="setBigScreenSetting(key, $event)" />
    </MGroup>
  </MSheet>

  <MSheet :model-value="sheet === 'helpers'" :title="st.launchAssistant" side="end" :close-label="fs.close" @update:model-value="closeSheet">
    <p class="m-panel-opt__lead">{{ st.launchAssistantDesc }}</p>
    <MGroup>
      <MPathItem v-for="h in helpers" :key="h.id" :label="h.name" :info="h.description" :model-value="getGlobalPath(h.id, 'path') || ''" :placeholder="h.params.find((p) => p.key === 'path')?.placeholder || ''" :browse="hasTauri ? browseTool(h.id) : null" :browse-label="fs.chooseFolder" :data-panel-option="`tool:${h.id}`" @update:model-value="setGlobalPath(h.id, 'path', $event)" />
    </MGroup>
  </MSheet>

  <MSheet :model-value="sheet === 'pet'" :title="st.pet" side="end" :close-label="fs.close" @update:model-value="closeSheet">
    <!-- the pet on or off: the first row of the sheet -->
    <MGroup>
      <MSwitchItem v-model="speech.masterEnabled.value" icon="pets" :title="t.petTool.master" :info="t.petTool.masterDesc" data-panel-option="petMaster" />
      <MItem action icon="language" :title="t.petTool.language" :text="t.petTool.languageDesc" data-panel-option="petLanguage" @click="toggleLocale">
        <template #trail><span class="m-item__count">{{ locale === 'zh' ? 'EN' : '中' }}</span></template>
      </MItem>
    </MGroup>

    <!-- 对话 -->
    <MSection :title="t.petTool.tabs.speech">
      <MGroup>
        <MSwitchItem v-model="speech.randomEnabled.value" icon="forum" :title="t.petTool.random" :info="t.petTool.randomDesc" :disabled="!speech.masterEnabled.value" data-panel-option="petRandom" />
        <MItem v-if="speech.masterEnabled.value && speech.randomEnabled.value" icon="timer" :title="t.petTool.speechInterval" :text="t.petTool.speechIntervalDesc" stack data-panel-option="petSpeechInterval">
          <template #control><MSeg v-model="speech.randomIntervalSec.value" block :label="t.petTool.speechInterval" :options="speechSeconds" /></template>
        </MItem>
        <MItem v-if="speech.masterEnabled.value && speech.randomEnabled.value" icon="swap_vert" :title="t.petTool.jitter" :text="t.petTool.jitterDesc" stack data-panel-option="petJitter">
          <template #control><MSeg v-model="speech.jitterPercent.value" block :label="t.petTool.jitter" :options="jitterOptions" /></template>
        </MItem>
      </MGroup>
    </MSection>

    <!-- 桌面观察 -->
    <MSection :title="t.petTool.vision">
      <MGroup>
        <MSwitchItem :model-value="petEnabled" icon="visibility" :title="st.deskObserve" :info="t.petTool.visionHelp" :disabled="!speech.masterEnabled.value || !speech.aiReady.value" data-panel-option="deskObserve" @update:model-value="togglePet" />
        <MItem v-if="speech.masterEnabled.value && !speech.aiReady.value" icon="warning" :title="t.petTool.aiKeyMissing" :text="t.petTool.aiKeyMissingDesc" data-panel-option="petAiMissing" />
        <MItem v-if="speech.masterEnabled.value && petEnabled" icon="timer" :title="st.observeInterval" :text="petSeconds < 60 ? `${st.observeIntervalDesc} ⚠ ${t.petTool.visionCostHint}` : st.observeIntervalDesc" stack data-panel-option="observeInterval">
          <template #control><MSeg v-model="petSeconds" block :label="st.observeInterval" :options="intervals" /></template>
        </MItem>
        <MItem v-if="speech.masterEnabled.value && petEnabled" action icon="touch_app" :title="st.pokeMita" :text="pokeFailed ? t.petTool.pokeFailed : st.pokeMitaDesc" :disabled="isObserving || !speech.aiReady.value" data-panel-option="pokeMita" @click="poke">
          <template #trail><span class="m-item__count">{{ isObserving ? st.pokeBtnObserving : st.pokeBtn }}</span></template>
        </MItem>
        <MItem action icon="history" :title="t.petTool.visionHistory" :text="t.petTool.visionHistoryDesc" data-panel-option="petHistory" @click="speech.toggleHistory">
          <template #trail><span class="m-item__count">{{ t.petTool.visionHistoryView }}</span></template>
        </MItem>
        <template v-if="speech.historyOpen.value">
          <MItem v-if="!speech.history.value.length" icon="inbox" :title="t.petTool.visionHistoryEmpty" />
          <MItem v-for="(entry, i) in speech.history.value" :key="i" icon="schedule" :title="entry.text" :text="historyTime(entry.timestamp)" />
          <MItem v-if="speech.history.value.length" action icon="delete" :title="t.petTool.visionHistoryClear" data-panel-option="petHistoryClear" @click="speech.clearHistory" />
        </template>
      </MGroup>
      <MFooter>{{ t.petTool.visionDesc }}</MFooter>
    </MSection>

    <!-- 快捷键 -->
    <MSection :title="t.petTool.tabs.shortcuts">
      <MGroup>
        <MSwitchItem :model-value="speech.shortcut.value.enabled" icon="keyboard" :title="t.petTool.toolbarShortcut" :info="t.petTool.toolbarShortcutDesc" :disabled="speech.shortcut.value.pending" data-panel-option="petShortcut" @update:model-value="speech.setShortcut" />
        <MItem v-if="speech.shortcut.value.error" icon="error" :title="t.petTool.toolbarShortcutStateError" data-panel-option="petShortcutError" />
        <MItem v-else-if="speech.shortcut.value.enabled && !speech.shortcut.value.registered && !speech.shortcut.value.pending" icon="warning" :title="t.petTool.toolbarShortcutUnavailable" data-panel-option="petShortcutUnavailable" />
      </MGroup>
    </MSection>

    <MGroup>
      <MItem action icon="restart_alt" :title="t.petTool.reset" :text="t.petTool.resetTooltip" data-panel-option="petReset" @click="speech.resetDefaults" />
    </MGroup>
  </MSheet>
  <MDialog v-model="consent" :title="t.petTool.visionPrivacyConfirm.title" icon="visibility" tone="info">
    <p>{{ t.petTool.visionPrivacyConfirm.message }}</p>
    <template #actions><MButton variant="text" @click="consent = false">{{ t.petTool.visionPrivacyConfirm.cancel }}</MButton><MButton @click="acceptPet">{{ t.petTool.visionPrivacyConfirm.accept }}</MButton></template>
  </MDialog>

  <MSheet :model-value="sheet === 'expert'" :title="st.advanced" side="end" :close-label="fs.close" @update:model-value="closeSheet">
    <MGroup>
      <MExpertItem stack :title="st.logLevel" :value="st.logLevels[settings.logLevel]" :changed="settings.logLevel !== defaultDesktopSettings.logLevel" :desc="st.logLevelDesc" :effect="X.logLevel" :def-text="st.logLevels[defaultDesktopSettings.logLevel]" :texts="X" data-panel-option="logLevel" @reset="reset('logLevel')">
        <MSeg :model-value="settings.logLevel" block :label="st.logLevel" :options="logOptions" @update:model-value="set('logLevel', $event)" />
      </MExpertItem>
    </MGroup>
    <MButton variant="text" icon="restart_alt" @click="resetAll">{{ st.resetDefaults }}</MButton>
  </MSheet>

</template>

<style>
.m-panel-opt__lead { margin: 0 0 12px; font: var(--m-body-medium); color: var(--md-sys-color-on-surface-variant); }
</style>
