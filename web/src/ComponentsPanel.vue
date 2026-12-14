<script setup lang="ts">
import { computed } from 'vue'
import { NButton, NPopconfirm } from 'naive-ui'
import { ArrowRight, CircleHelp, Download, Layers3 } from 'lucide-vue-next'
import type { ComponentState } from './api'
import { componentBusy, componentNotice, installed, service, updateComponents } from './state'

const props = defineProps<{ status: ComponentState }>()
const stepCount = 4
const step = computed(() => props.status.update_step ?? 1)
const stepLabel = computed(() => props.status.update_stage || '检查官方版本')
const disabled = computed(() => componentBusy.value || !props.status.managed || service.value?.stopping)
</script>

<template>
  <div class="page-heading">
    <h1>{{ installed ? '客户端组件' : '准备客户端' }}</h1>
    <p>{{ installed ? '管理网易官方网络组件和本地游戏目录。' : '下载并校验官方组件后，即可浏览游戏并登录网易账号。' }}</p>
  </div>
  <section class="panel install-panel">
    <span class="feature-icon"><Layers3 :size="28" /></span>
    <div class="grow">
      <h2>{{ installed ? '官方组件' : '安装官方组件' }}</h2>
      <p class="muted">{{ status.error || (installed ? `当前构建 ${status.build}` : '尚未安装可用的组件') }}</p>
      <p v-if="!status.managed" class="muted">当前服务以只读方式管理组件。</p>
    </div>
    <div class="component-actions">
      <NButton type="primary" :disabled="disabled" @click="updateComponents()">
        <template #icon><Download :size="17" /></template>下载 / 更新客户端
      </NButton>
      <NPopconfirm v-if="status.managed && (installed || status.error)"
        positive-text="重新下载" negative-text="取消" @positive-click="updateComponents('repair')">
        <template #trigger><NButton :disabled="disabled">重新下载并修复</NButton></template>
        会重新下载官方安装包，校验通过后才替换组件。登录状态会保留，正在加速的会话会继续使用原组件。
      </NPopconfirm>
    </div>
    <div v-if="componentBusy" class="component-progress" role="status">
      <div class="progress-heading"><strong>{{ step }}/{{ stepCount }}</strong> {{ stepLabel }}</div>
      <div class="progress-segments component-segments" aria-hidden="true">
        <span v-for="index in stepCount" :key="index" :class="{ filled: index <= step }"></span>
      </div>
    </div>
    <p v-else-if="componentNotice" class="action-status component-progress" role="status">{{ componentNotice }}</p>
  </section>
  <a class="standalone-link" href="#debug"><CircleHelp :size="17" /> 查看环境诊断 <ArrowRight :size="15" /></a>
</template>
