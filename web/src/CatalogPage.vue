<script setup lang="ts">
import GameImage from './GameImage.vue'
import { computed, onUnmounted, ref, watch } from 'vue'
import { NButton, NCheckbox, NInput, NPagination, NSelect } from 'naive-ui'
import { ArrowUpRight, Gamepad2, Search } from 'lucide-vue-next'
import { api, message, number, platformLabel, platforms } from './api'
import type { GamePage } from './api'

const props = defineProps<{ route: string }>()
const emit = defineEmits<{ catalog: [hash: string] }>()
const search = ref('')
const platform = ref('')
const free = ref(false)
const result = ref<GamePage>()
const loading = ref(true)
const error = ref('')
const options = [{ value: '', label: '全部平台' }, ...Object.entries(platforms).map(([value, label]) => ({ value, label }))]
let request: AbortController | undefined
let debounce: number | undefined
function query(page: number) {
  const params = new URLSearchParams()
  if (search.value.trim()) params.set('q', search.value.trim())
  if (platform.value) params.set('platform', platform.value)
  if (free.value) params.set('free', 'true')
  if (page > 1) params.set('page', String(page))
  return params
}
async function load(page = 1) {
  clearTimeout(debounce)
  request?.abort()
  const task = new AbortController()
  request = task
  error.value = ''
  loading.value = true
  const params = query(page)
  const hash = params.size ? `#games?${params}` : '#games'
  history.replaceState(null, '', hash)
  emit('catalog', hash)
  try { result.value = await api<GamePage>(`catalog?${params}`, undefined, { signal: task.signal }) }
  catch (e) { if (!task.signal.aborted) error.value = message(e) }
  finally { if (!task.signal.aborted) loading.value = false }
}
function changed(value: string) {
  search.value = value
  clearTimeout(debounce)
  debounce = window.setTimeout(() => void load(), 220)
}
watch(() => props.route, route => {
  const params = new URLSearchParams(route.split('?')[1])
  search.value = params.get('q') || ''
  platform.value = params.get('platform') || ''
  free.value = params.get('free') === 'true'
  void load(Math.max(1, Number(params.get('page')) || 1))
}, { immediate: true })
onUnmounted(() => { clearTimeout(debounce); request?.abort() })
const total = computed(() => result.value?.total ?? 0)
</script>

<template>
  <div class="page-heading"><h1>游戏库</h1><p>搜索游戏或服务，查看可用区服与加速节点。</p></div>
  <section class="panel catalog-panel">
    <form class="filter-bar" @submit.prevent="load()">
      <NInput class="catalog-search" :value="search" clearable placeholder="输入游戏名称、别名或拼音" :input-props="{ 'aria-label':'搜索游戏' }" @update:value="changed">
        <template #prefix><Search :size="17" /></template>
      </NInput>
      <NSelect class="platform-filter" :value="platform" :options="options" aria-label="平台" @update:value="value => { platform = value; load() }" />
      <NCheckbox :checked="free" @update:checked="value => { free = value; load() }">仅免费</NCheckbox>
    </form>
    <header class="list-heading"><h2>游戏与服务</h2><span class="muted" role="status">{{ loading ? '正在查询…' : error ? '' : `${number.format(total)} 个结果` }}</span></header>
    <p v-if="error" class="notice error" role="alert">{{ error }} <NButton text @click="load()">重试</NButton></p>
    <div v-else-if="!loading && !total" class="empty"><Gamepad2 :size="29" /><p>没有匹配的游戏。试试其他名称或调整筛选。</p></div>
    <ul v-if="result?.games.length && !error" class="game-grid" :aria-busy="loading">
      <li v-for="game in result.games" :key="game.id">
        <a class="game-card" :href="`#game/${encodeURIComponent(game.id)}`">
          <GameImage :id="game.id" kind="logo" />
          <span class="grow"><strong>{{ game.name }}</strong><small>{{ game.subtitle && game.subtitle !== game.name ? game.subtitle : platformLabel(game.platform) }}</small></span>
          <span v-if="game.free" class="pill free">免费</span><ArrowUpRight :size="16" />
        </a>
      </li>
    </ul>
    <div v-if="(result?.pages || 0) > 1" class="pagination">
      <NPagination :page="result?.page" :page-count="result?.pages" :page-slot="5" :disabled="loading" @update:page="load" />
    </div>
  </section>
</template>
