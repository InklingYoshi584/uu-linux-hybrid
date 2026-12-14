<script setup lang="ts">
import { onUnmounted, ref } from 'vue'
import { NButton, NInput, NModal } from 'naive-ui'
import { api, ApiError, message } from './api'
import { refresh, service } from './state'

const emit = defineEmits<{ close: [] }>()
const method = ref(service.value?.account_enabled ? 'sms' : 'qr')
const phone = ref('')
const code = ref('')
const attempt = ref('')
const pending = ref('')
const status = ref('')
const seconds = ref(0)
const qrImage = ref('')
let qrCancelled: AbortController | undefined
let cooldown: number | undefined
let expires = 0
function setMethod(value: string) {
  qrCancelled?.abort()
  if (qrImage.value) URL.revokeObjectURL(qrImage.value)
  qrImage.value = ''
  status.value = ''
  method.value = value
}
function tick() {
  seconds.value = Math.max(0, Math.ceil((expires - Date.now()) / 1000))
  clearTimeout(cooldown)
  if (seconds.value) cooldown = window.setTimeout(tick, 1000)
}
function changePhone(value: string) {
  phone.value = value
  attempt.value = ''
  code.value = ''
}
async function send() {
  if (pending.value || seconds.value) return
  if (!/^1\d{10}$/.test(phone.value.trim())) { status.value = '请输入 11 位中国大陆手机号。'; return }
  pending.value = 'send'
  status.value = ''
  try {
    const result = await api<{ result: number; attempt?: string }>('sms/send', { phone: phone.value.trim() })
    expires = Date.now() + 60_000
    tick()
    attempt.value = result.result === 200 ? result.attempt || '' : ''
    status.value = attempt.value ? '已发送验证码，请查看手机短信。' : `网易发码结果 ${result.result}。`
  } catch (error) { status.value = message(error) }
  finally { pending.value = '' }
}
async function signIn() {
  if (pending.value || !attempt.value || !/^\d{6}$/.test(code.value.trim())) return
  pending.value = 'login'
  status.value = ''
  try {
    const result = await api<{ authenticated: boolean; result: number }>('sms/verify', { code: code.value.trim(), attempt: attempt.value })
    if (result.authenticated) {
      await refresh()
      emit('close')
    } else status.value = `网易未接受验证码（${result.result}）。`
  } catch (error) {
    if (error instanceof ApiError && [410, 502].includes(error.status)) attempt.value = ''
    status.value = message(error)
  } finally {
    code.value = ''
    pending.value = ''
  }
}
async function qr() {
  if (pending.value) return
  const controller = new AbortController()
  qrCancelled = controller
  pending.value = 'qr'
  status.value = ''
  try {
    const result = await api<{ attempt: string; image: string }>('qr/start', {}, { signal: controller.signal })
    qrImage.value = URL.createObjectURL(new Blob([Uint8Array.from(atob(result.image), char => char.charCodeAt(0))]))
    status.value = '等待微信扫码…'
    while (!controller.signal.aborted) {
      await new Promise(resolve => setTimeout(resolve, 3000))
      if (controller.signal.aborted) break
      const { state } = await api<{ state: string }>('qr/status', { attempt: result.attempt }, { signal: controller.signal })
      if (state === 'waiting') continue
      if (state === 'scanned') { status.value = '已扫码，请在微信上确认。'; continue }
      status.value = state === 'confirmed' ? '网易已收到扫码确认。请使用手机验证码建立本地会话。' : '登录码已失效。'
      break
    }
  } catch (error) {
    if (!controller.signal.aborted) status.value = message(error)
  } finally {
    if (qrImage.value) URL.revokeObjectURL(qrImage.value)
    qrImage.value = ''
    pending.value = ''
  }
}
onUnmounted(() => { clearTimeout(cooldown); qrCancelled?.abort(); if (qrImage.value) URL.revokeObjectURL(qrImage.value) })
</script>

<template>
  <NModal :show="true" preset="card" title="登录网易账号" class="login-card" @update:show="!$event && emit('close')">
    <div class="segment login-tabs" aria-label="登录方式">
      <button type="button" :aria-pressed="method === 'sms'" :disabled="!service?.account_enabled || (pending !== '' && pending !== 'qr')" @click="setMethod('sms')">手机验证码</button>
      <button type="button" :aria-pressed="method === 'qr'" :disabled="pending !== '' && pending !== 'qr'" @click="setMethod('qr')">微信扫码</button>
    </div>
    <form v-if="method === 'sms'" class="form-stack" @submit.prevent="signIn">
      <label for="login-phone">手机号</label>
      <NInput :value="phone" :input-props="{ id:'login-phone', autocomplete:'tel-national', inputmode:'tel' }" :maxlength="11" :disabled="Boolean(pending)" placeholder="11 位中国大陆手机号" @update:value="changePhone" />
      <label for="login-code">验证码</label>
      <div class="code-row">
        <NInput v-model:value="code" :input-props="{ id:'login-code', autocomplete:'one-time-code', inputmode:'numeric' }" :maxlength="6" :disabled="!attempt || Boolean(pending)" placeholder="6 位验证码" />
        <NButton :loading="pending === 'send'" :disabled="Boolean(pending) || seconds > 0" @click="send">{{ seconds ? seconds + ' 秒后重试' : '获取验证码' }}</NButton>
      </div>
      <NButton type="primary" attr-type="submit" :loading="pending === 'login'" :disabled="!attempt || !/^\d{6}$/.test(code)">登录</NButton>
    </form>
    <div v-else class="form-stack qr-panel">
      <NButton :loading="pending === 'qr'" :disabled="Boolean(pending)" @click="qr">获取登录码</NButton>
      <img v-if="qrImage" :src="qrImage" alt="网易 UU 微信登录码" width="180" height="180" />
      <p v-if="!status" class="muted">{{ service?.account_enabled ? '扫码可验证网易授权，建立本地会话请使用手机验证码。' : '此服务未开放手机号登录。' }}</p>
    </div>
    <p v-if="status" class="action-status" role="status">{{ status }}</p>
  </NModal>
</template>
