<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref, shallowRef } from 'vue'
import { api, type SessionMetrics } from './api'

const props = defineProps<{ id: number }>()
const snapshot = shallowRef<SessionMetrics>()
const packets = ref(false)
const hover = ref<number>()
const offline = ref(false)
const lifetime = new AbortController()
let busy = false
let timer: number
async function refresh() {
  if (busy || document.hidden) return
  busy = true
  try {
    const data = await api<SessionMetrics | null>('acceleration/metrics', undefined, { signal: lifetime.signal, timeoutMs: 3000 })
    offline.value = data?.id !== props.id
    if (data && !offline.value) snapshot.value = data
  } catch { offline.value = true }
  finally { busy = false }
}
onMounted(() => {
  void refresh()
  timer = window.setInterval(refresh, 1000)
  document.addEventListener('visibilitychange', refresh)
})
onUnmounted(() => {
  lifetime.abort()
  clearInterval(timer)
  document.removeEventListener('visibilitychange', refresh)
})

function bytes(n: number) {
  const i = Math.min(4, Math.floor(Math.log(Math.max(1,n)) / Math.log(1024)))
  return (n / 1024 ** i).toFixed(i ? 1 : 0) + ' ' + ['B','KiB','MiB','GiB','TiB'][i]
}
function clock(ms: number) {
  return [ms / 3600000, ms / 60000 % 60, ms / 1000 % 60].map(n => String(Math.floor(n)).padStart(2,'0')).join(':')
}
const elapsed = computed(() => snapshot.value?.elapsed_ms ?? 0)
const series = computed(() => (snapshot.value?.history ?? []).map(s => ({
  ms: s.ms, down: packets.value ? s.rx : s.down, up: packets.value ? s.tx : s.up,
})))
const peak = computed(() => Math.max(1, ...series.value.map(s => Math.max(s.up, s.down))))
const x = (ms: number) => 600 - Math.max(0, elapsed.value - ms) / 500
function line(key: 'down' | 'up') {
  return computed(() => series.value.map((s,i,a) =>
    (i && s.ms - a[i-1].ms < 2000 ? 'L' : 'M') + x(s.ms) + ' ' + (96 - 90 * s[key] / peak.value)
  ).join(' '))
}
const download = line('down')
const upload = line('up')
const current = computed(() => {
  if (hover.value == null) {
    const last = series.value.at(-1)
    return !offline.value && last && elapsed.value - last.ms < 2200 ? last : undefined
  }
  const target = elapsed.value - (600 - hover.value) * 500
  return series.value.find(s => Math.abs(s.ms - target) <= 600)
})
function inspect(e: PointerEvent) {
  const rect = (e.currentTarget as SVGElement).getBoundingClientRect()
  hover.value = (e.clientX - rect.left) * 600 / rect.width
}
function rate(n?: number) {
  return n == null ? '—' : packets.value ? n + ' PPS' : bytes(n) + '/s'
}
</script>

<template>
  <section class="monitor" aria-label="会话流量">
    <header>
      <span>{{ snapshot ? clock(elapsed) : '等待采样' }}</span>
      <div><button v-for="(label,i) in ['网速','包速率']" :key="label" :aria-pressed="packets === !!i" @click="packets = !!i">{{ label }}</button></div>
    </header>
    <div class="rates"><b>↓ {{ rate(current?.down) }}</b><b>↑ {{ rate(current?.up) }}</b></div>
    <svg viewBox="0 0 600 100" preserveAspectRatio="none" role="img" aria-label="最近五分钟收发趋势"
      @pointermove="inspect" @pointerdown="inspect" @pointerleave="hover = undefined" @pointercancel="hover = undefined">
      <path d="M0 6H600 M0 51H600 M0 96H600" stroke="#ffffff35" />
      <path :d="download" stroke="#68f3de" /><path :d="upload" stroke="#ffcd89" />
      <path v-if="hover != null" :d="'M'+hover+' 0v100'" stroke="white" />
    </svg>
    <footer><span>−5 分钟</span><span>{{ hover != null ? current ? clock(current.ms) : '无采样' : offline ? '连接中断' : '现在' }}</span></footer>
    <footer><span>累计下载 {{ snapshot?.history.length ? bytes(snapshot.totals.down) : '—' }}</span>
      <span>累计上传 {{ snapshot?.history.length ? bytes(snapshot.totals.up) : '—' }}</span></footer>
  </section>
</template>

<style scoped>
.monitor { width:52%; margin-left:auto; font-size:13px; font-variant-numeric:tabular-nums; }
header,footer,.rates { display:flex; align-items:center; justify-content:space-between; flex-wrap:wrap; gap:5px; }
header div { background:#16183866; border-radius:8px; padding:3px; }
button { border:none; border-radius:6px; padding:4px 10px; background:none; color:#deddfb; }
button[aria-pressed=true] { background:#ffffff30; color:white; }
.rates { margin:12px 0 6px; font-size:16px; color:#68f3de; }
b + b { color:#ffcd89; }
svg { width:100%; height:94px; touch-action:pan-y; cursor:crosshair; }
path { fill:none; vector-effect:non-scaling-stroke; }
path:nth-child(2),path:nth-child(3) { stroke-width:2; }
footer { color:#e3e5ff; }
svg + footer { font-size:11px; color:#c7c7ef; margin-bottom:10px; }
</style>
