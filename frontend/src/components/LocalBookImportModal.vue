<template>
  <Teleport to="body">
    <Transition name="fade">
      <div v-if="modelValue" class="modal-overlay" @click.self="closeModal">
        <Transition name="scale" appear>
          <div class="import-modal" role="dialog" aria-label="导入本地书">
            <div class="modal-head">
              <div>
                <h2>导入本地书</h2>
                <p>从 NAS 目录直接导入（自动复制到书架存储），或从当前设备上传 TXT / EPUB</p>
              </div>
              <button class="close-btn" type="button" aria-label="关闭" :disabled="importing || uploading" @click="closeModal">
                <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round">
                  <path d="M18 6L6 18M6 6l12 12" />
                </svg>
              </button>
            </div>

            <div class="tab-bar">
              <button
                type="button"
                class="tab-btn"
                :class="{ active: activeTab === 'nas' }"
                :disabled="importing"
                @click="activeTab = 'nas'"
              >从 NAS 目录选择</button>
              <button
                type="button"
                class="tab-btn"
                :class="{ active: activeTab === 'upload' }"
                :disabled="importing"
                @click="activeTab = 'upload'"
              >从本机上传</button>
            </div>

            <div v-if="activeTab === 'nas'" class="nas-pane">
              <div v-if="roots.length" class="root-chips">
                <span class="chip-label">快捷目录</span>
                <button
                  v-for="root in roots"
                  :key="root"
                  type="button"
                  class="chip"
                  :class="{ active: currentPath === root }"
                  :title="root"
                  :disabled="dirLoading || importing"
                  @click="loadDir(root)"
                >{{ shortRootLabel(root) }}</button>
              </div>

              <div class="path-bar">
                <button class="ghost-btn" type="button" :disabled="!parentPath || dirLoading || importing" @click="goParent">
                  ↑ 上级
                </button>
                <input
                  v-model="pathInput"
                  class="path-input"
                  type="text"
                  placeholder="输入 NAS 目录绝对路径，如 /vol1/1000/电子书"
                  :disabled="importing"
                  @keyup.enter="goInputPath"
                />
                <button class="ghost-btn" type="button" :disabled="dirLoading || importing" @click="goInputPath">前往</button>
                <button class="ghost-btn" type="button" :disabled="dirLoading || importing || !currentPath" @click="loadDir(currentPath)">刷新</button>
              </div>

              <div class="toolbar">
                <label class="check-label">
                  <input type="checkbox" :checked="allFilesSelected" :disabled="fileEntries.length === 0 || importing" @change="toggleSelectAll" />
                  全选当前列表书籍
                </label>
                <input v-model="filterText" class="filter-input" type="search" placeholder="筛选当前目录文件名…" />
                <span class="toolbar-meta">已选 {{ selectedCount }} 本</span>
              </div>

              <div class="dir-list">
                <div v-if="dirLoading" class="state-box">正在读取 NAS 目录…</div>
                <div v-else-if="dirError" class="state-box error-box">
                  <p>{{ dirError }}</p>
                  <button class="ghost-btn" type="button" @click="loadDir(currentPath || pathInput)">重试</button>
                </div>
                <div v-else-if="filteredEntries.length === 0" class="state-box">
                  当前目录下没有子文件夹或 .txt / .epub 文件
                </div>
                <template v-else>
                  <div
                    v-for="entry in filteredEntries"
                    :key="entry.path"
                    class="entry-row"
                    :class="{ 'dir-row': entry.isDir, selected: !entry.isDir && isSelected(entry.path) }"
                    @click="entry.isDir ? enterDir(entry) : toggleSelect(entry)"
                  >
                    <template v-if="entry.isDir">
                      <svg class="entry-icon folder" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linejoin="round">
                        <path d="M3 7a2 2 0 012-2h4l2 2h8a2 2 0 012 2v8a2 2 0 01-2 2H5a2 2 0 01-2-2V7z" />
                      </svg>
                      <span class="entry-name">{{ entry.name }}</span>
                      <span class="entry-action">进入 ›</span>
                    </template>
                    <template v-else>
                      <input
                        type="checkbox"
                        class="entry-check"
                        :checked="isSelected(entry.path)"
                        :disabled="importing"
                        @click.stop
                        @change="toggleSelect(entry)"
                      />
                      <span class="file-badge">{{ entry.name.toLowerCase().endsWith('.epub') ? 'EPUB' : 'TXT' }}</span>
                      <span class="entry-name">{{ entry.name }}</span>
                      <span class="entry-size">{{ formatSize(entry.size) }}</span>
                    </template>
                  </div>
                </template>
              </div>

              <p class="tip-line">
                找不到 NAS 上的文件夹？请在飞牛「应用中心 → Reader Rust → 权限/文件夹访问」授权目录后重启应用（{{ accessiblePaths.length ? `当前已授权 ${accessiblePaths.length} 个目录` : '当前未检测到已授权目录，也可直接浏览 /vol1' }}）。
              </p>
            </div>

            <div v-else class="upload-pane">
              <input ref="uploadInputRef" type="file" accept=".txt,.epub,text/plain,application/epub+zip" multiple hidden @change="handleLocalUpload" />
              <div class="upload-drop" @click="triggerUpload">
                <svg class="upload-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
                  <path d="M21 15v4a2 2 0 01-2 2H5a2 2 0 01-2-2v-4M17 8l-5-5-5 5M12 3v12" />
                </svg>
                <h3>{{ uploading ? `正在上传 ${uploadProgress.done}/${uploadProgress.total}…` : '点击选择本机文件上传' }}</h3>
                <p>文件由当前浏览器所在设备（电脑或手机）上传至书架，支持多选 TXT / EPUB</p>
                <button class="primary-btn" type="button" :disabled="uploading" @click.stop="triggerUpload">
                  {{ uploading ? '上传中…' : '选择文件' }}
                </button>
              </div>

              <div v-if="uploadSummary" class="result-box" :class="{ warn: uploadSummary.failCount > 0 }">
                <strong>本次上传完成：共 {{ uploadSummary.total }} 个，成功 {{ uploadSummary.successCount }} 个，失败 {{ uploadSummary.failCount }} 个</strong>
                <ul v-if="uploadSummary.failed.length" class="fail-list">
                  <li v-for="(f, idx) in uploadSummary.failed" :key="idx">{{ f.name }}：{{ f.error }}</li>
                </ul>
              </div>
            </div>

            <div v-if="resultSummary && activeTab === 'nas'" class="result-box" :class="{ warn: resultSummary.failCount > 0 }">
              <strong>导入完成：共 {{ resultSummary.total }} 个，成功 {{ resultSummary.successCount }} 个，失败 {{ resultSummary.failCount }} 个</strong>
              <ul v-if="resultSummary.failed.length" class="fail-list">
                <li v-for="(f, idx) in resultSummary.failed" :key="idx">{{ f.name }}：{{ f.error }}</li>
              </ul>
            </div>

            <div class="modal-footer">
              <span v-if="importing" class="progress-text">正在从 NAS 导入 {{ importProgress.done }}/{{ importProgress.total }}，请稍候…</span>
              <span v-else-if="activeTab === 'nas'" class="progress-text">从 NAS 导入的书籍将复制到应用存储，不改动原文件</span>
              <span v-else></span>
              <div class="footer-actions">
                <button class="ghost-btn" type="button" :disabled="importing || uploading" @click="closeModal">
                  {{ (resultSummary || uploadSummary) ? '完成' : '取消' }}
                </button>
                <button
                  v-if="activeTab === 'nas'"
                  class="primary-btn"
                  type="button"
                  :disabled="selectedCount === 0 || importing || dirLoading"
                  @click="runImport"
                >{{ importing ? '导入中…' : `导入选中书 (${selectedCount})` }}</button>
              </div>
            </div>
          </div>
        </Transition>
      </div>
    </Transition>
  </Teleport>
</template>

<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import {
  importServerBooks,
  listServerBookDir,
  uploadEpubBook,
  uploadTxtBook,
  type ServerBookEntry,
} from '../api/bookshelf'
import { useAppStore } from '../stores/app'

const props = defineProps<{ modelValue: boolean }>()
const emit = defineEmits<{
  'update:modelValue': [value: boolean]
  imported: []
}>()

const appStore = useAppStore()

const activeTab = ref<'nas' | 'upload'>('nas')
const currentPath = ref('')
const parentPath = ref<string | null>(null)
const pathInput = ref('')
const roots = ref<string[]>([])
const accessiblePaths = ref<string[]>([])
const entries = ref<ServerBookEntry[]>([])
const dirLoading = ref(false)
const dirError = ref('')
const filterText = ref('')
const selectedPaths = ref<string[]>([])

const importing = ref(false)
const importProgress = ref({ done: 0, total: 0 })
const resultSummary = ref<null | {
  total: number
  successCount: number
  failCount: number
  failed: { name: string; error: string }[]
}>(null)

const uploadInputRef = ref<HTMLInputElement | null>(null)
const uploading = ref(false)
const uploadProgress = ref({ done: 0, total: 0 })
const uploadSummary = ref<null | {
  total: number
  successCount: number
  failCount: number
  failed: { name: string; error: string }[]
}>(null)

const fileEntries = computed(() => entries.value.filter((e) => !e.isDir))

const filteredEntries = computed(() => {
  const q = filterText.value.trim().toLowerCase()
  if (!q) return entries.value
  return entries.value.filter((e) => e.isDir || e.name.toLowerCase().includes(q))
})

const filteredFileEntries = computed(() => filteredEntries.value.filter((e) => !e.isDir))

const selectedCount = computed(() => selectedPaths.value.length)

const allFilesSelected = computed(() => {
  const list = filteredFileEntries.value
  return list.length > 0 && list.every((e) => selectedPaths.value.includes(e.path))
})

watch(
  () => props.modelValue,
  (open) => {
    if (open) {
      resultSummary.value = null
      uploadSummary.value = null
      if (!currentPath.value && !dirLoading.value) {
        loadDir('')
      }
    }
  },
)

function closeModal() {
  if (importing.value || uploading.value) return
  emit('update:modelValue', false)
}

async function loadDir(path: string) {
  if (dirLoading.value) return
  dirLoading.value = true
  dirError.value = ''
  try {
    const data = await listServerBookDir(path)
    currentPath.value = data.path
    parentPath.value = data.parent
    pathInput.value = data.path
    roots.value = data.roots || []
    accessiblePaths.value = data.accessiblePaths || []
    entries.value = data.entries || []
    filterText.value = ''
  } catch (e) {
    dirError.value = e instanceof Error ? e.message : '读取目录失败'
  } finally {
    dirLoading.value = false
  }
}

function enterDir(entry: ServerBookEntry) {
  if (dirLoading.value || importing.value) return
  resultSummary.value = null
  loadDir(entry.path)
}

function goParent() {
  if (parentPath.value) loadDir(parentPath.value)
}

function goInputPath() {
  const p = pathInput.value.trim()
  if (p) loadDir(p)
}

function shortRootLabel(r: string) {
  if (r.includes('/@appshare/') || r.includes('/shares/')) return '应用共享目录'
  const seg = r.replace(/[\\/]+$/, '').split(/[\\/]/).filter(Boolean).pop() || r
  if (accessiblePaths.value.includes(r)) return `已授权：${seg}`
  return seg.length <= 16 && !r.startsWith('/vol') ? seg : r
}

function isSelected(path: string) {
  return selectedPaths.value.includes(path)
}

function toggleSelect(entry: ServerBookEntry) {
  if (importing.value || entry.isDir) return
  if (isSelected(entry.path)) {
    selectedPaths.value = selectedPaths.value.filter((p) => p !== entry.path)
  } else {
    selectedPaths.value = [...selectedPaths.value, entry.path]
  }
}

function toggleSelectAll() {
  const paths = filteredFileEntries.value.map((e) => e.path)
  if (allFilesSelected.value) {
    selectedPaths.value = selectedPaths.value.filter((p) => !paths.includes(p))
  } else {
    selectedPaths.value = Array.from(new Set([...selectedPaths.value, ...paths]))
  }
}

function formatSize(size: number) {
  if (size >= 1024 * 1024) return `${(size / 1024 / 1024).toFixed(1)} MB`
  if (size >= 1024) return `${(size / 1024).toFixed(0)} KB`
  return `${size} B`
}

async function runImport() {
  if (importing.value || selectedPaths.value.length === 0) return
  const allPaths = [...selectedPaths.value]
  importing.value = true
  resultSummary.value = null
  importProgress.value = { done: 0, total: allPaths.length }

  let successCount = 0
  const failed: { name: string; error: string }[] = []
  const chunkSize = 20

  for (let i = 0; i < allPaths.length; i += chunkSize) {
    const chunk = allPaths.slice(i, i + chunkSize)
    try {
      const res = await importServerBooks(chunk)
      successCount += res.successCount
      failed.push(...(res.failed || []).map((f) => ({ name: f.name, error: f.error })))
    } catch (e) {
      const msg = e instanceof Error ? e.message : '导入请求失败'
      for (const p of chunk) {
        failed.push({ name: p.split(/[\\/]/).pop() || p, error: msg })
      }
    }
    importProgress.value.done = Math.min(i + chunkSize, allPaths.length)
  }

  importing.value = false
  selectedPaths.value = []
  resultSummary.value = {
    total: allPaths.length,
    successCount,
    failCount: failed.length,
    failed,
  }
  if (successCount > 0) emit('imported')
  if (failed.length === 0) {
    appStore.showToast(`已成功导入 ${successCount} 本书到书架`, 'success')
  } else {
    appStore.showToast(`导入完成：成功 ${successCount} 个，失败 ${failed.length} 个`, 'warning')
  }
}

function triggerUpload() {
  if (uploading.value) return
  uploadInputRef.value?.click()
}

async function handleLocalUpload(event: Event) {
  const input = event.target as HTMLInputElement
  const rawFiles = Array.from(input.files || [])
  input.value = ''
  const files = rawFiles.filter((f) => /\.(txt|epub)$/i.test(f.name))
  if (files.length === 0) {
    appStore.showToast('请选择 .txt 或 .epub 文件', 'warning')
    return
  }

  uploading.value = true
  uploadSummary.value = null
  uploadProgress.value = { done: 0, total: files.length }
  const failed: { name: string; error: string }[] = []
  let successCount = 0

  for (const file of files) {
    try {
      if (file.name.toLowerCase().endsWith('.epub')) {
        await uploadEpubBook(file)
      } else {
        await uploadTxtBook(file)
      }
      successCount += 1
    } catch (e) {
      failed.push({ name: file.name, error: e instanceof Error ? e.message : '上传失败' })
    }
    uploadProgress.value.done += 1
  }

  uploading.value = false
  uploadSummary.value = { total: files.length, successCount, failCount: failed.length, failed }
  if (successCount > 0) emit('imported')
}
</script>

<style scoped>
.modal-overlay {
  position: fixed;
  inset: 0;
  background: rgba(0, 0, 0, 0.45);
  display: flex;
  align-items: center;
  justify-content: center;
  padding: 20px;
  z-index: var(--z-overlay, 2000);
}

.import-modal {
  width: min(920px, 100%);
  max-height: 90vh;
  overflow: auto;
  background: var(--color-bg-elevated);
  border-radius: 24px;
  padding: 24px;
  box-shadow: var(--shadow-xl);
  display: flex;
  flex-direction: column;
  gap: 14px;
}

.modal-head {
  display: flex;
  justify-content: space-between;
  gap: 16px;
}

.modal-head h2 {
  margin: 0;
  font-size: 20px;
}

.modal-head p {
  margin: 6px 0 0;
  font-size: 13px;
  color: var(--color-text-tertiary);
}

.tab-bar {
  display: flex;
  gap: 8px;
  border-bottom: 1px solid var(--color-border-light);
  padding-bottom: 10px;
}

.tab-btn {
  border: 1px solid transparent;
  background: transparent;
  border-radius: 999px;
  padding: 8px 16px;
  cursor: pointer;
  font-size: 14px;
  color: var(--color-text-secondary);
}

.tab-btn.active {
  background: var(--color-primary);
  color: #fff;
}

.nas-pane {
  display: flex;
  flex-direction: column;
  gap: 10px;
}

.root-chips {
  display: flex;
  flex-wrap: wrap;
  gap: 8px;
  align-items: center;
}

.chip-label {
  font-size: 13px;
  color: var(--color-text-secondary);
  margin-right: 4px;
}

.chip {
  border: 1px solid var(--color-border);
  background: transparent;
  border-radius: 999px;
  padding: 5px 12px;
  font-size: 12px;
  cursor: pointer;
  max-width: 320px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.chip.active {
  border-color: var(--color-primary);
  color: var(--color-primary);
}

.path-bar,
.toolbar {
  display: flex;
  gap: 8px;
  align-items: center;
  flex-wrap: wrap;
}

.path-input {
  flex: 1;
  min-width: 220px;
  border: 1px solid var(--color-border);
  background: var(--color-bg-sunken);
  border-radius: 10px;
  padding: 8px 12px;
  font-size: 13px;
  color: inherit;
}

.filter-input {
  flex: 1;
  min-width: 160px;
  max-width: 280px;
  border: 1px solid var(--color-border);
  background: transparent;
  border-radius: 10px;
  padding: 6px 10px;
  font-size: 13px;
  color: inherit;
}

.check-label {
  display: flex;
  align-items: center;
  gap: 6px;
  font-size: 13px;
  cursor: pointer;
  color: var(--color-text-secondary);
}

.toolbar-meta {
  font-size: 13px;
  color: var(--color-text-secondary);
  margin-left: auto;
}

.dir-list {
  border: 1px solid var(--color-border-light);
  border-radius: 14px;
  background: var(--color-bg-sunken);
  min-height: 240px;
  max-height: 40vh;
  overflow-y: auto;
}

.entry-row {
  display: flex;
  align-items: center;
  gap: 10px;
  padding: 9px 14px;
  border-bottom: 1px solid var(--color-border-light);
  cursor: pointer;
  font-size: 14px;
}

.entry-row:last-child {
  border-bottom: none;
}

.entry-row:hover {
  background: rgba(127, 127, 127, 0.08);
}

.entry-row.selected {
  background: rgba(96, 125, 139, 0.12);
}

.entry-icon.folder {
  width: 20px;
  height: 20px;
  flex-shrink: 0;
  color: var(--color-primary);
}

.entry-action {
  font-size: 12px;
  color: var(--color-text-tertiary);
  margin-left: auto;
}

.file-badge {
  font-size: 10px;
  font-weight: 600;
  padding: 2px 6px;
  border-radius: 6px;
  border: 1px solid var(--color-border);
  color: var(--color-text-secondary);
  flex-shrink: 0;
}

.entry-name {
  flex: 1;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.entry-size {
  font-size: 12px;
  color: var(--color-text-tertiary);
  margin-left: auto;
  flex-shrink: 0;
}

.state-box {
  min-height: 220px;
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: 12px;
  padding: 20px;
  text-align: center;
  color: var(--color-text-secondary);
  font-size: 14px;
}

.error-box {
  color: #c0392b;
}

.tip-line {
  margin: 0;
  font-size: 12px;
  color: var(--color-text-tertiary);
  line-height: 1.5;
}

.upload-drop {
  border: 1px dashed var(--color-border);
  border-radius: 18px;
  background: var(--color-bg-sunken);
  padding: 36px 20px;
  text-align: center;
  cursor: pointer;
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 10px;
}

.upload-drop h3 {
  margin: 0;
  font-size: 17px;
}

.upload-drop p {
  margin: 0;
  font-size: 13px;
  color: var(--color-text-tertiary);
}

.upload-icon {
  width: 36px;
  height: 36px;
  color: var(--color-primary);
}

.result-box {
  border: 1px solid var(--color-border);
  border-radius: 14px;
  padding: 12px 14px;
  background: var(--color-bg-sunken);
  font-size: 13px;
  display: flex;
  flex-direction: column;
  gap: 8px;
}

.result-box.warn {
  border-color: #e6a23c;
}

.fail-list {
  margin: 0;
  padding-left: 18px;
  max-height: 130px;
  overflow-y: auto;
  color: #c0392b;
  display: flex;
  flex-direction: column;
  gap: 4px;
}

.modal-footer {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  flex-wrap: wrap;
}

.progress-text {
  font-size: 12px;
  color: var(--color-text-tertiary);
}

.footer-actions {
  display: flex;
  gap: 10px;
}

.ghost-btn,
.close-btn {
  border: 1px solid var(--color-border);
  background: transparent;
  border-radius: 10px;
  padding: 8px 12px;
  cursor: pointer;
  color: inherit;
  font-size: 13px;
}

.close-btn {
  width: 34px;
  height: 34px;
  padding: 7px;
  border-radius: 50%;
  flex-shrink: 0;
}

.close-btn svg {
  width: 100%;
  height: 100%;
}

.primary-btn {
  border: none;
  background: var(--color-primary);
  color: #fff;
  border-radius: 10px;
  padding: 9px 18px;
  font-size: 14px;
  cursor: pointer;
}

button:disabled {
  opacity: 0.5;
  cursor: not-allowed;
}
</style>
