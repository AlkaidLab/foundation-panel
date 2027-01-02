<script setup>
import { computed, onMounted, onBeforeUnmount, ref } from 'vue'
import { MButton, MGroup, MItem, MSection, MSwitchItem, useNotify } from 'foundation-ui/vue'
import { invoke } from '@tauri-apps/api/core'
import { open } from '@tauri-apps/plugin-dialog'

import { useI18n } from '../desktop/i18n/index.js'

const { t } = useI18n()
const inbox = computed(() => t.value.inbox)
const policy = ref(null)
const clients = ref([])
const busy = ref(false)
const notify = useNotify()
async function load(value = null) {
  busy.value = true
  try {
    const data = await invoke('drop_settings', { policy: value })
    if (!value) policy.value = data.policy
    if (value) notify.snack(inbox.value.saved)
  } catch (error) {
    if (String(error) !== 'unsupported') notify.snack(inbox.value.invalid)
  } finally {
    busy.value = false
  }
}
async function choose() {
  const path = await open({ directory: true, multiple: false })
  if (path) policy.value.directory = path
}
function toggle(id, checked) {
  const ids = new Set(policy.value.devices)
  if (checked) ids.add(id)
  else ids.delete(id)
  policy.value.devices = [...ids]
}
const offline = ref(false)
const pending = ref(null)
async function devices() {
  try {
    clients.value = await invoke('drop_devices')
    offline.value = false
  } catch { offline.value = true }
}
async function recovery(confirm = null) {
  try { pending.value = await invoke('drop_recovery', { confirm }) }
  catch { if (confirm) notify.snack(inbox.value.check) }
}
async function acknowledge() {
  const token = pending.value
  const { ask } = await import('@tauri-apps/plugin-dialog')
  if (await ask(inbox.value.confirm)) {
    await recovery(token)
  }
}
let timer
onMounted(() => {
  load()
  devices()
  recovery()
  timer = setInterval(() => recovery(), 5000)
})
onBeforeUnmount(() => clearInterval(timer))
</script>

<template>
  <MSection v-if="policy" :title="inbox.title">
    <MButton v-if="offline" variant="tonal" @click="devices">{{ inbox.refresh }}</MButton>
    <MButton v-if="pending" variant="tonal" @click="acknowledge">{{ inbox.pending }}</MButton>
    <MGroup>
      <MSwitchItem icon="move_to_inbox" :title="inbox.enable"
        :text="inbox.hint"
        v-model="policy.enabled" />
      <MSwitchItem v-for="c in clients" :key="c.uuid" :title="c.name || c.uuid" :text="c.uuid"
        :model-value="policy.devices.includes(c.uuid)" :disabled="!policy.enabled || c.enabled === false"
        @update:model-value="toggle(c.uuid, $event)" />
      <MItem action icon="folder" :title="inbox.choose" :text="policy.directory" @click="choose" />
    </MGroup>
    <div class="inbox-options">
      <label>{{ inbox.file }} (GiB) <input v-model.number="policy.fileGib" type="number" min="1" max="1024"></label>
      <label>{{ inbox.batch }} (GiB) <input v-model.number="policy.batchGib" type="number" min="1" max="4096"></label>
      <label>{{ inbox.reserve }} (MiB) <input v-model.number="policy.reserveMib" type="number" min="0" max="1048576"></label>
      <MButton :disabled="busy" @click="load(policy)">{{ inbox.save }}</MButton>
      <MButton variant="tonal" @click="invoke('open_drop_inbox').catch(() => notify.snack(inbox.failed))">{{ inbox.open }}</MButton>
    </div>
  </MSection>
</template>

<style scoped>
.inbox-options { display: flex; flex-wrap: wrap; align-items: center; gap: 12px; padding: 12px 16px; }
input { width: 6em; padding: 6px; font: inherit; color: inherit; background: transparent; border: 1px solid currentColor; border-radius: 8px; }
</style>
