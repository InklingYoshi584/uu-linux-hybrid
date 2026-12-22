<script setup lang="ts">
import { components } from './state'

const labels = {
  1: '检查组件文件',
  2: '检测路由引擎',
  3: '检测进程引擎',
}
</script>

<template>
  <div v-if="components?.validation_step" role="status">
    <div class="progress-heading"><strong>{{ components.validation_step }}/3</strong> {{ labels[components.validation_step] }}</div>
    <div class="progress-segments" aria-hidden="true">
      <span v-for="index in 3" :key="index" :class="{ filled: index <= components.validation_step }"></span>
    </div>
  </div>
</template>
