<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { ZButton, ZDialog, ZTextarea } from '@codex-proxy/ui'
import { accountLabel, request, type Account } from './api'

const props = defineProps<{ account: Account }>()
const emit = defineEmits<{ close: [] }>()
const model = ref(props.account.models[0] ?? ''), effort = ref(''), input = ref('只回复 OK')
const pending = ref(false), reply = ref(''), error = ref('')
const efforts = computed(() => ['low', 'medium', 'high', 'xhigh', ...(['gpt-6.2-astra', 'gpt-6.2-sol'].includes(model.value) ? ['max'] : [])])
watch(model, () => { if (!efforts.value.includes(effort.value)) effort.value = '' })
watch([model, effort, input], () => { reply.value = ''; error.value = '' })
async function send() {
  if (pending.value || !model.value || !input.value.trim()) return
  pending.value = true; reply.value = ''; error.value = ''
  try {
    const result = await request<{ text: string; truncated: boolean }>('POST', 'api/accounts/test', {
      accountId: props.account.id, model: model.value, input: input.value.trim(), ...(effort.value ? { effort: effort.value } : {}),
    })
    reply.value = result.text + (result.truncated ? '\n（仅显示前 8192 个字符）' : '')
  } catch (cause) { error.value = cause instanceof Error ? cause.message : '测试请求失败' }
  finally { pending.value = false }
}
</script>

<template>
  <ZDialog :model-value="true" :title="`测试 · ${accountLabel(account)}`" description="使用该账号的代理，通过 HTTP/SSE 发一次真实请求。会消耗账号额度，不测试 WebSocket。" :width="520" :close-on-click-modal="!pending" @update:model-value="value => { if (!value && !pending) emit('close') }">
    <div class="flex flex-col gap-4">
      <div class="grid gap-3 sm:grid-cols-2">
        <label class="flex min-w-0 flex-col gap-1 text-z-sm">模型
          <select v-model="model" class="rounded-z bg-z-fill-quaternary p-2 text-z-text" :disabled="pending">
            <option v-for="m in account.models" :key="m" :value="m">{{ m }}</option>
          </select>
        </label>
        <label class="flex flex-col gap-1 text-z-sm">推理强度（可选）
          <select v-model="effort" class="rounded-z bg-z-fill-quaternary p-2 text-z-text" :disabled="pending">
            <option value="">不指定</option><option v-for="e in efforts" :key="e" :value="e">{{ e }}</option>
          </select>
        </label>
      </div>
      <label class="flex flex-col gap-1 text-z-sm">测试消息<ZTextarea v-model="input" aria-label="测试消息" :rows="3" :maxlength="2000" :disabled="pending" /></label>
      <p v-if="pending" role="status" class="m-0 text-z-sm text-z-text-secondary">已发送，等待 BPS 回复…</p>
      <div v-if="error" role="alert" class="wrap-anywhere rounded-z bg-z-error-container px-3 py-2 text-z-error-on-container">{{ error }}</div>
      <div v-if="reply" role="status"><strong class="text-z-sm">模型回复</strong><p class="max-h-60 overflow-y-auto whitespace-pre-wrap wrap-anywhere">{{ reply }}</p></div>
    </div>
    <template #footer>
      <ZButton :disabled="pending" @click="emit('close')">关闭</ZButton>
      <ZButton type="primary" :loading="pending" :disabled="pending || !model || !input.trim()" @click="send">发送测试</ZButton>
    </template>
  </ZDialog>
</template>
