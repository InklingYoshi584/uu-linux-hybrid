<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { NButton, NPopconfirm } from 'naive-ui'
import { RefreshCw } from 'lucide-vue-next'
import { api, message } from './api'
import { activity, componentBusy, service, sessionBusy } from './state'

const props = defineProps<{ revision: number }>()
type Cache = {
  images: { count: number; bytes: number } | null
  wine_bytes: number | null
  wine_busy: boolean
  writable: boolean
}
const cache = ref<Cache>()
const pending = ref('')
const error = ref('')
const notice = ref('')
const busy = computed(() => !cache.value?.writable || Boolean(pending.value || service.value?.stopping))
const blocked = computed(() => {
  if (sessionBusy.value) return '请先停止加速，再重置环境。'
  if (componentBusy.value) return '请等待组件操作完成。'
  if (cache.value?.wine_busy) return 'Wine 正在使用，请稍后刷新。'
  if (activity.value === undefined) return '正在确认加速状态。'
  return ''
})
function size(bytes: number) {
  if (!bytes) return '0 B'
  const index = Math.min(3, Math.floor(Math.log2(bytes) / 10))
  return (bytes / 1024 ** index).toFixed(index ? 1 : 0) + ' ' + ['B', 'KiB', 'MiB', 'GiB'][index]
}
let sequence = 0
async function load() {
  const current = ++sequence
  try {
    const data = await api<Cache>('cache')
    if (current === sequence) cache.value = data
  } catch (e) { if (current === sequence) error.value = message(e) }
}
async function clean(kind: 'images' | 'wine') {
  if (busy.value || (kind === 'wine' && blocked.value)) return
  pending.value = kind
  error.value = notice.value = ''
  try {
    await api('cache/' + kind, undefined, { method: 'DELETE' })
    notice.value = kind === 'wine' ? 'Wine 环境已重置，下次使用时自动创建。' : '游戏图片缓存已清理。'
  } catch (e) { error.value = message(e) }
  finally { await load(); pending.value = '' }
}
watch(() => props.revision, () => { if (!pending.value) void load() }, { immediate: true })
</script>

<template>
  <section class="panel cache-panel">
    <header><h2>缓存管理</h2><NButton text aria-label="刷新缓存用量" :disabled="Boolean(pending)" @click="error = notice = ''; load()"><RefreshCw :size="16" /></NButton></header>
    <template v-if="cache">
      <div class="cache-row">
        <div><h3>游戏图片</h3><p>{{ cache.images ? cache.images.count + ' 张 · ' + size(cache.images.bytes) : '用量未知' }}</p></div>
        <NPopconfirm positive-text="清理" negative-text="取消" @positive-click="clean('images')">
          <template #trigger><NButton size="small" :loading="pending === 'images'" :disabled="busy || cache.images?.count === 0">清理缓存</NButton></template>
          清理后，浏览游戏时会重新下载图片。
        </NPopconfirm>
      </div>
      <div class="cache-row">
        <div><h3>Wine 运行环境</h3><p>{{ cache.wine_bytes == null ? '用量未知' : size(cache.wine_bytes) }}</p></div>
        <NPopconfirm positive-text="重置" negative-text="取消" @positive-click="clean('wine')">
          <template #trigger><NButton size="small" :loading="pending === 'wine'" :disabled="busy || Boolean(blocked) || cache.wine_bytes === 0">重置环境</NButton></template>
          仅重置本项目的 Wine 环境。下次启动可能较慢，组件和登录会保留。
        </NPopconfirm>
      </div>
      <p>{{ !cache.writable ? '请在本机管理缓存。' : blocked || '引擎启动异常时可尝试重置 Wine 环境。' }}</p>
    </template>
    <p v-else-if="!error">正在统计缓存…</p>
    <p v-if="error" class="notice error" role="alert">{{ error }}</p>
    <p v-else-if="notice" role="status">{{ notice }}</p>
  </section>
</template>

<style scoped>
header,.cache-row { display: flex; justify-content: space-between; align-items: center; gap: 8px; }
.cache-row { padding: 14px 0; }
.cache-row + .cache-row { border-top: 1px solid var(--line); }
p:not(.notice) { margin-top: 4px; font-size: 13px; color: var(--muted); }
</style>
