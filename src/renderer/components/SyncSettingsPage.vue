<script setup>
import { computed, nextTick, onMounted, ref } from 'vue'
import { MButton, MChip, MDialog, MExpander, MExpertItem, MGroup, MIconButton, MItem, MNotice, MPage, MSection, MSwitch, MSwitchItem, useNotify } from 'foundation-ui/vue'
import { panelExpertTexts } from '../composables/panelExpertTexts.js'
import { usePanelPart } from '../composables/panelParts.js'
import { sharedFolders as mappings, sharedFolderListError, refreshSharedFolders, forgetSharedFolder, folderProblem } from '../composables/sharedFolderHealth.js'
import { defaultDesktopSettings, desktopSettings as settings, desktopSettingsStatus, failureReason, loadDesktopSettings, saveDesktopSettings } from '../desktop/composables/useDesktopSettings.js'
import { isTauriRuntime } from '../desktop/composables/useTauri.js'
import { useI18n } from '../desktop/i18n/index.js'
import DropInbox from './DropInbox.vue'
import { fileMapping } from '../tauri-adapter.js'

const props = defineProps({
  clipboardSyncEnabled: Boolean,
  clipboardSyncState: { type: String, default: 'unknown' },
  actions: { type: Object, required: true },
})

const { t, locale } = useI18n()
const st = computed(() => t.value.settings)
const notify = useNotify()
const hasTauri = ref(false)
const settingsReady = ref(false)
const settingsBusy = ref(false)
const settingsDisabled = computed(() => !settingsReady.value || settingsBusy.value)
const page = ref(null)
const sharingSection = ref(null)
const advancedSection = ref(null)
const advancedOpen = ref(false)
const X = computed(() => panelExpertTexts(locale.value))

const clipboardSyncDisabled = computed(() => settings.value.clipboardSyncEnabled === false)
const clipboardSyncWorking = computed(() => !clipboardSyncDisabled.value && props.clipboardSyncEnabled)
const clipboardStatus = computed(() => {
  const s = t.value.sidebar
  if (clipboardSyncWorking.value) return s.connected
  if (clipboardSyncDisabled.value || props.clipboardSyncState === 'off') return s.off
  if (props.clipboardSyncState === 'degraded') return s.degraded
  if (props.clipboardSyncState === 'disabled') return s.hostOff
  return s.notConnected
})

async function set(key, value) {
  if (settingsDisabled.value) return
  settingsBusy.value = true
  try {
    await saveDesktopSettings({ ...settings.value, [key]: value })
  } catch (error) {
    notify.snack([st.value.saveError, failureReason(error)].filter(Boolean).join(' '))
  } finally {
    settingsBusy.value = false
  }
}
const reset = key => set(key, defaultDesktopSettings[key])

async function loadSettings() {
  settingsBusy.value = true
  try { await loadDesktopSettings() } finally { settingsBusy.value = false }
}

const fs = computed(() => t.value.fileSharing)
const activeShares = computed(() => mappings.value.filter(row => !folderProblem(row, fs.value)).length)
const listError = computed(() => sharedFolderListError.value == null ? '' : friendly(sharedFolderListError.value))
const menuError = ref('')
const registered = computed(() => desktopSettingsStatus.value?.fileMappingMenuRegistered)
const sharing = ref({ loading: false, busy: false, error: '' })
const friendly = (e) => String(e?.message || e || fs.value.operationFailed)
async function loadMappings() {
  if (!hasTauri.value) return
  sharing.value.loading = true
  try { await refreshSharedFolders() } finally { sharing.value.loading = false }
}
async function addFolder() {
  sharing.value.busy = true; sharing.value.error = ''
  try {
    const { open: pick } = await import('@tauri-apps/plugin-dialog')
    const path = await pick({ directory: true, multiple: false })
    if (!path) return
    const m = await fileMapping.quickShareFolder(path)
    await loadMappings()
    notify.snack(fs.value.sharedSuccess.replace('{name}', m?.name || String(path).split(/[\\/]/).pop()))
  } catch (e) { sharing.value.error = friendly(e) } finally { sharing.value.busy = false }
}
const revoking = ref(null)
async function revoke() {
  const m = revoking.value; revoking.value = null
  if (!m?.id) return
  sharing.value.busy = true
  try { await fileMapping.remove(m.id); forgetSharedFolder(m.id); notify.snack(fs.value.revokedSuccess.replace('{name}', m.name || m.id)) } catch (e) { sharing.value.error = friendly(e) } finally { sharing.value.busy = false }
}
async function menu(on) {
  if (sharing.value.busy || settingsDisabled.value) return
  sharing.value.busy = true
  settingsBusy.value = true
  menuError.value = ''
  try {
    if (on) await fileMapping.installMenu()
    else await fileMapping.uninstallMenu()
    await loadDesktopSettings()
    if (registered.value === on) notify.snack(on ? fs.value.menuInstalled : fs.value.menuRemoved)
    else if (registered.value != null) menuError.value = fs.value.operationFailed
  } catch (e) {
    menuError.value = friendly(e)
    await loadDesktopSettings()
  } finally {
    settingsBusy.value = false
    sharing.value.busy = false
  }
}

onMounted(async () => {
  hasTauri.value = await isTauriRuntime()
  void loadMappings()
  await loadSettings()
  settingsReady.value = true
})

function showTarget(target) {
  if (!target) return false
  target.scrollIntoView({ block: 'nearest' })
  target.focus({ preventScroll: true })
}
usePanelPart('sharing', () => showTarget(sharingSection.value))
for (const part of ['clipboardSyncEnabled', 'explorerMenu', 'advanced', 'textContextEnabled', 'clipboardFilesEnabled']) {
  usePanelPart(part, () => {
    if (part === 'advanced' || part === 'textContextEnabled') advancedOpen.value = true
    void nextTick(() => {
      const target = part === 'advanced' ? advancedSection.value : page.value?.querySelector('[data-panel-option="' + part + '"]')
      showTarget(target)
    })
  })
}
</script>

<template>
  <MPage :title="t.sidebar.syncFeatures">
    <div ref="page" class="sync-settings">
      <MNotice>{{ st.syncClientTip }}</MNotice>
      <MSection :title="t.sidebar.clipboardSync">
        <MGroup>
          <MItem wrap icon="content_paste" :title="fs.status">
            <template #trail>
              <MChip :tone="clipboardSyncWorking ? 'ok' : clipboardSyncState === 'degraded' && !clipboardSyncDisabled ? 'warn' : 'neutral'" :icon="clipboardSyncWorking ? 'check_circle' : clipboardSyncState === 'degraded' && !clipboardSyncDisabled ? 'warning' : ''">{{ clipboardStatus }}</MChip>
              <MButton variant="outlined" size="sm" @click="actions.showClipboardSyncStatus">{{ t.sidebar.viewStatus }}</MButton>
            </template>
          </MItem>
          <MSwitchItem icon="content_paste" :title="st.clipboardSyncEnabled" :text="st.clipboardSyncEnabledDesc" :model-value="Boolean(settings.clipboardSyncEnabled)" :disabled="settingsDisabled" data-panel-option="clipboardSyncEnabled" tabindex="-1" @update:model-value="set('clipboardSyncEnabled', $event)" />
        </MGroup>
      </MSection>
      <DropInbox v-if="hasTauri" :locale="locale" />
      <MSection :aria-label="st.clipboardFilesEnabled">
        <MGroup>
          <MSwitchItem icon="file_copy" :title="st.clipboardFilesEnabled" :text="st.clipboardFilesEnabledDesc" :info="st.clipboardFilesEffect" :model-value="Boolean(settings.clipboardFilesEnabled)" :disabled="settingsDisabled" data-panel-option="clipboardFilesEnabled" tabindex="-1" @update:model-value="set('clipboardFilesEnabled', $event)">
            <template #extra>
              <MIconButton v-if="Boolean(settings.clipboardFilesEnabled) !== defaultDesktopSettings.clipboardFilesEnabled" icon="restart_alt" :label="X.reset" :disabled="settingsDisabled" @click="reset('clipboardFilesEnabled')" />
            </template>
          </MSwitchItem>
        </MGroup>
      </MSection>
      <div ref="sharingSection" tabindex="-1" role="region" :aria-label="fs.title">
        <MSection :title="fs.title">
          <MGroup>
            <MItem icon="info" :title="fs.status" :text="!hasTauri ? fs.desktopOnly : sharing.loading ? fs.syncing : listError ? fs.operationFailed : mappings.length ? fs.shareCount.replace('{count}', activeShares) : fs.notShared">
              <template #trail><MIconButton icon="refresh" :label="fs.refresh" :disabled="sharing.loading || sharing.busy || !hasTauri" @click="loadMappings" /></template>
            </MItem>
            <p v-if="listError" class="sync-settings__error" role="alert">{{ listError }}</p>
            <MItem v-for="m in mappings" :key="m.id" :icon="folderProblem(m, fs) ? 'warning' : 'folder'" :title="m.name || m.id" :text="[m.path, folderProblem(m, fs)].filter(Boolean).join(' · ')">
              <template #trail><MIconButton icon="delete" :label="fs.revoke" :disabled="sharing.busy || sharing.loading" @click="revoking = m" /></template>
            </MItem>
            <MItem action icon="add" :title="fs.sharedFolders" :text="fs.sharedFoldersDesc" :disabled="sharing.busy || sharing.loading || !hasTauri" data-panel-option="sharedFolders" @click="addFolder" />
            <p v-if="sharing.error" class="sync-settings__error" role="alert">{{ sharing.error }}</p>
            <MItem icon="link" :title="fs.explorerMenu" :text="fs.explorerMenuDesc" data-panel-option="explorerMenu" tabindex="-1">
              <template #trail>
                <MButton :variant="registered === true ? 'tonal' : 'text'" :aria-pressed="registered === true" size="sm" :disabled="sharing.busy || settingsDisabled || !hasTauri" @click="menu(true)">{{ fs.enable }}</MButton>
                <MButton :variant="registered === false ? 'tonal' : 'text'" :aria-pressed="registered === false" size="sm" :disabled="sharing.busy || settingsDisabled || !hasTauri" @click="menu(false)">{{ fs.disable }}</MButton>
              </template>
            </MItem>
            <MItem v-if="hasTauri && registered == null" :title="fs.menuStateUnknown">
              <template #trail><MIconButton icon="refresh" :label="fs.refresh" :disabled="settingsDisabled" @click="loadSettings" /></template>
            </MItem>
          </MGroup>
          <p v-if="menuError" class="sync-settings__error" role="alert">{{ menuError }}</p>
        </MSection>
      </div>
      <div ref="advancedSection" tabindex="-1">
        <MExpander v-model:open="advancedOpen" :title="st.advanced">
          <MGroup>
            <MExpertItem :title="st.textContextEnabled" :value="settings.textContextEnabled ? X.enabled : X.disabled" :changed="Boolean(settings.textContextEnabled) !== defaultDesktopSettings.textContextEnabled" :desc="st.textContextEnabledDesc" :effect="X.textContext" :def-text="defaultDesktopSettings.textContextEnabled ? X.enabled : X.disabled" :texts="X" :disabled="settingsDisabled" tabindex="-1" data-panel-option="textContextEnabled" @reset="reset('textContextEnabled')">
              <MSwitch :disabled="settingsDisabled" :model-value="Boolean(settings.textContextEnabled)" :label="st.textContextEnabled" @update:model-value="set('textContextEnabled', $event)" />
            </MExpertItem>
          </MGroup>
        </MExpander>
      </div>
    </div>
    <MDialog :model-value="!!revoking" :title="fs.revoke" icon="delete" tone="warning" @update:model-value="(v) => { if (!v) revoking = null }">
      <p>{{ revoking && fs.revokeConfirm.replace('{name}', revoking.name || revoking.id) }}</p>
      <template #actions><MButton variant="text" @click="revoking = null">{{ fs.close }}</MButton><MButton variant="danger" @click="revoke">{{ fs.revoke }}</MButton></template>
    </MDialog>
  </MPage>
</template>

<style scoped>
.sync-settings { display: grid; gap: 16px; }
.sync-settings__error { margin: 8px 16px 0; font: var(--m-body-small); color: var(--md-sys-color-error); }
</style>
