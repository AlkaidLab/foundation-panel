<script setup>
import { computed, onMounted, onBeforeUnmount, ref } from 'vue'
import { MButton, MGroup, MItem, MSection, MSwitchItem, useNotify } from 'foundation-ui/vue'
import { invoke } from '@tauri-apps/api/core'
import { open } from '@tauri-apps/plugin-dialog'

const props = defineProps({ locale: String })
const zh = computed(() => props.locale?.startsWith('zh'))
const policy = ref(null)
const clients = ref([])
const busy = ref(false)
const notify = useNotify()
async function load(value = null) {
  busy.value = true
  try {
    const data = await invoke('drop_settings', { policy: value })
    if (!value) policy.value = data.policy
    if (value) notify.snack(zh.value ? '收件箱设置已保存' : 'Inbox settings saved')
  } catch (error) {
    if (String(error) !== 'unsupported') notify.snack(zh.value ? '请检查本地目录和限额' : 'Check local folder and limits')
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
  catch { if (confirm) notify.snack(zh.value ? '请重新检查收件箱' : 'Check the inbox again') }
}
async function acknowledge() {
  const token = pending.value
  const { ask } = await import('@tauri-apps/plugin-dialog')
  if (await ask(zh.value ? '已核对收件箱？仅清除待确认记录，保留所有文件，停止补报。' : 'Checked the inbox? Forget the pending receipt and stop retrying. All files will be kept.')) {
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
  <MSection v-if="policy" :title="zh ? '文件传输 · 主机收件箱' : 'File transfer · Host inbox'">
    <MButton v-if="offline" variant="tonal" @click="devices">{{ zh ? '无法获取配对设备，重试' : 'Retry loading paired devices' }}</MButton>
    <MButton v-if="pending" variant="tonal" @click="acknowledge">{{ zh ? '上次接收尚未确认 · 核对后清除记录' : 'Unconfirmed transfer · Review and dismiss' }}</MButton>
    <MGroup>
      <MSwitchItem icon="move_to_inbox" :title="zh ? '允许拖入文件' : 'Allow file drops'"
        :text="zh ? '需要开启剪贴板同步和文件复制。仅允许下方选中的设备，文件不会自动打开。' : 'Requires clipboard sync and file copying. Only selected devices can send files. Files stay closed.'"
        v-model="policy.enabled" />
      <MSwitchItem v-for="c in clients" :key="c.uuid" :title="c.name || c.uuid" :text="c.uuid"
        :model-value="policy.devices.includes(c.uuid)" :disabled="!policy.enabled || c.enabled === false"
        @update:model-value="toggle(c.uuid, $event)" />
      <MItem action icon="folder" :title="zh ? '选择本地收件箱' : 'Choose local inbox'" :text="policy.directory" @click="choose" />
    </MGroup>
    <div class="inbox-options">
      <label>{{ zh ? '单文件' : 'Per file' }} (GiB) <input v-model.number="policy.fileGib" type="number" min="1" max="1024"></label>
      <label>{{ zh ? '每批' : 'Per batch' }} (GiB) <input v-model.number="policy.batchGib" type="number" min="1" max="4096"></label>
      <label>{{ zh ? '保留空间' : 'Free reserve' }} (MiB) <input v-model.number="policy.reserveMib" type="number" min="0" max="1048576"></label>
      <MButton :disabled="busy" @click="load(policy)">{{ zh ? '保存设置' : 'Save settings' }}</MButton>
      <MButton variant="tonal" @click="invoke('open_drop_inbox').catch(() => notify.snack(zh ? '无法打开已保存的目录' : 'Cannot open saved folder'))">{{ zh ? '打开收件箱' : 'Open inbox' }}</MButton>
    </div>
  </MSection>
</template>

<style scoped>
.inbox-options { display: flex; flex-wrap: wrap; align-items: center; gap: 12px; padding: 12px 16px; }
input { width: 6em; padding: 6px; font: inherit; color: inherit; background: transparent; border: 1px solid currentColor; border-radius: 8px; }
</style>
