<script setup lang="ts">
import { computed } from 'vue'
import { NButton, NPopconfirm } from 'naive-ui'
import { ArrowRight, CircleHelp, Download, Layers3 } from 'lucide-vue-next'
import EngineCompatibility from './EngineCompatibility.vue'
import ComponentValidationProgress from './ComponentValidationProgress.vue'
import LocalCopies from './LocalCopies.vue'
import type { ComponentState } from './api'
import { canUpdateComponents, componentPhase, componentBusy, componentNotice, componentTaskLabel, installed, updateComponents } from './state'

const props = defineProps<{ status?: ComponentState }>()
const stepCount = 4
const step = computed(() => props.status?.update_step ?? 1)
const showUpdateProgress = computed(() => props.status?.update_step != null)
const initializing = computed(() => props.status?.task === 'initializing')
const description = computed(() => {
  if (initializing.value) return '正在检查已启用组件的文件和引擎。'
  if (installed.value) return '管理网易官方网络组件和本地游戏目录。'
  return '下载并校验官方组件后，即可浏览游戏。'
})
</script>

<template>
  <div class="page-heading">
    <h1>{{ installed || initializing ? '客户端组件' : componentPhase === 'broken' ? '修复客户端' : '准备客户端' }}</h1>
    <p>{{ description }}</p>
  </div>
  <section class="panel install-panel">
    <span class="feature-icon"><Layers3 :size="28" /></span>
    <div class="grow">
      <h2>{{ installed || initializing ? '官方组件' : '安装官方组件' }}</h2>
      <p class="muted">{{ status?.error || (status?.build ? `当前构建 ${status.build}` : initializing ? '正在恢复已启用组件' : status ? '尚未安装可用的组件' : '正在读取组件状态…') }}</p>
      <p v-if="status && !status.managed" class="muted">当前服务以只读方式管理组件。</p>
    </div>
    <div class="component-actions">
      <NButton type="primary" :disabled="!canUpdateComponents" @click="updateComponents()">
        <template #icon><Download :size="17" /></template>下载 / 更新客户端
      </NButton>
      <NPopconfirm v-if="status?.managed && (installed || status?.error)"
        positive-text="重新下载" negative-text="取消" @positive-click="updateComponents('repair')">
        <template #trigger><NButton :disabled="!canUpdateComponents">重新下载并修复</NButton></template>
        会重新下载官方安装包，校验通过后才替换组件。登录状态会保留，正在加速的会话会继续使用原组件。
      </NPopconfirm>
    </div>
    <div v-if="componentBusy" class="component-progress">
      <div v-if="showUpdateProgress || !status?.validation_step" class="progress-heading" role="status">
        <strong v-if="showUpdateProgress">{{ step }}/{{ stepCount }}</strong> {{ componentTaskLabel }}
      </div>
      <div v-if="showUpdateProgress" class="progress-segments component-segments" aria-hidden="true">
        <span v-for="index in stepCount" :key="index" :class="{ filled: index <= step }"></span>
      </div>
      <ComponentValidationProgress />
    </div>
    <p v-else-if="componentNotice" class="action-status component-progress" role="status">{{ componentNotice }}</p>
  </section>
  <EngineCompatibility />
  <LocalCopies v-if="status" :status="status" />
  <a class="standalone-link" href="#debug"><CircleHelp :size="17" /> 查看环境诊断 <ArrowRight :size="15" /></a>
</template>
