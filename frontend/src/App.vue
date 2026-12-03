<script setup lang="ts">
import { ZButton, ZCheckbox, ZConfigProvider, ZDialog, ZFormItem, ZInput, ZRadio, ZTextarea } from '@codex-proxy/ui'
import { zhHans } from '@codex-proxy/ui/locale'
import { ArrowUpRight, CircleCheck, Plus, RefreshCw } from '@lucide/vue'
import { useAccounts } from './useAccounts'
import { computed, ref, watch } from 'vue'
import ProbeDialog from './ProbeDialog.vue'
import type { Account } from './api'
import { accountLabel } from './api'
import type { Transport } from './api'

defineProps<{ preview: boolean }>()
const accounts = useAccounts()
const {
  snapshot, transportDraft, saveTransport, loading, busy, reloadRequired, reopening, error, notice,
  dialog, modelsDialog, hostDialog, selectedGroups, selectedAccounts, effectiveAccounts, byGroup,
  toggleGroup, toggleAccount, clearSelection, saveSelection, selected, adding, mode, label, modelsText,
  draftModels, toggleModel, prompt, stage, expired, fileName, fileContent, dialogError, refresh, open,
  resume, poll, login, readFile, importFile, openAuthorization, copyCode, logout, editModels, saveModels,
} = accounts
const transportLabels: Record<Transport, string> = { websocket: 'WebSocket', http_sse: 'HTTP / SSE' }
const transports: Transport[] = ['websocket', 'http_sse']
const probeAccount = ref<Account | null>(null)
const logoutAccount = ref<Account | null>(null)
const hostSearch = ref('')
const groupNames = computed(() => new Map(snapshot.value.hostGroups.map(group => [group.id, group.name])))
const hostMatches = computed(() => {
  const query = hostSearch.value.trim().toLocaleLowerCase()
  return snapshot.value.hostAccounts.filter(account => !query || [
    accountLabel(account), account.email, account.id, ...account.groupIds.map(id => groupNames.value.get(id)),
  ].some(value => value?.toLocaleLowerCase().includes(query)))
})
const effectiveIds = computed(() => new Set(effectiveAccounts.value.map(account => account.id)))
const connectedHostIds = computed(() => new Set(snapshot.value.accounts.filter(account => account.credentialSource === 'host').map(account => account.id)))
const additions = computed(() => effectiveAccounts.value.filter(account => !connectedHostIds.value.has(account.id)))
const removals = computed(() => snapshot.value.accounts.filter(account => connectedHostIds.value.has(account.id) && !effectiveIds.value.has(account.id)))
const suggestedModels = computed(() => [...new Set([snapshot.value.defaultModel, 'gpt-6.2-astra', 'gpt-6.2-sol'])])
const customModels = computed(() => draftModels.value.filter(model => !suggestedModels.value.includes(model)))
const transportChanged = computed(() => transportDraft.value !== snapshot.value.transport)
watch(hostDialog, open => { if (open) hostSearch.value = '' })
function statusLabel(account: Account) {
  if (account.credentialSource === 'host') return account.auth.valid ? '宿主登录可用' : '宿主账号不可用'
  return account.auth.valid ? '已授权' : account.auth.configured ? '需要重新授权' : '未登录'
}
function authorizationDetail(account: Account) {
  const expiry = account.auth.expiresAt
  if (account.credentialSource === 'host' || !account.auth.valid || !expiry) return account.auth.message
  return `有效期至 ${new Date(expiry * 1000).toLocaleString('zh-CN')}`
}
async function confirmLogout() {
  if (logoutAccount.value) await logout(logoutAccount.value)
  logoutAccount.value = null
}
</script>

<template>
  <ZConfigProvider :locale="zhHans">
    <main class="bps-settings" :class="{ 'bps-preview': preview }" :aria-busy="loading">
      <div v-if="preview" class="rounded-z bg-z-warning-container px-3 py-2 text-z-sm text-z-warning-on-container" role="note">模拟预览，不会登录真实账号或修改宿主</div>
      <div v-if="reloadRequired" role="status" class="rounded-z bg-z-success-container px-4 py-3 text-z-sm text-z-success-on-container">
        {{ reopening ? '设置已保存，正在重新打开管理页。' : '设置已保存。自动刷新未完成，请使用宿主页面右上角的刷新按钮。' }}
      </div>
      <div v-if="error && !hostDialog" role="alert" class="rounded-z bg-z-error-container px-4 py-3 text-z-sm text-z-error-on-container">{{ error }}</div>
      <div v-if="notice" role="status" class="flex items-center gap-2 text-z-sm text-z-success-text"><CircleCheck class="size-4 shrink-0" />{{ notice }}</div>
      <fieldset :disabled="reloadRequired" class="bps-workspace" aria-label="账号管理操作">
        <section class="bps-panel" aria-labelledby="bps-accounts-heading">
          <header class="bps-panel-header">
            <div>
              <h2 id="bps-accounts-heading">已接入账号 <span v-if="!loading" class="bps-count">{{ snapshot.accounts.length }}</span></h2>
              <p>只有下方列出的模型会通过 BPS 请求</p>
            </div>
            <div class="bps-actions">
              <ZButton variant="text" :loading="loading" :disabled="busy" aria-label="刷新账号状态" @click="refresh"><template #icon><RefreshCw class="size-4" /></template></ZButton>
              <ZButton type="primary" :disabled="busy || loading" @click="hostDialog = true"><template #icon><Plus class="size-4" /></template>选择分组和账号</ZButton>
            </div>
          </header>
          <div v-if="snapshot.onboarding" class="bps-onboarding">
            <div><strong>{{ snapshot.onboarding.label || '独立 BPS 账号' }}</strong><p>授权接入尚未完成</p></div>
            <ZButton :disabled="busy" @click="resume">继续接入</ZButton>
          </div>
          <div v-if="snapshot.accounts.length" class="bps-account-table">
            <div class="bps-account-grid bps-account-labels" aria-hidden="true"><span>账号 / 登录状态</span><span>已配置模型</span><span>操作</span></div>
            <ul class="bps-account-list">
              <li v-for="account in snapshot.accounts" :key="account.id" class="bps-account-grid bps-account-row">
                <div class="min-w-0">
                  <h3>{{ accountLabel(account) }}</h3>
                  <span class="bps-status" :data-tone="account.auth.valid ? 'ready' : 'attention'" :title="authorizationDetail(account)">{{ statusLabel(account) }}</span>
                </div>
                <ul class="bps-model-list" aria-label="已配置模型"><li v-for="model in account.models" :key="model">{{ model }}</li></ul>
                <div class="bps-row-actions">
                  <ZButton size="small" variant="text" :disabled="busy || loading" @click="editModels(account)">模型设置</ZButton>
                  <ZButton size="small" variant="text" :disabled="busy || loading || reloadRequired || !account.auth.valid" @click="probeAccount = account">测试</ZButton>
                  <details v-if="account.credentialSource !== 'host'" class="bps-account-options">
                    <summary>授权选项</summary>
                    <p class="bps-muted my-1 wrap-anywhere">{{ authorizationDetail(account) }}</p>
                    <div class="bps-actions">
                      <ZButton size="small" variant="text" :disabled="busy" @click="open(account)">{{ account.auth.valid ? '重新授权' : '登录' }}</ZButton>
                      <ZButton size="small" variant="text" :disabled="busy" @click="open(account, 'import')">导入 OAuth</ZButton>
                      <ZButton v-if="account.auth.configured" size="small" variant="text" :disabled="busy" @click="logoutAccount = account">退出登录</ZButton>
                    </div>
                  </details>
                </div>
              </li>
            </ul>
          </div>
          <div v-else-if="!loading && !error" class="bps-empty">
            <h3>还没有接入 BPS 账号</h3>
            <p>从宿主已登录的 OpenAI 账号中选择，或添加独立 BPS 授权</p>
          </div>
          <footer class="bps-panel-footer">
            <ZButton size="small" variant="text" :disabled="busy || loading || !!snapshot.onboarding || snapshot.accounts.length >= 256" @click="open()">独立 BPS 授权</ZButton>
          </footer>
        </section>

        <section class="bps-panel bps-transport" aria-labelledby="transport-heading">
          <header class="bps-panel-header">
            <div><h2 id="transport-heading">BPS 上游传输</h2><p>适用于此实例的全部账号</p></div>
          </header>
          <div class="bps-transport-body">
            <p class="bps-current"><span class="bps-route-dot"></span>当前使用 <strong>{{ transportLabels[snapshot.transport] }}</strong></p>
            <div role="radiogroup" aria-labelledby="transport-heading" class="bps-transport-options">
              <div v-for="transport in transports" :key="transport" class="bps-transport-option" :data-selected="transportDraft === transport">
                <ZRadio :model-value="transportDraft" :value="transport" name="bps-transport" :label="transportLabels[transport]" :disabled="busy || loading || reloadRequired" @update:model-value="transportDraft = transport" />
              </div>
            </div>
            <div class="bps-transport-footer">
              <ZButton v-if="transportChanged" size="small" variant="text" :disabled="busy || reloadRequired" @click="transportDraft = snapshot.transport">取消更改</ZButton>
              <ZButton size="small" :type="transportChanged ? 'primary' : 'default'" :disabled="busy || loading || reloadRequired || !transportChanged" @click="saveTransport">保存传输</ZButton>
            </div>
          </div>
        </section>
      </fieldset>
      <ProbeDialog v-if="probeAccount" :account="probeAccount" @close="probeAccount = null" />
      <ZDialog :model-value="!!logoutAccount" title="退出独立 BPS 登录" :width="440" @update:model-value="open => { if (!open) logoutAccount = null }">
        <p v-if="logoutAccount" class="m-0 wrap-anywhere">退出 {{ accountLabel(logoutAccount) }} 的独立 BPS 登录。重新授权后可继续使用已配置的模型。</p>
        <template #footer><ZButton :disabled="busy" @click="logoutAccount = null">取消</ZButton><ZButton type="primary" :loading="busy" @click="confirmLogout">确认退出</ZButton></template>
      </ZDialog>

      <ZDialog v-model="hostDialog" title="选择分组和账号" description="可按分组批量接入，也可单独勾选账号。同一账号只接入一次。" :width="800" :close-on-click-modal="!busy">
        <div class="flex flex-col gap-4">
          <div v-if="error" role="alert" class="rounded-z bg-z-error-container px-3 py-2 text-z-sm text-z-error-on-container">{{ error }}</div>
          <div class="bps-picker-grid">
            <section class="bps-picker-section">
              <h3>账号分组</h3>
              <div v-if="snapshot.hostGroups.length" class="bps-picker-list">
                <div v-for="group in snapshot.hostGroups" :key="group.id" class="bps-picker-row">
                  <ZCheckbox :model-value="selectedGroups.includes(group.id)" :label="`${group.name}${group.enabled ? '' : '（已停用）'}`" :disabled="busy || (!group.enabled && !selectedGroups.includes(group.id))" @update:model-value="toggleGroup(group.id, $event)" />
                  <span>{{ snapshot.hostAccounts.filter(account => account.enabled && account.groupIds.includes(group.id)).length }} 个账号</span>
                </div>
              </div>
              <p v-else class="bps-muted">宿主暂无分组</p>
            </section>
            <section class="bps-picker-section">
              <h3>单独添加账号</h3>
              <ZInput v-model="hostSearch" aria-label="搜索宿主账号" placeholder="搜索账号、邮箱或分组" :disabled="busy" />
              <div v-if="hostMatches.length" class="bps-picker-list">
                <div v-for="account in hostMatches" :key="account.id" class="bps-picker-row">
                  <ZCheckbox class="min-w-0" :model-value="selectedAccounts.includes(account.id)" :label="accountLabel(account)" :disabled="busy || (!account.enabled && !selectedAccounts.includes(account.id))" @update:model-value="toggleAccount(account.id, $event)" />
                  <span v-if="!account.enabled">宿主已停用</span>
                  <span v-else-if="byGroup(account)" :title="'单独勾选后，即使取消分组也会保留'">已由分组接入</span>
                  <span v-else-if="!account.groupIds.length">无分组</span>
                </div>
              </div>
              <p v-else class="bps-muted">{{ hostSearch.trim() ? '没有匹配的账号' : '宿主暂无 OpenAI OAuth 账号' }}</p>
            </section>
          </div>
          <section class="bps-impact">
            <div class="bps-impact-heading">
              <strong aria-live="polite">最终生效 {{ effectiveAccounts.length }} 个账号</strong>
              <ZButton size="small" variant="text" :disabled="busy || (!selectedGroups.length && !selectedAccounts.length)" @click="clearSelection">清空选择</ZButton>
            </div>
            <dl v-if="additions.length || removals.length" class="bps-change-list">
              <div v-if="additions.length"><dt>新增 {{ additions.length }}</dt><dd>{{ additions.map(accountLabel).join('、') }}</dd></div>
              <div v-if="removals.length"><dt>移除 {{ removals.length }}</dt><dd>{{ removals.map(accountLabel).join('、') }}</dd></div>
            </dl>
            <p v-else class="bps-muted">接入名单无变化</p>
            <p v-if="removals.length" class="bps-muted">移除后恢复原通道，保留宿主登录</p>
          </section>
          <p class="bps-muted m-0">分组成员变化后，重新应用选择可同步接入名单</p>
        </div>
        <template #footer><ZButton :disabled="busy" @click="hostDialog = false">取消</ZButton><ZButton type="primary" :loading="busy" @click="saveSelection">应用选择（{{ effectiveAccounts.length }}）</ZButton></template>
      </ZDialog>

      <ZDialog v-model="dialog" :title="adding ? '添加 BPS 账号' : `授权 ${selected?.label ?? 'BPS 账号'}`" :width="520" :close-on-click-modal="!busy">
        <div class="flex flex-col gap-4">
          <div v-if="dialogError" role="alert" class="rounded-z bg-z-error-container px-3 py-2 text-z-sm text-z-error-on-container">{{ dialogError }}</div>
          <template v-if="!prompt && !stage">
            <div class="flex gap-2"><ZButton size="small" :type="mode === 'login' ? 'primary' : 'default'" :aria-pressed="mode === 'login'" :disabled="busy" @click="mode = 'login'">浏览器授权</ZButton><ZButton size="small" :type="mode === 'import' ? 'primary' : 'default'" :aria-pressed="mode === 'import'" :disabled="busy" @click="mode = 'import'">导入文件</ZButton></div>
            <ZFormItem v-if="adding" label="账号名称（可选）"><ZInput v-model="label" placeholder="例如：个人账号" :disabled="busy" aria-label="账号名称" /></ZFormItem>
            <p v-if="mode === 'login'" class="m-0 text-z-sm text-z-text-secondary">获取设备码后，在浏览器完成授权，插件会自动检查结果并接入账号</p>
            <div v-else class="flex flex-col gap-2"><label class="text-z-sm font-emphasis" for="oauth-file">选择独立 BPS OAuth 文件</label><input id="oauth-file" type="file" accept=".json,application/json" :disabled="busy" @change="readFile"><span class="text-z-sm text-z-text-secondary">{{ fileName || '仅接收不超过 48 KiB 的 JSON 文件，不读取 Codex 登录文件' }}</span></div>
            <details v-if="adding" class="bps-advanced"><summary>模型选项</summary><div class="pt-3"><ZFormItem label="模型 ID，每行一个"><ZTextarea v-model="modelsText" :rows="3" :disabled="busy" aria-label="模型 ID" /></ZFormItem></div></details>
          </template>
          <template v-else-if="prompt">
            <p class="m-0 text-z-sm text-z-text-secondary">在授权页面输入下面的设备码，完成后将自动接入</p>
            <ZInput id="device-code" :model-value="prompt.userCode" readonly aria-label="设备码" class="font-mono text-z-xl" />
            <div class="flex flex-wrap gap-2"><ZButton type="primary" :disabled="expired" @click="openAuthorization"><template #icon><ArrowUpRight class="size-4" /></template>打开授权页面</ZButton><ZButton @click="copyCode">复制设备码</ZButton></div>
            <details class="text-z-sm text-z-text-secondary"><summary class="cursor-pointer">手动打开授权地址</summary><p class="wrap-anywhere select-all">{{ prompt.authorizationUrl }}</p></details>
            <div class="rounded-z bg-z-fill-quaternary px-3 py-2 text-z-sm text-z-text-secondary" role="status">{{ expired ? '设备码已过期，请关闭后重新发起授权' : '等待浏览器授权，正在自动检查' }}</div>
          </template>
          <p v-else class="m-0 text-z-sm text-z-text-secondary">授权已保存，正在完成宿主账号接入，可以点击下方按钮继续</p>
        </div>
        <template #footer>
          <ZButton :disabled="busy" @click="dialog = false">{{ prompt || stage ? '稍后继续' : '取消' }}</ZButton>
          <ZButton v-if="!prompt && !stage" type="primary" :loading="busy" :disabled="(mode === 'import' && !fileContent) || (adding && (!draftModels.length || draftModels.length > 16))" @click="mode === 'login' ? login() : importFile()">{{ mode === 'login' ? '获取设备码' : '导入并接入' }}</ZButton>
          <ZButton v-else type="primary" :loading="busy" :disabled="expired" @click="poll">{{ prompt ? '我已完成授权' : '继续完成接入' }}</ZButton>
        </template>
      </ZDialog>
      <ZDialog v-model="modelsDialog" title="模型设置" :description="selected ? accountLabel(selected) : undefined" :width="540" :close-on-click-modal="!busy">
        <div class="flex flex-col gap-4">
        <div v-if="dialogError" role="alert" class="mb-3 text-z-error-text">{{ dialogError }}</div>
        <div class="bps-picker-section">
          <h3>常用模型 <span class="bps-muted">{{ draftModels.length }} / 16</span></h3>
          <div class="bps-picker-list">
            <div v-for="model in suggestedModels" :key="model" class="bps-picker-row">
              <ZCheckbox :model-value="draftModels.includes(model)" :label="model" :disabled="busy || (!draftModels.includes(model) && draftModels.length >= 16)" @update:model-value="toggleModel(model)" />
              <span v-if="model === 'gpt-6.2-astra' || model === 'gpt-6.2-sol'">支持 max</span>
            </div>
          </div>
        </div>
        <div v-if="customModels.length" class="bps-picker-section">
          <h3>自定义模型</h3>
          <div class="bps-picker-list">
            <div v-for="model in customModels" :key="model" class="bps-picker-row"><code>{{ model }}</code><ZButton size="small" variant="text" :disabled="busy" :aria-label="`移除 ${model}`" @click="toggleModel(model)">移除</ZButton></div>
          </div>
        </div>
        <details class="bps-advanced">
          <summary>批量编辑模型 ID</summary>
          <div class="pt-3"><ZFormItem label="模型 ID，每行一个"><ZTextarea v-model="modelsText" :rows="4" :disabled="busy" aria-label="模型 ID，每行一个" /></ZFormItem></div>
        </details>
        <p v-if="!draftModels.length || draftModels.length > 16" class="m-0 text-z-sm text-z-warning-text">请选择 1–16 个模型</p>
        </div>
        <template #footer><ZButton :disabled="busy" @click="modelsDialog = false">取消</ZButton><ZButton type="primary" :loading="busy" :disabled="!draftModels.length || draftModels.length > 16" @click="saveModels">保存</ZButton></template>
      </ZDialog>
    </main>
  </ZConfigProvider>
</template>
