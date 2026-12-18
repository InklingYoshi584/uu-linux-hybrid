<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { NButton, NPagination, NSelect } from 'naive-ui'
import { ChevronDown, RefreshCw } from 'lucide-vue-next'
import { duration, formatRecord, labels, time, type OperationRecord } from './diagnostics'

const props = defineProps<{ operations: OperationRecord[] }>()
const emit = defineEmits<{ refresh: []; copy: [text: string] }>()
const page = ref(1)
const size = 20
const category = ref('')
const outcome = ref('')
const opened = ref<number>()
const categories = computed(() => [{ value: '', label: '全部类型' },
  ...[...new Set(props.operations.map(row => row.category))].map(value => ({ value, label: value }))])
const outcomes = [{ value: '', label: '全部结果' },
  ...['failed','passed','running','skipped'].map(value => ({ value, label: labels[value] }))]
const records = computed(() => props.operations.filter(row =>
  (!category.value || row.category === category.value) && (!outcome.value || row.outcome === outcome.value)))
const pages = computed(() => Math.max(1, Math.ceil(records.value.length / size)))
const visible = computed(() => records.value.slice((page.value - 1) * size, page.value * size))
watch([category, outcome], () => { page.value = 1 })
watch(pages, max => { page.value = Math.min(page.value, max) })
watch([category, outcome, page], () => { opened.value = undefined })
function copy(rows: OperationRecord[]) {
  emit('copy', rows.map(formatRecord).join('\n\n'))
}
</script>

<template>
  <section class="panel events-panel">
    <header class="list-heading"><h2>操作日志</h2>
      <NButton text aria-label="刷新日志" @click="emit('refresh')"><RefreshCw :size="16" /></NButton>
    </header>
    <div class="filter-bar event-filters">
      <NSelect v-model:value="category" :options="categories" aria-label="操作类型" />
      <NSelect v-model:value="outcome" :options="outcomes" aria-label="操作结果" />
      <NButton size="small" :disabled="!records.length" @click="copy(records)">复制日志（{{ records.length }}）</NButton>
    </div>
    <article v-for="row in visible" :key="row.id" class="event">
      <button class="diag-row" :aria-expanded="opened === row.id" @click="opened = opened === row.id ? undefined : row.id">
        <time>{{ time.format(row.timestamp) }}</time><span class="muted">{{ row.category }}</span>
        <strong>{{ row.name }}</strong><span class="pill" :class="row.outcome">{{ labels[row.outcome] }}</span>
        <span class="elapsed">{{ duration(row.elapsed_ms) }}</span><ChevronDown :size="15" />
      </button>
      <div v-if="opened === row.id" class="diag-body">
        <p v-if="row.summary">{{ row.summary }}</p>
        <ul class="steps"><li v-for="(step,index) in row.steps" :key="index">
          <span class="muted">+{{ duration(step.elapsed_ms) }}</span> · {{ step.name }}
          <span :class="step.outcome">{{ labels[step.outcome] }}</span>
          <span v-if="step.count && step.count > 1"> ×{{ step.count }}</span>
          <small>{{ step.detail }}</small>
        </li></ul>
        <NButton size="small" @click="copy([row])">复制此条</NButton>
      </div>
    </article>
    <p v-if="!records.length" class="empty">没有匹配的操作记录。</p>
    <div v-if="pages > 1" class="pagination">
      <NPagination v-model:page="page" :page-count="pages" :page-slot="5" />
    </div>
  </section>
</template>

<style scoped>
.diag-row { grid-template-columns: 155px 70px 1fr auto 76px 16px; }
time { color: var(--muted); font-variant-numeric: tabular-nums; }
.event-filters .n-select { width: 140px; }
@media(max-width: 760px) {
  .diag-row { grid-template-columns: 1fr auto auto 16px; }
  time { grid-column: 1 / 3; font-size: 12px; }
  strong { grid-row: 2; }
  .pill,.elapsed,svg { grid-row: 2; }
  .event-filters .n-select { width: 46%; }
}
</style>
