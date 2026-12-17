<script setup lang="ts">
import { onUnmounted, ref, watch } from 'vue'
import { ArrowRight, X } from 'lucide-vue-next'
import { api, message, type Game } from './api'
import { activity, activityLabel, service } from './state'
import GameImage from './GameImage.vue'

const props = defineProps<{ revision: number }>()
const games = ref<Game[]>()
const error = ref('')
let request: AbortController | undefined
async function load() {
  request?.abort()
  const task = request = new AbortController()
  try {
    const result = await api<Game[]>('recent', undefined, { signal: task.signal })
    if (!task.signal.aborted) { games.value = result; error.value = '' }
  } catch (e) { if (!task.signal.aborted) error.value = message(e) }
}
async function remove(id: string) {
  try {
    await api('recent/' + encodeURIComponent(id), undefined, { method: 'DELETE' })
    await load()
  } catch (e) { error.value = message(e) }
}
watch(() => props.revision, load, { immediate: true })
onUnmounted(() => request?.abort())
</script>

<template>
  <section class="recent" aria-label="最近加速">
    <header class="list-heading">
      <h2>最近加速</h2>
      <a class="standalone-link" href="#games">全部游戏 <ArrowRight :size="16" /></a>
    </header>
    <p v-if="error" role="alert" class="notice error">{{ error }} <button class="text-button" @click="load">重试</button></p>
    <p v-else-if="games && !games.length" class="muted">成功加速后，最近玩过的游戏会出现在这里。</p>
    <ul v-if="games?.length">
      <li v-for="game in games" :key="game.id">
        <a :href="'#game/' + encodeURIComponent(game.id)" :title="game.name">
          <GameImage :id="game.id" kind="card" />
          <span v-if="activity?.gid === game.id" class="live">{{ activityLabel }}</span>
          <strong>{{ game.name }}</strong>
        </a>
        <button v-if="service?.account_enabled" type="button" :aria-label="'从最近加速移除' + game.name" title="从最近加速移除" @click="remove(game.id)"><X :size="16" /></button>
      </li>
    </ul>
  </section>
</template>

<style scoped>
.recent { container-type: inline-size; margin-top: 28px; }
header { margin-bottom: 16px; }
.standalone-link { margin: 0; }
ul { display: grid; grid-template-columns: repeat(2, minmax(0, 1fr)); gap: 20px 14px; padding: 0; margin: 0; list-style: none; }
li { position: relative; min-width: 0; }
li a { display: block; border-radius: 10px; }
strong { display: block; margin-top: 9px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; font-size: 14px; font-weight: 600; }
.live, button:not(.text-button) { position: absolute; background: #0b1228d9; color: white; }
.live { bottom: 38px; left: 7px; padding: 4px 8px; border-radius: 6px; font-size: 12px; background: #08765a; }
li button { top: 6px; right: 6px; border: 0; display: grid; place-items: center; border-radius: 50%; width: 30px; height: 30px; }
@media (hover: hover) and (pointer: fine) {
  li button { opacity: 0; }
  li:hover button, li:focus-within button { opacity: 1; }
  li:hover { color: var(--accent); }
}
@media (prefers-reduced-motion: no-preference) and (hover: hover) {
  li { transition: transform .16s; }
  li:hover { transform: translateY(-3px); }
}
@container (min-width: 480px) { ul { grid-template-columns: repeat(3, minmax(0, 1fr)); } }
@container (min-width: 720px) { ul { grid-template-columns: repeat(4, minmax(0, 210px)); } }
@container (min-width: 1080px) { ul { grid-template-columns: repeat(8, minmax(0, 1fr)); } }
</style>
