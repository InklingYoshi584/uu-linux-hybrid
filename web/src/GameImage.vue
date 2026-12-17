<script setup lang="ts">
import { onMounted, onUnmounted, ref } from 'vue'
import { Gamepad2 } from 'lucide-vue-next'

const props = defineProps<{ id: string; kind: 'logo' | 'card' }>()
const container = ref<HTMLElement>()
const src = ref('')
const abort = new AbortController()
let observer: IntersectionObserver | undefined
function release() {
  if (src.value) URL.revokeObjectURL(src.value)
  src.value = ''
}
async function load() {
  observer?.disconnect()
  try {
    const response = await fetch(`/api/catalog/${encodeURIComponent(props.id)}/image/${props.kind}`, {
      headers: { 'x-uu-linux-hybrid': '1' }, signal: abort.signal,
    })
    if (!response.ok) return
    const blob = await response.blob()
    if (!abort.signal.aborted) src.value = URL.createObjectURL(blob)
  } catch { /* The placeholder keeps the game accessible offline. */ }
}
onMounted(() => {
  observer = new IntersectionObserver(entries => {
    if (entries.some(item => item.isIntersecting)) void load()
  })
  observer.observe(container.value!)
})
onUnmounted(() => {
  observer?.disconnect()
  abort.abort()
  release()
})
</script>

<template>
  <span ref="container" class="art" :class="kind" aria-hidden="true">
    <img v-if="src" :src="src" alt="" @error="release" />
    <Gamepad2 v-else :size="kind === 'card' ? 38 : 22" />
  </span>
</template>

<style scoped>
.art { position: relative; display: grid; flex: none; place-items: center; border-radius: 10px; overflow: hidden; color: var(--accent); background: var(--tint); }
.logo { width: 72px; aspect-ratio: 472 / 312; }
.game-heading .logo { width: 96px; }
.card { width: 100%; aspect-ratio: 436 / 640; background: linear-gradient(145deg, var(--tint), var(--line)); }
img { position: absolute; inset: 0; width: 100%; height: 100%; object-fit: contain; }
.logo img { background: #252c43; }
@media (max-width: 535px) {
  .logo { width: 56px; }
  .game-heading .logo { width: 72px; }
}
</style>
