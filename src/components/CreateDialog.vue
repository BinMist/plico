<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref, watch, nextTick } from "vue";
import { homeDir, join } from "@tauri-apps/api/path";
import { FORMATS, stemOf } from "../formats";
import type { CreateFormatValue as Format } from "../formats";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import { pickFiles, pickSavePath, resolveArchivePath } from "../api";
import { useArchiveStore } from "../stores/archive";
import { usePrefsStore } from "../stores/prefs";
import { t } from "../i18n";
import { basename } from "../types";

const emit = defineEmits<{ (e: "close"): void }>();

const store = useArchiveStore();
const prefs = usePrefsStore();


const sources = ref<string[]>([]);
const dest = ref("");
const format = ref<Format>(prefs.defaultFormat as Format);
const level = ref(6);
const password = ref("");
const repeat = ref("");
/** 分卷大小（MB），空字符串表示不分割 */
const splitMb = ref("");
/** Keka 卡片外的三个勾选项 */
const excludeMac = ref(prefs.excludeMac);
const deleteSource = ref(false);
const eachItem = ref(false);
/** 用户手改过目标路径后，不再跟着源/格式自动重算 */
const destTouched = ref(false);

/** Keka 的四档：存储 / 快速 / 标准 / 慢速（越慢压得越小） */
// 文案在渲染时取 t()，切语言不用重建数组
const LEVELS = [
  { value: 0, key: "create.level.store" },
  { value: 1, key: "create.level.fast" },
  { value: 6, key: "create.level.normal" },
  { value: 9, key: "create.level.slow" },
] as const;

const levelIndex = computed({
  get: () => {
    const index = LEVELS.findIndex((item) => item.value === level.value);
    return index === -1 ? 2 : index;
  },
  set: (index: number) => {
    level.value = LEVELS[index]?.value ?? 6;
  },
});

/** 刻度线位置：滑块的圆点半径 7px，轨道两端要留出这一段 */
const tickStyle = (index: number) => ({
  left: `calc(7px + (100% - 14px) * ${index / (LEVELS.length - 1)})`,
});

const meta = computed(() => FORMATS.find((f) => f.value === format.value) ?? FORMATS[0]);
const canEncrypt = computed(() => meta.value.secret);
const destName = computed(() => (dest.value ? (dest.value.split("/").pop() ?? "") : ""));

/** 两次密码不一致：只有填了密码才校验（Keka 也是这样） */
const passwordMismatch = computed(
  () => canEncrypt.value && password.value.length > 0 && repeat.value !== password.value,
);

/** 加密 7z 由 7zz 写，产物是 .7z.001、.002…，与 Plico 现有分卷命名不同，先禁用 */
const splitLocked = computed(
  () => format.value === "7z" && password.value.length > 0,
);

watch(splitLocked, (locked) => {
  if (locked) splitMb.value = "";
});

/** 分卷：留空=不分割；填了就必须是正的数字 */
const splitBytes = computed<number | undefined>(() => {
  const text = splitMb.value.trim();
  if (!text) return undefined;
  const value = Number(text);
  if (!Number.isFinite(value) || value <= 0) return undefined;
  return Math.round(value * 1024 * 1024);
});
const splitInvalid = computed(
  () => splitMb.value.trim().length > 0 && splitBytes.value === undefined,
);

const canStart = computed(
  () =>
    sources.value.length > 0 &&
    dest.value.length > 0 &&
    !store.busy &&
    !passwordMismatch.value &&
    !splitInvalid.value,
);

/** 后端确认后的落盘路径：同名时会带 ` (1)` */
const resolved = ref("");
const renamed = computed(
  () => resolved.value !== "" && dest.value !== "" && resolved.value !== dest.value,
);

const shortPath = (path: string) => path.replace(/^\/Users\/[^/]+/, "~");
const destLabel = computed(() =>
  resolved.value ? shortPath(resolved.value) : dest.value ? shortPath(dest.value) : "—",
);
const resolvedName = computed(() =>
  resolved.value ? (resolved.value.split("/").pop() ?? "") : "",
);

// 每次改路径/格式都问一次后端：目标已存在就让用户看到真实会用的文件名
let resolveSeq = 0;
watch(
  dest,
  async (value) => {
    if (!value) {
      resolved.value = "";
      return;
    }
    const seq = ++resolveSeq;
    const path = await resolveArchivePath(value);
    if (seq === resolveSeq) resolved.value = path;
  },
  { immediate: true },
);

/** 目标路径默认放在桌面，用第一个源的名字命名，跟着格式换扩展名。 */
async function defaultDest(): Promise<string> {
  const home = await homeDir();
  const base = sources.value[0];
  const stem = base ? stemOf(base) : "归档";
  return join(home, "Desktop", `${stem}.${meta.value.ext}`);
}

async function refreshDestIfAuto() {
  if (destTouched.value) return;
  dest.value = await defaultDest();
}

async function addFiles() {
  const picked = await pickFiles();
  if (picked.length === 0) return;
  for (const path of picked) if (!sources.value.includes(path)) sources.value.push(path);
  await refreshDestIfAuto();
}

async function addFolder() {
  const picked = await openDialog({
    directory: true,
    multiple: false,
    title: t("create.pick.folder"),
  });
  if (typeof picked !== "string") return;
  if (!sources.value.includes(picked)) sources.value.push(picked);
  await refreshDestIfAuto();
}

function removeAt(index: number) {
  sources.value.splice(index, 1);
  if (sources.value.length === 0) {
    dest.value = "";
    destTouched.value = false;
    return;
  }
  void refreshDestIfAuto();
}

async function changeDest() {
  const picked = await pickSavePath(destName.value || `${t("create.defaultName")}.${meta.value.ext}`, [
    meta.value.ext,
  ]);
  if (!picked) return;
  dest.value = picked;
  destTouched.value = true;
}

async function setFormat(next: Format) {
  menuOpen.value = false;
  if (format.value === next) return;
  format.value = next;
  if (!canEncrypt.value) {
    password.value = "";
    repeat.value = "";
  }
  await refreshDestIfAuto();
}

function start() {
  if (!canStart.value) return;
  const secret = canEncrypt.value && password.value.length > 0 ? password.value : undefined;
  void store.create(dest.value, [...sources.value], format.value, level.value, {
    password: secret,
    split: splitBytes.value,
    excludeMac: excludeMac.value,
    deleteSource: deleteSource.value,
    each: eachItem.value,
  });
  emit("close");
}

/** 窗口拖拽进来时由 App 调用：面板开着就把文件加进源列表。 */
function addPaths(paths: string[]) {
  for (const path of paths) if (!sources.value.includes(path)) sources.value.push(path);
  void refreshDestIfAuto();
}

defineExpose({ addPaths });

/* ---------- 格式下拉：Keka 那种右上角的格式选择器 ---------- */

const menuOpen = ref(false);
const menuStyle = ref<Record<string, string>>({});
const formatButton = ref<HTMLElement | null>(null);

/** Keka 的“分割”右侧有个下拉，给一组常用体积 */
const SPLIT_PRESETS = [1, 5, 10, 50, 100, 500];
const splitMenuOpen = ref(false);
const splitMenuStyle = ref<Record<string, string>>({});
const splitButton = ref<HTMLElement | null>(null);

async function toggleSplitMenu() {
  if (splitMenuOpen.value) {
    splitMenuOpen.value = false;
    return;
  }
  splitMenuOpen.value = true;
  await nextTick();
  const rect = splitButton.value?.getBoundingClientRect();
  if (!rect) return;
  const width = 128;
  const left = Math.min(Math.max(8, rect.right - width), window.innerWidth - width - 8);
  splitMenuStyle.value = { top: `${rect.bottom + 4}px`, left: `${left}px` };
}

function pickSplit(value: number) {
  splitMb.value = String(value);
  splitMenuOpen.value = false;
}

async function toggleMenu() {
  if (menuOpen.value) {
    menuOpen.value = false;
    return;
  }
  menuOpen.value = true;
  await nextTick();
  const rect = formatButton.value?.getBoundingClientRect();
  if (!rect) return;
  const width = 188;
  // 和按钮右对齐（Keka 的格式下拉就是贴右边界），再夹一下防止出屏
  const left = Math.min(Math.max(8, rect.right - width), window.innerWidth - width - 8);
  menuStyle.value = { top: `${rect.bottom + 6}px`, left: `${left}px` };
}

function closeMenuOnOutside(event: MouseEvent) {
  if (!menuOpen.value) return;
  const target = event.target as Node | null;
  if (formatButton.value?.contains(target)) return;
  if ((target as HTMLElement | null)?.closest?.(".format-menu")) return;
  menuOpen.value = false;
}

function closeSplitOnOutside(event: MouseEvent) {
  if (!splitMenuOpen.value) return;
  const target = event.target as Node | null;
  if (splitButton.value?.contains(target)) return;
  if ((target as HTMLElement | null)?.closest?.(".split-menu")) return;
  splitMenuOpen.value = false;
}

onMounted(async () => {
  dest.value = await defaultDest();
  window.addEventListener("keydown", onKeydown);
  window.addEventListener("mousedown", closeMenuOnOutside);
  window.addEventListener("mousedown", closeSplitOnOutside);
});

onUnmounted(() => {
  window.removeEventListener("keydown", onKeydown);
  window.removeEventListener("mousedown", closeMenuOnOutside);
  window.removeEventListener("mousedown", closeSplitOnOutside);
});

function onKeydown(event: KeyboardEvent) {
  if (event.key === "Escape") {
    event.preventDefault();
    if (menuOpen.value || splitMenuOpen.value) {
      menuOpen.value = false;
      splitMenuOpen.value = false;
      return;
    }
    emit("close");
  } else if (event.key === "Enter" && (event.metaKey || event.ctrlKey)) {
    event.preventDefault();
    start();
  }
}
</script>

<template>
  <div class="sheet-backdrop" @click.self="emit('close')">
    <section class="sheet" role="dialog" :aria-label="t('create.title')">
      <header class="sheet-head">
        <h2 class="sheet-title">{{ t("create.title") }}</h2>
        <button
          ref="formatButton"
          class="format-picker"
          type="button"
          :aria-expanded="menuOpen"
          @click="toggleMenu"
        >
          <span class="fmt-icon" :style="{ background: meta.color }">{{ meta.short }}</span>
          <span class="format-picker-name">{{ meta.value.toUpperCase() }}</span>
          <svg class="chevron" viewBox="0 0 10 14" aria-hidden="true">
            <path d="M2 5.5 5 2.5l3 3M2 8.5l3 3 3-3" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round" />
          </svg>
        </button>
      </header>

      <div class="sheet-body">
        <div class="source-box">
          <ul v-if="sources.length" class="source-list">
            <li v-for="(path, index) in sources" :key="path" class="source-item">
              <span class="source-name">{{ basename(path) }}</span>
              <span class="source-dir">{{ path.replace(/\/[^/]+$/, "").replace(/^\/Users\/[^/]+/, "~") }}</span>
              <button
                class="source-remove"
                type="button"
                :title="t('create.source.remove')"
                @click="removeAt(index)"
              >
                ×
              </button>
            </li>
          </ul>
          <p v-else class="source-empty">{{ t("create.source.empty") }}</p>
          <div class="source-add">
            <button class="mini-button" type="button" @click="addFiles">
              {{ t("create.source.addFiles") }}
            </button>
            <button class="mini-button" type="button" @click="addFolder">
              {{ t("create.source.addFolder") }}
            </button>
          </div>
        </div>

        <div class="dest-row">
          <span class="dest-text" :title="resolved || dest">{{ destLabel }}</span>
          <button class="link-button" type="button" @click="changeDest">
            {{ t("create.dest.change") }}
          </button>
        </div>

        <p v-if="renamed" class="hint">
          {{ t("create.dest.renamed", { name: resolvedName }) }}
        </p>

        <div class="param-card">
          <p class="param-title">
            {{ t("create.level.title") }}<strong>{{ t(LEVELS[levelIndex].key) }}</strong>
          </p>

          <div class="level">
            <input
              v-model.number="levelIndex"
              class="level-range"
              type="range"
              :min="0"
              :max="LEVELS.length - 1"
              :step="1"
              :aria-label="t('create.level.aria')"
            />
            <span
              v-for="(item, index) in LEVELS"
              :key="item.key"
              class="tick"
              :style="tickStyle(index)"
            />
          </div>
          <div class="level-labels">
            <button
              v-for="(item, index) in LEVELS"
              :key="item.key"
              type="button"
              class="level-label"
              :class="{ 'is-on': levelIndex === index }"
              @click="levelIndex = index"
            >
              {{ t(item.key) }}
            </button>
          </div>

          <div class="param-row">
            <label class="param-label" for="plico-split">{{ t("create.split.label") }}</label>
            <div class="split-field">
              <input
                id="plico-split"
                v-model="splitMb"
                class="param-input split-input"
                :disabled="splitLocked"
                inputmode="decimal"
                :placeholder="t('create.split.placeholder')"
                spellcheck="false"
                autocomplete="off"
              />
              <span class="split-unit">MB</span>
              <button
                ref="splitButton"
                class="split-toggle"
                type="button"
                :title="t('create.split.presets')"
                :aria-expanded="splitMenuOpen"
                @click="toggleSplitMenu"
              >
                <svg viewBox="0 0 10 6" aria-hidden="true">
                  <path d="M1 1.2 5 5 9 1.2" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round" />
                </svg>
              </button>
            </div>
          </div>

          <div class="param-row">
            <label class="param-label" for="plico-password">{{ t("create.password.label") }}</label>
            <div class="param-input-wrap" :class="{ 'is-off': !canEncrypt }">
              <input
                id="plico-password"
                v-model="password"
                class="param-input"
                type="password"
                :placeholder="canEncrypt ? '' : t('create.password.unsupported')"
                :disabled="!canEncrypt"
                spellcheck="false"
                autocomplete="new-password"
              />
              <svg class="lock" viewBox="0 0 12 14" aria-hidden="true" :class="{ 'is-on': password.length > 0 }">
                <rect x="2" y="6" width="8" height="6.5" rx="1.4" fill="currentColor" />
                <path d="M3.6 6V4.4a2.4 2.4 0 0 1 4.8 0V6" fill="none" stroke="currentColor" stroke-width="1.3" />
              </svg>
            </div>
          </div>

          <div class="param-row">
            <label class="param-label" for="plico-repeat">{{ t("create.password.repeat") }}</label>
            <div class="param-input-wrap" :class="{ 'is-off': !canEncrypt }">
              <input
                id="plico-repeat"
                v-model="repeat"
                class="param-input"
                type="password"
                :disabled="!canEncrypt"
                spellcheck="false"
                autocomplete="new-password"
              />
            </div>
          </div>

          <p v-if="passwordMismatch" class="param-error">{{ t("create.error.mismatch") }}</p>
          <p v-else-if="splitLocked" class="param-error">{{ t("create.error.splitLocked") }}</p>
          <p v-else-if="splitInvalid" class="param-error">{{ t("create.error.splitInvalid") }}</p>
        </div>

        <ul class="options">
          <li class="option-row">
            <input id="plico-exclude-mac" v-model="excludeMac" type="checkbox" class="option-box" />
            <label for="plico-exclude-mac">{{ t("create.option.excludeMac") }}</label>
          </li>
          <li class="option-row">
            <input
              id="plico-each"
              v-model="eachItem"
              type="checkbox"
              class="option-box"
              :disabled="sources.length < 2"
            />
            <label for="plico-each" :class="{ 'is-off': sources.length < 2 }">{{
                t("create.option.each")
              }}</label>
          </li>
          <li class="option-row">
            <input id="plico-delete" v-model="deleteSource" type="checkbox" class="option-box" />
            <label for="plico-delete">{{ t("create.option.delete") }}</label>
          </li>
        </ul>
        <p v-if="deleteSource" class="delete-warn">{{ t("create.option.deleteWarn") }}</p>
      </div>

      <footer class="sheet-foot">
        <p class="foot-note">
          {{
            sources.length
              ? t("create.foot.count", { n: sources.length })
              : t("create.foot.hint")
          }}
        </p>
        <button class="mini-button" type="button" @click="emit('close')">
          {{ t("app.action.cancel") }}
        </button>
        <button class="primary-button" type="button" :disabled="!canStart" @click="start">
          {{ t("create.foot.start") }}
        </button>
      </footer>
    </section>

    <Teleport to="body">
      <div v-if="splitMenuOpen" class="split-menu" :style="splitMenuStyle">
        <button
          v-for="value in SPLIT_PRESETS"
          :key="value"
          type="button"
          class="split-menu-item"
          :class="{ 'is-on': splitMb === String(value) }"
          @click="pickSplit(value)"
        >
          {{ value }} MB
        </button>
      </div>

      <div v-if="menuOpen" class="format-menu" :style="menuStyle">
        <button
          v-for="item in FORMATS"
          :key="item.value"
          type="button"
          class="format-menu-item"
          :class="{ 'is-on': format === item.value }"
          @click="setFormat(item.value)"
        >
          <span class="fmt-icon fmt-icon--sm" :style="{ background: item.color }">{{ item.short }}</span>
          <span class="format-menu-name">{{ item.value.toUpperCase() }}</span>
          <span v-if="item.secret" class="format-menu-tag">{{ t("create.tag.secret") }}</span>
          <svg v-if="format === item.value" class="check" viewBox="0 0 12 12" aria-hidden="true">
            <path d="M2.5 6.4 4.8 8.7 9.5 3.9" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" />
          </svg>
        </button>
      </div>
    </Teleport>
  </div>
</template>

<style scoped>
.sheet-backdrop {
  position: fixed;
  inset: 0;
  display: flex;
  align-items: center;
  justify-content: center;
  background: rgba(0, 0, 0, 0.16);
  z-index: 40;
}

.sheet {
  width: 400px;
  max-height: calc(100vh - 80px);
  display: flex;
  flex-direction: column;
  border-radius: 12px;
  background: var(--bg-content);
  box-shadow:
    0 0 0 0.5px rgba(0, 0, 0, 0.12),
    0 18px 48px rgba(0, 0, 0, 0.24);
  overflow: hidden;
}

/* 顶栏：标题在左，格式选择器在右——和 Keka 的窗口标题栏一致 */
.sheet-head {
  flex: none;
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  padding: 12px 16px 10px;
}

.sheet-title {
  margin: 0;
  font-size: 13px;
  font-weight: 600;
  letter-spacing: 0.01em;
}

.format-picker {
  display: flex;
  align-items: center;
  gap: 6px;
  height: 26px;
  padding: 0 6px 0 5px;
  border: 1px solid rgba(0, 0, 0, 0.1);
  border-radius: 6px;
  background: rgba(255, 255, 255, 0.86);
  font-family: inherit;
  font-size: 12px;
  color: var(--text);
  cursor: default;
}

.format-picker:hover {
  background: rgba(0, 0, 0, 0.04);
}

.format-picker-name {
  min-width: 46px;
  text-align: left;
  font-weight: 500;
}

.chevron {
  width: 9px;
  height: 13px;
  color: var(--text-secondary);
}

.fmt-icon {
  flex: none;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 18px;
  height: 18px;
  border-radius: 4px;
  font-size: 7px;
  font-weight: 700;
  letter-spacing: -0.02em;
  color: #fff;
  text-shadow: 0 1px 1px rgba(0, 0, 0, 0.18);
}

.fmt-icon--sm {
  width: 16px;
  height: 16px;
  border-radius: 3.5px;
  font-size: 6.5px;
}

.sheet-body {
  padding: 0 16px 4px;
  display: flex;
  flex-direction: column;
  gap: 10px;
  overflow-y: auto;
}

/* 源列表 */
.source-box {
  border-radius: 8px;
  background: var(--bg-sidebar);
  padding: 5px;
}

.source-list {
  list-style: none;
  margin: 0;
  padding: 0;
  max-height: 132px;
  overflow-y: auto;
}

.source-item {
  display: flex;
  align-items: baseline;
  gap: 8px;
  height: 24px;
  padding: 0 4px 0 6px;
  border-radius: 5px;
  font-size: 12px;
}

.source-item:hover {
  background: var(--bg-row-hover);
}

.source-name {
  flex: none;
  max-width: 150px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.source-dir {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  font-size: 11px;
  color: var(--text-tertiary);
}

.source-remove {
  flex: none;
  width: 16px;
  height: 16px;
  line-height: 1;
  border: none;
  border-radius: 50%;
  background: transparent;
  color: var(--text-secondary);
  font-size: 13px;
  cursor: default;
}

.source-remove:hover {
  background: rgba(0, 0, 0, 0.08);
}

.source-empty {
  margin: 10px 6px;
  font-size: 11px;
  color: var(--text-tertiary);
}

.source-add {
  display: flex;
  gap: 6px;
  padding: 5px 0 0;
}

/* 存储位置：Keka 没有这一行，但我们要让用户知道落到哪 */
.dest-row {
  display: flex;
  align-items: center;
  gap: 8px;
  height: 18px;
}

.dest-text {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  font-size: 11px;
  color: var(--text-secondary);
}

.link-button {
  flex: none;
  padding: 0;
  border: none;
  background: transparent;
  font-family: inherit;
  font-size: 11px;
  color: AccentColor;
  cursor: default;
}

.hint {
  margin: -2px 0 0;
  font-size: 11px;
  color: var(--text-secondary);
}

/* 参数卡片：Keka 那块浅灰底、圆角 8 的区域 */
.param-card {
  border-radius: 8px;
  background: var(--bg-sidebar);
  padding: 12px 14px 13px;
}

.param-title {
  margin: 0 0 10px;
  font-size: 12px;
  color: var(--text);
}

.param-title strong {
  font-weight: 600;
}

.level {
  position: relative;
  height: 16px;
}

.level-range {
  position: relative;
  z-index: 2;
  width: 100%;
  height: 16px;
  margin: 0;
  background: transparent;
  -webkit-appearance: none;
  appearance: none;
}

.level-range::-webkit-slider-runnable-track {
  height: 2px;
  border-radius: 1px;
  background: rgba(0, 0, 0, 0.2);
}

.level-range::-webkit-slider-thumb {
  -webkit-appearance: none;
  width: 14px;
  height: 14px;
  margin-top: -6px;
  border-radius: 50%;
  background: #fff;
  box-shadow:
    0 0 0 0.5px rgba(0, 0, 0, 0.16),
    0 1px 2.5px rgba(0, 0, 0, 0.28);
}

/* 轨道上的小竖线：Keka 的刻度感 */
.tick {
  position: absolute;
  top: 7px;
  width: 1px;
  height: 4px;
  margin-left: -0.5px;
  background: rgba(0, 0, 0, 0.22);
  pointer-events: none;
}

.level-labels {
  display: flex;
  justify-content: space-between;
  margin-top: 2px;
}

.level-label {
  padding: 0;
  border: none;
  background: transparent;
  font-family: inherit;
  font-size: 11px;
  color: var(--text-secondary);
  cursor: default;
}

.level-label.is-on {
  color: var(--text);
  font-weight: 600;
}

.param-row {
  display: flex;
  align-items: center;
  gap: 8px;
  margin-top: 12px;
}

.param-label {
  flex: none;
  width: 42px;
  font-size: 12px;
  color: var(--text);
}

.param-input-wrap {
  position: relative;
  flex: 1;
  display: flex;
  align-items: center;
}

.param-input {
  width: 100%;
  height: 22px;
  padding: 0 24px 0 7px;
  border: 1px solid rgba(0, 0, 0, 0.14);
  border-radius: 5px;
  background: var(--bg-content);
  font-family: inherit;
  font-size: 12px;
  color: var(--text);
  outline: none;
}

.param-input:focus {
  border-color: AccentColor;
  box-shadow: 0 0 0 3px var(--accent-soft);
}

.param-input:disabled {
  background: rgba(0, 0, 0, 0.03);
  color: var(--text-tertiary);
}

.param-input-wrap.is-off {
  opacity: 0.55;
}

.lock {
  position: absolute;
  right: 6px;
  width: 10px;
  height: 12px;
  color: var(--text-tertiary);
  pointer-events: none;
}

.lock.is-on {
  color: AccentColor;
}

.split-field {
  position: relative;
  flex: 1;
  display: flex;
  align-items: center;
  gap: 6px;
}

.split-input {
  flex: 1;
  min-width: 0;
  padding-right: 7px;
}

.split-unit {
  flex: none;
  font-size: 11px;
  color: var(--text-secondary);
}

.split-toggle {
  flex: none;
  display: flex;
  align-items: center;
  justify-content: center;
  width: 20px;
  height: 22px;
  border: 1px solid rgba(0, 0, 0, 0.14);
  border-radius: 5px;
  background: var(--bg-content);
  color: var(--text-secondary);
  cursor: default;
}

.split-toggle svg {
  width: 9px;
  height: 6px;
}

.split-toggle:hover {
  background: rgba(0, 0, 0, 0.04);
}

.options {
  margin: 12px 0 0;
  padding: 0;
  list-style: none;
  display: flex;
  flex-direction: column;
  gap: 6px;
}

.option-row {
  display: flex;
  align-items: center;
  gap: 7px;
  padding-left: 2px;
}

.option-box {
  width: 12px;
  height: 12px;
  margin: 0;
  accent-color: var(--accent);
  cursor: default;
}

.option-row label {
  font-size: 12px;
  color: var(--text);
}

.option-row label.is-off {
  color: var(--text-secondary);
}

.delete-warn {
  margin: 8px 0 0 2px;
  font-size: 11px;
  color: #d9534f;
}

.param-error {
  margin: 8px 0 0 50px;
  font-size: 11px;
  color: #d9534f;
}

.split-menu {
  position: fixed;
  z-index: 60;
  width: 128px;
  padding: 4px;
  border-radius: 8px;
  background: var(--bg-content);
  box-shadow:
    0 0 0 0.5px rgba(0, 0, 0, 0.12),
    0 10px 26px rgba(0, 0, 0, 0.22);
}

.split-menu-item {
  width: 100%;
  height: 24px;
  padding: 0 8px;
  border: none;
  border-radius: 5px;
  background: transparent;
  font-family: inherit;
  font-size: 12px;
  color: var(--text);
  text-align: left;
  cursor: default;
}

.split-menu-item:hover {
  background: var(--bg-row-hover);
}

.split-menu-item.is-on {
  background: var(--accent-soft);
}

.sheet-foot {
  flex: none;
  display: flex;
  align-items: center;
  justify-content: flex-end;
  gap: 8px;
  padding: 12px 16px 14px;
}

.foot-note {
  flex: 1;
  min-width: 0;
  margin: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  font-size: 11px;
  color: var(--text-tertiary);
}

.mini-button {
  height: 24px;
  padding: 0 12px;
  border: 1px solid rgba(0, 0, 0, 0.12);
  border-radius: 6px;
  background: rgba(255, 255, 255, 0.9);
  color: var(--text);
  font-family: inherit;
  font-size: 12px;
  cursor: default;
}

.mini-button:active {
  background: rgba(0, 0, 0, 0.06);
}

.primary-button {
  height: 24px;
  padding: 0 16px;
  border: none;
  border-radius: 6px;
  background: AccentColor;
  color: #fff;
  font-family: inherit;
  font-size: 12px;
  font-weight: 500;
  cursor: default;
}

.primary-button:disabled {
  opacity: 0.4;
}

/* 下拉面板 */
.format-menu {
  position: fixed;
  z-index: 60;
  width: 188px;
  padding: 4px;
  border-radius: 8px;
  background: var(--bg-content);
  box-shadow:
    0 0 0 0.5px rgba(0, 0, 0, 0.12),
    0 10px 26px rgba(0, 0, 0, 0.22);
}

.format-menu-item {
  display: flex;
  align-items: center;
  gap: 7px;
  width: 100%;
  height: 26px;
  padding: 0 6px;
  border: none;
  border-radius: 5px;
  background: transparent;
  font-family: inherit;
  font-size: 12px;
  color: var(--text);
  text-align: left;
  cursor: default;
}

.format-menu-item:hover {
  background: var(--bg-row-hover);
}

.format-menu-item.is-on {
  background: var(--accent-soft);
}

.format-menu-name {
  flex: 1;
}

.format-menu-tag {
  font-size: 10px;
  color: var(--text-tertiary);
}

.check {
  width: 11px;
  height: 11px;
  color: AccentColor;
}

@media (prefers-color-scheme: dark) {
  .sheet {
    box-shadow:
      0 0 0 0.5px rgba(255, 255, 255, 0.14),
      0 18px 48px rgba(0, 0, 0, 0.6);
  }

  .mini-button,
  .format-picker {
    border-color: rgba(255, 255, 255, 0.16);
    background: rgba(255, 255, 255, 0.08);
  }

  .param-input {
    border-color: rgba(255, 255, 255, 0.16);
    background: rgba(255, 255, 255, 0.06);
  }

  .level-range::-webkit-slider-runnable-track {
    background: rgba(255, 255, 255, 0.28);
  }

  .level-range::-webkit-slider-thumb {
    background: #e8e8ea;
    box-shadow:
      0 0 0 0.5px rgba(0, 0, 0, 0.4),
      0 1px 2.5px rgba(0, 0, 0, 0.5);
  }

  .tick {
    background: rgba(255, 255, 255, 0.3);
  }

  .source-remove:hover {
    background: rgba(255, 255, 255, 0.12);
  }

  .format-menu,
  .split-menu {
    box-shadow:
      0 0 0 0.5px rgba(255, 255, 255, 0.14),
      0 10px 26px rgba(0, 0, 0, 0.55);
  }

  .split-toggle {
    border-color: rgba(255, 255, 255, 0.16);
    background: rgba(255, 255, 255, 0.06);
  }
}
</style>