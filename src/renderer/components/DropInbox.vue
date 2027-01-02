<script setup>
import { computed, onMounted, ref } from 'vue'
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
    policy.value = data.policy
    clients.value = data.clients || []
    if (value) notify.snack(zh.value ? '收件箱设置已保存' : 'Inbox settings saved')
  } catch (error) {
    if (String(error) !== 'unsupported') notify.snack(zh.value ? '请检查本地目录、限额和主机连接' : 'Check local folder, limits and host connection')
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
onMounted(() => load())
</script>

<template>
  <MSection v-if="policy" :title="zh ? '文件传输 · 主机收件箱' : 'File transfer · Host inbox'">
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
