<script setup lang="ts">
/**
 * 主窗口：Keka 的形态。
 *
 * 整窗就是一个任务队列——没有侧栏、没有列表、没有预览。
 * 拖进来什么就干什么：文件/文件夹 → 按当前格式压缩；压缩包 → 解到它旁边。
 * 右上角那颗格式按钮是唯一的常驻控件，其余都在设置里。
 */
import { computed, nextTick, onMounted, onUnmounted, ref, watch } from "vue";
import { getVersion } from "@tauri-apps/api/app";
import { openBrowse, openExternalUrl, pickArchive, pickFiles, rarAvailable } from "../api";
import { usePrefsStore } from "../stores/prefs";
import { useTasksStore } from "../stores/tasks";
import { usePresetsStore } from "../stores/presets";
import type { Preset } from "../types";
import { formatLabel, type Task } from "../stores/tasks";
import { t } from "../i18n";
import HistoryDrawer from "./HistoryDrawer.vue";
import { basename } from "../types";

const emit = defineEmits<{ settings: [] }>();

const prefs = usePrefsStore();
const tasks = useTasksStore();
const presets = usePresetsStore();

const version = ref("");
onMounted(async () => {
  void presets.load();
  void tasks.scanPending();
  void rarAvailable()
    .then((ready) => (rarReady.value = ready))
    .catch(() => (rarReady.value = false));
  try {
    version.value = await getVersion();
  } catch {
    version.value = "";
  }
});

/** 最近记录抽屉（footer 那颗时钟） */
const historyOpen = ref(false);

/** 首启引导卡：看过一次就不再出现 */
async function dismissOnboard() {
  await prefs.patch({ onboarded: true });
}

/** 格式下拉：Keka 那颗按钮点开就是这张表（下面还挂预设） */
const formatOpen = ref(false);

/* 预设：菜单里直接列出来，点一条把参数灌进偏好；「存为预设」就地输入名字 */
const savingPreset = ref(false);
const presetName = ref("");
const presetInput = ref<HTMLInputElement | null>(null);

const LEVEL_KEYS = ["settings.level.store", "settings.level.fast", "settings.level.normal", "settings.level.slow", "settings.level.max"] as const;

function levelLabel(level: number): string {
  return t(LEVEL_KEYS[Math.min(Math.max(level, 0), 4)]);
}

/** 一行摘要：格式 · 档位 · 固实 · 分卷 · 文件名加密，只写非默认项 */
function presetSummary(preset: Preset): string {
  const bits = [formatLabel(preset.format), levelLabel(preset.level)];
  if (preset.solid) bits.push(t("keka.preset.solid"));
  if (preset.splitMb > 0) bits.push(t("keka.preset.split", { mb: preset.splitMb }));
  if (preset.encryptHeader) bits.push(t("keka.preset.header"));
  // 保留元数据是默认值，只有「不留」才值得写出来
  if (!preset.keepXattrs) bits.push(t("keka.preset.noXattrs"));
  return bits.join(" · ");
}

async function applyPreset(preset: Preset) {
  formatOpen.value = false;
  // 预设里存了 RAR、但这台机器没装 `rar`：别把偏好改成写不出来的格式
  if (preset.format === "rar" && !rarReady.value) {
    await rarGuide();
    return;
  }
  await presets.apply(preset);
}

async function beginSavePreset() {
  savingPreset.value = true;
  // 默认名字给一个「格式 + 档位」，不填也能直接回车
  presetName.value = `${formatLabel(currentFormat.value)} ${levelLabel(prefs.level)}`;
  await nextTick();
  presetInput.value?.select();
}

async function commitPreset() {
  const name = presetName.value.trim();
  if (!name) {
    savingPreset.value = false;
    return;
  }
  await presets.save(presets.currentAs(name));
  savingPreset.value = false;
  presetName.value = "";
}

async function removePreset(preset: Preset) {
  await presets.remove(preset.id);
}

// rar 要系统里装了 RARLAB 的 `rar` 才写得出来。没装也不藏起来——
// 藏了用户只会觉得「怎么没有 RAR」，所以做成灰显 + 一句怎么装。
const rarReady = ref(false);
const FORMATS = [
  "7z", "zip", "rar", "tar", "tar.gz", "tar.bz2", "tar.xz", "tar.zst", "lzma", "lz", "br", "lz4",
] as const;

function formatUsable(format: string): boolean {
  return format !== "rar" || rarReady.value;
}

/** 点灰着的 RAR（或套用存了 RAR 的预设）时，把安装办法摆出来 */
async function rarGuide() {
  formatOpen.value = false;
  await openExternalUrl("https://www.rarlab.com/download.htm");
}

const currentFormat = computed(() => prefs.defaultFormat || "zip");

async function chooseFormat(format: string) {
  if (!formatUsable(format)) {
    await rarGuide();
    return;
  }
  formatOpen.value = false;
  await prefs.patch({ defaultFormat: format });
}

async function pickCompress() {
  const files = await pickFiles(t("keka.pick.files"));
  if (files.length) await tasks.compress(files);
}

async function pickExtract() {
  const path = await pickArchive();
  if (path) await tasks.extract(path);
}

/**
 * 进度条只在任务真正跑起来之后才出现。
 *
 * 小包/小文件夹几十毫秒就完事，若照着 running 直接画条，会先闪出一条 0% 的
 * 空条再连同任务一起消失——Keka 那边没有这种闪动。这里用 260ms 的观察窗：
 * 窗口内就跑完的任务，用户只会看到「完成」那一行。
 */
const BAR_DELAY_MS = 260;
const now = ref(Date.now());
let barTimer: number | null = null;

function stopBarTimer() {
  if (barTimer !== null) {
    window.clearInterval(barTimer);
    barTimer = null;
  }
}

watch(
  () => tasks.tasks.some((task) => task.status === "running"),
  (running) => {
    stopBarTimer();
    if (!running) return;
    now.value = Date.now();
    barTimer = window.setInterval(() => {
      now.value = Date.now();
    }, 80);
  },
  { immediate: true },
);

onUnmounted(stopBarTimer);

/** 跑够 260ms 才给条；暂停时条要留着，否则进度信息整块消失 */
function showsBar(task: Task): boolean {
  if (task.status === "paused") return true;
  if (task.status !== "running") return false;
  return now.value - task.startedAt >= BAR_DELAY_MS;
}

function percent(task: Task): number {
  if (task.bytesTotal > 0) {
    return Math.min(100, Math.round((task.bytesDone / task.bytesTotal) * 100));
  }
  if (task.filesTotal > 0) {
    return Math.min(100, Math.round((task.filesDone / task.filesTotal) * 100));
  }
  return task.status === "running" ? 0 : 100;
}

function titleOf(task: Task): string {
  // 批量建包的名字本身就是一句话（「批量建包（3 项）」），不再套「创建 "…"」
  if (task.kind === "create" && task.batchSize) return task.name;
  return task.kind === "create"
    ? t("keka.task.creating", { name: task.name })
    : t("keka.task.extracting", { name: task.name });
}

/** 字节/秒 → 便于一眼读的速率 */
function humanSpeed(bytes: number): string {
  if (!bytes) return "";
  const units = ["B/s", "KB/s", "MB/s", "GB/s"];
  let value = bytes;
  let index = 0;
  while (value >= 1024 && index < units.length - 1) {
    value /= 1024;
    index += 1;
  }
  return `${value < 10 ? value.toFixed(1) : Math.round(value)} ${units[index]}`;
}

/** 剩余秒数 → 「剩 1 分 20 秒」；不足一分钟只报秒 */
function humanEta(seconds: number | null): string {
  if (seconds === null || !Number.isFinite(seconds) || seconds <= 0) return "";
  if (seconds < 60) return t("keka.task.etaSec", { n: Math.max(1, Math.round(seconds)) });
  const minutes = Math.floor(seconds / 60);
  const rest = Math.round(seconds % 60);
  return t("keka.task.etaMin", { m: minutes, s: rest });
}

function speedOf(task: Task): string {
  if (task.status !== "running") return "";
  const parts = [humanSpeed(task.speed), humanEta(task.etaSeconds)].filter(Boolean);
  return parts.join(" · ");
}

function subOf(task: Task): string {
  if (task.status === "queued") return t("keka.task.queued");
  if (task.status === "paused") return t("keka.task.paused");
  if (task.status === "failed") return task.error;
  if (task.status === "cancelled") return t("keka.done.cancelled");
  if (task.status === "done") return task.message;
  const pct = percent(task);
  const file = task.current ? basename(task.current) : "";
  return file ? `${pct}% · ${file}` : `${pct}%`;
}

/** 双击解压任务：开归档浏览窗口看看里面到底有什么 */
function onTaskDouble(task: Task) {
  if (task.kind !== "extract" || task.status === "running") return;
  void openBrowse(task.source);
}

/* ---------- 队列排序：拖拽重排 + 一键插队 ---------- */

const listEl = ref<HTMLElement | null>(null);
let sorting: { id: string; y: number; moved: boolean } | null = null;
let sortSuppressClick = false;

/** 按下排队中的任务：先记位置，移动超过阈值才算拖动，纯点击不受影响 */
function onTaskPointerDown(task: Task, event: PointerEvent) {
  if (event.button !== 0 || task.status !== "queued") return;
  if ((event.target as HTMLElement).closest("button")) return;
  sorting = { id: task.id, y: event.clientY, moved: false };
  // 抓住指针：拖出这一行甚至拖出窗口也不丢事件
  (event.currentTarget as HTMLElement).setPointerCapture?.(event.pointerId);
  window.addEventListener("pointermove", onSortMove);
  window.addEventListener("pointerup", onSortEnd, { once: true });
}

/** 拖动时实时换位：指针跨过某一行中线就把自己挪过去 */
function onSortMove(event: PointerEvent) {
  if (!sorting) return;
  if (!sorting.moved) {
    if (Math.abs(event.clientY - sorting.y) < 4) return;
    sorting.moved = true;
    sortSuppressClick = true;
  }
  const rows = listEl.value?.querySelectorAll<HTMLElement>(".task");
  if (!rows) return;
  let target = rows.length;
  rows.forEach((row, index) => {
    const rect = row.getBoundingClientRect();
    if (event.clientY < rect.top + rect.height / 2) target = Math.min(target, index);
  });
  const from = tasks.tasks.findIndex((task) => task.id === sorting!.id);
  if (from < 0) return;
  // 数组下标 vs 插入位：往下拖时目标位要减一（自己先被摘掉）
  const to = target > from ? target - 1 : target;
  if (to !== from) tasks.move(sorting.id, to);
}

function onSortEnd() {
  window.removeEventListener("pointermove", onSortMove);
  sorting = null;
}

function onTaskClick(task: Task) {
  if (sortSuppressClick) {
    sortSuppressClick = false;
    return;
  }
  if (task.status === "done") void tasks.reveal(task);
}
</script>

<template>
  <section class="keka" :class="{ 'is-dragging': tasks.dragging }">
    <header class="keka-head" data-tauri-drag-region>
      <button
        class="format"
        type="button"
        :aria-expanded="formatOpen"
        :title="t('keka.format.tip')"
        @click.stop="formatOpen = !formatOpen"
      >
        <span class="format-badge" :data-fmt="currentFormat">{{ formatLabel(currentFormat) }}</span>
        <svg class="chev" width="8" height="5" viewBox="0 0 8 5" aria-hidden="true">
          <path d="M1 1l3 3 3-3" fill="none" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" />
        </svg>
      </button>

      <div v-if="formatOpen" class="format-menu" @click.stop>
        <button
          v-for="format in FORMATS"
          :key="format"
          type="button"
          class="format-item"
          :class="{ on: format === currentFormat, off: !formatUsable(format) }"
          :aria-disabled="!formatUsable(format)"
          :title="formatUsable(format) ? '' : t('keka.format.rarHint')"
          @click="chooseFormat(format)"
        >
          <span class="format-badge sm" :data-fmt="format">{{ formatLabel(format) }}</span>
          <span class="format-name">
            {{ formatLabel(format) }}
            <span v-if="!formatUsable(format)" class="format-note">{{ t("keka.format.rarNeeded") }}</span>
          </span>
          <span v-if="format === currentFormat" class="tick">✓</span>
        </button>

        <div class="menu-sep" />

        <div class="menu-label">{{ t("keka.preset.title") }}</div>
        <div v-for="preset in presets.list" :key="preset.id" class="preset-row">
          <button type="button" class="format-item preset" :class="{ on: presets.active(preset) }" @click="applyPreset(preset)">
            <span class="preset-text">
              <span class="preset-name">{{ preset.name }}</span>
              <span class="preset-sub">{{ presetSummary(preset) }}</span>
            </span>
            <span v-if="presets.active(preset)" class="tick">✓</span>
          </button>
          <button type="button" class="preset-del" :title="t('keka.preset.delete')" @click.stop="removePreset(preset)">
            <svg width="8" height="8" viewBox="0 0 8 8" aria-hidden="true">
              <path d="M1 1l6 6M7 1L1 7" fill="none" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" />
            </svg>
          </button>
        </div>

        <form v-if="savingPreset" class="preset-form" @submit.prevent="commitPreset">
          <input
            ref="presetInput"
            v-model="presetName"
            class="preset-input"
            :placeholder="t('keka.preset.name')"
            spellcheck="false"
            @keydown.esc="savingPreset = false"
          />
          <button type="submit" class="preset-ok">{{ t("keka.preset.ok") }}</button>
        </form>
        <button v-else type="button" class="format-item preset-add" @click="beginSavePreset">
          {{ t("keka.preset.save") }}
        </button>
      </div>
    </header>

    <div
      v-if="tasks.tasks.length || tasks.pending.length"
      ref="listEl"
      class="task-list"
      @click="formatOpen = false"
    >
      <article
        v-for="item in tasks.pending"
        :key="`p-${item.id}`"
        class="task resume"
        :title="item.dest"
      >
        <span class="task-icon" data-kind="extract">
          <svg width="16" height="18" viewBox="0 0 16 18" aria-hidden="true">
            <path
              d="M2 2.2c0-.7.5-1.2 1.2-1.2h6.1L14 5.9v9.9c0 .7-.5 1.2-1.2 1.2H3.2c-.7 0-1.2-.5-1.2-1.2z"
              fill="currentColor"
              opacity=".9"
            />
            <path d="M9.2 1v4.6h4.6" fill="none" stroke="#1c1c1e" stroke-width="1" />
            <path d="M8 4v6m0 0L6.2 8.2M8 10l1.8-1.8" fill="none" stroke="#fff" stroke-width="1.2" stroke-linecap="round" />
          </svg>
        </span>

        <div class="task-main">
          <div class="task-row">
            <span class="task-title">{{ t("keka.resume.title", { name: basename(item.source) }) }}</span>
            <button
              type="button"
              class="task-resume"
              @click.stop="tasks.resumePending(item.id)"
            >
              {{ t("keka.resume.action") }}
            </button>
            <button
              type="button"
              class="task-stop"
              :title="t('keka.resume.drop')"
              @click.stop="tasks.forgetPending(item.id)"
            >
              <svg width="13" height="13" viewBox="0 0 13 13" aria-hidden="true">
                <circle cx="6.5" cy="6.5" r="6" fill="none" stroke="currentColor" stroke-width="1" />
                <path d="M4.4 4.4l4.2 4.2M8.6 4.4l-4.2 4.2" stroke="currentColor" stroke-width="1" stroke-linecap="round" />
              </svg>
            </button>
          </div>
          <div class="task-sub">
            {{ item.total ? t("keka.resume.progress", { done: item.done, total: item.total }) : t("keka.resume.done", { done: item.done }) }}
          </div>
        </div>
      </article>

      <article
        v-for="task in tasks.tasks"
        :key="task.id"
        class="task"
        :class="[task.status, { clickable: task.status === 'done' }]"
        :title="task.status === 'done' ? t('keka.task.reveal') : task.dest"
        @pointerdown="onTaskPointerDown(task, $event)"
        @click="onTaskClick(task)"
        @dblclick="onTaskDouble(task)"
      >
        <span class="task-icon" :data-kind="task.kind">
          <svg width="16" height="18" viewBox="0 0 16 18" aria-hidden="true">
            <path
              d="M2 2.2c0-.7.5-1.2 1.2-1.2h6.1L14 5.9v9.9c0 .7-.5 1.2-1.2 1.2H3.2c-.7 0-1.2-.5-1.2-1.2z"
              fill="currentColor"
              opacity=".9"
            />
            <path d="M9.2 1v4.6h4.6" fill="none" stroke="#1c1c1e" stroke-width="1" />
            <path d="M8 9v4m0 0l-1.5-1.6M8 13l1.5-1.6" fill="none" stroke="#fff" stroke-width="1.2" stroke-linecap="round" />
          </svg>
        </span>

        <div class="task-main">
          <div class="task-row">
            <span class="task-title">{{ titleOf(task) }}</span>
            <button
              v-if="task.status === 'queued'"
              type="button"
              class="task-priority"
              :title="t('keka.task.priority')"
              @click.stop="tasks.prioritize(task.id)"
            >
              <svg width="13" height="13" viewBox="0 0 13 13" aria-hidden="true">
                <path d="M6.5 10.5V3.2m0 0L3.4 6.3M6.5 3.2l3.1 3.1" fill="none" stroke="currentColor" stroke-width="1.2" stroke-linecap="round" stroke-linejoin="round" />
              </svg>
            </button>
            <button
              v-if="task.status === 'running' || task.status === 'paused'"
              type="button"
              class="task-pause"
              :title="t(task.status === 'paused' ? 'keka.task.resume' : 'keka.task.pause')"
              @click.stop="tasks.pause(task.id)"
            >
              <svg v-if="task.status === 'paused'" width="13" height="13" viewBox="0 0 13 13" aria-hidden="true">
                <path d="M4.2 3.2l5 3.3-5 3.3z" fill="currentColor" />
              </svg>
              <svg v-else width="13" height="13" viewBox="0 0 13 13" aria-hidden="true">
                <rect x="3.6" y="3.4" width="1.8" height="6.2" rx="0.6" fill="currentColor" />
                <rect x="7.6" y="3.4" width="1.8" height="6.2" rx="0.6" fill="currentColor" />
              </svg>
            </button>
            <button
              v-if="task.status === 'running' || task.status === 'queued' || task.status === 'paused'"
              type="button"
              class="task-stop"
              :title="t('keka.task.cancel')"
              @click.stop="tasks.cancel(task.id)"
            >
              <svg width="13" height="13" viewBox="0 0 13 13" aria-hidden="true">
                <circle cx="6.5" cy="6.5" r="6" fill="none" stroke="currentColor" stroke-width="1" />
                <path d="M4.4 4.4l4.2 4.2M8.6 4.4l-4.2 4.2" stroke="currentColor" stroke-width="1" stroke-linecap="round" />
              </svg>
            </button>
            <span v-if="speedOf(task)" class="task-speed">{{ speedOf(task) }}</span>
            <span v-else-if="task.status === 'done'" class="task-check">✓</span>
          </div>

          <div v-if="showsBar(task)" class="task-bar">
            <i :style="{ width: `${percent(task)}%` }" />
          </div>

          <div class="task-sub" :class="{ bad: task.status === 'failed' }">{{ subOf(task) }}</div>
        </div>
      </article>
    </div>

    <div v-else class="empty">
      <div class="empty-inner">
      <div class="empty-art">
        <svg width="54" height="56" viewBox="0 0 54 56" aria-hidden="true">
          <rect x="3" y="9" width="48" height="44" rx="7" fill="rgb(var(--ink-rgb) / 0.14)" />
          <rect x="3" y="9" width="48" height="9" rx="4.5" fill="rgb(var(--ink-rgb) / 0.22)" />
          <rect x="18" y="3" width="18" height="7" rx="3.5" fill="rgb(var(--ink-rgb) / 0.3)" />
          <path d="M27 25v15m0 0l-5.5-5.5M27 40l5.5-5.5" fill="none" stroke="rgb(var(--ink-rgb) / 0.5)" stroke-width="2.3" stroke-linecap="round" />
        </svg>
      </div>
      <p class="empty-title">{{ t("keka.empty.title") }}</p>
      <p class="empty-hint">{{ t("keka.empty.hint", { format: formatLabel(currentFormat) }) }}</p>
      <div v-if="!prefs.onboarded" class="onboard">
        <div class="onboard-title">{{ t("keka.onboard.title") }}</div>
        <ul class="onboard-list">
          <li>{{ t("keka.onboard.compress") }}</li>
          <li>{{ t("keka.onboard.extract") }}</li>
          <li>{{ t("keka.onboard.open") }}</li>
        </ul>
        <button type="button" class="onboard-ok" @click="dismissOnboard">{{ t("keka.onboard.ok") }}</button>
      </div>
      <div class="empty-actions">
        <button type="button" class="pill" @click="pickCompress">{{ t("keka.empty.compress") }}</button>
        <button type="button" class="pill" @click="pickExtract">{{ t("keka.empty.extract") }}</button>
      </div>
      </div>
    </div>

    <footer class="keka-foot">
      <span class="ver">{{ version ? `v${version}` : "" }}</span>
      <button type="button" class="gear" :title="t('keka.history.title')" @click="historyOpen = !historyOpen">
        <svg width="14" height="14" viewBox="0 0 16 16" aria-hidden="true">
          <circle cx="8" cy="8" r="6.2" fill="none" stroke="currentColor" stroke-width="1.2" />
          <path d="M8 4.6V8l2.4 1.6" fill="none" stroke="currentColor" stroke-width="1.2" stroke-linecap="round" stroke-linejoin="round" />
        </svg>
      </button>
      <button type="button" class="gear" :title="t('keka.settings')" @click="emit('settings')">
        <svg width="14" height="14" viewBox="0 0 16 16" aria-hidden="true">
          <path d="M1.8 5.2h12.4M1.8 10.8h12.4" stroke="currentColor" stroke-width="1.2" stroke-linecap="round" />
          <circle cx="6" cy="5.2" r="1.9" fill="var(--bg-window)" stroke="currentColor" stroke-width="1.2" />
          <circle cx="10.4" cy="10.8" r="1.9" fill="var(--bg-window)" stroke="currentColor" stroke-width="1.2" />
        </svg>
      </button>
    </footer>

    <HistoryDrawer :open="historyOpen" @close="historyOpen = false" />
  </section>
</template>

<style scoped>
.keka {
  position: relative;
  display: flex;
  flex-direction: column;
  height: 100%;
  background: var(--bg-window);
  color: rgb(var(--ink-rgb) / 0.92);
  font-size: 13px;
  overflow: hidden;
  user-select: none;
}

.keka.is-dragging::after {
  content: "";
  position: absolute;
  inset: 6px;
  border: 1.5px dashed rgba(10, 132, 255, 0.75);
  border-radius: 10px;
  background: rgba(10, 132, 255, 0.08);
  pointer-events: none;
}

.keka-head {
  display: flex;
  align-items: center;
  justify-content: flex-end;
  height: 46px;
  padding: 0 12px;
  flex: 0 0 auto;
}

.onboard {
  width: 100%;
  max-width: 268px;
  box-sizing: border-box;
  margin: 14px auto 0;
  padding: 10px 12px;
  border: 1px solid rgb(var(--ink-rgb) / 0.08);
  border-radius: 9px;
  background: rgb(var(--ink-rgb) / 0.035);
  text-align: left;
}

.onboard-title {
  font-size: 11.5px;
  font-weight: 600;
  color: rgb(var(--ink-rgb) / 0.75);
}

.onboard-list {
  margin: 6px 0 8px;
  padding-left: 14px;
  overflow-wrap: anywhere;
  color: rgb(var(--ink-rgb) / 0.6);
  font-size: 11px;
  line-height: 1.65;
}

.onboard-ok {
  height: 22px;
  padding: 0 10px;
  border: 1px solid rgb(var(--ink-rgb) / 0.12);
  border-radius: 6px;
  background: var(--bg-window);
  color: rgb(var(--ink-rgb) / 0.8);
  font-size: 11px;
  cursor: default;
}

.onboard-ok:hover {
  background: rgb(var(--ink-rgb) / 0.08);
}

.format {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  height: 24px;
  padding: 0 8px 0 6px;
  border: 1px solid rgb(var(--ink-rgb) / 0.1);
  border-radius: 6px;
  background: rgb(var(--ink-rgb) / 0.06);
  color: rgb(var(--ink-rgb) / 0.88);
  font-size: 12px;
  cursor: default;
}

.format:hover {
  background: rgb(var(--ink-rgb) / 0.1);
}

.format-badge {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  min-width: 30px;
  height: 16px;
  padding: 0 5px;
  border-radius: 3px;
  background: #5b6470;
  color: #fff;
  font-size: 9px;
  font-weight: 600;
  letter-spacing: 0.02em;
}

.format-badge[data-fmt="7z"] { background: #b0602c; }
.format-badge[data-fmt="zip"] { background: #5c6b7a; }
.format-badge[data-fmt^="tar"] { background: #6a5b8a; }
.format-badge.sm { min-width: 26px; height: 15px; font-size: 8.5px; }
.format-badge[data-fmt^="tar"] { letter-spacing: 0; }

.chev { color: rgb(var(--ink-rgb) / 0.45); }

.format-menu {
  position: absolute;
  top: 42px;
  /* 跟头部的 12px 内边距对齐：窄窗里菜单右缘与格式按钮同一条竖线 */
  right: 12px;
  z-index: 20;
  width: 208px;
  /* 窗口最窄 340pt，再窄也不会顶到左边 */
  max-width: calc(100vw - 24px);
  max-height: calc(100vh - 56px);
  overflow-y: auto;
  padding: 5px;
  border: 1px solid rgb(var(--ink-rgb) / 0.1);
  border-radius: 8px;
  background: var(--bg-elevated);
  box-shadow: var(--shadow-pop);
}

.format-item {
  display: flex;
  align-items: center;
  gap: 7px;
  width: 100%;
  height: 26px;
  padding: 0 6px;
  border: 0;
  border-radius: 5px;
  background: transparent;
  color: rgb(var(--ink-rgb) / 0.9);
  font-size: 12px;
  text-align: left;
  cursor: default;
}

.format-item:hover { background: rgb(var(--ink-rgb) / 0.08); }
.format-item.on { background: rgba(10, 132, 255, 0.22); }
.format-item .tick { margin-left: auto; color: rgb(var(--ink-rgb) / 0.6); }

/* 机器上写不了的格式（RAR 缺 `rar`）：压暗但仍可点，点了给安装办法 */
.format-item.off { color: rgb(var(--ink-rgb) / 0.45); }
.format-item.off .format-badge { opacity: 0.5; }
.format-item.off:hover { background: rgb(var(--ink-rgb) / 0.06); }
.format-note { margin-left: 6px; color: rgb(var(--ink-rgb) / 0.4); font-size: 10.5px; }
.format-name {
  display: flex;
  align-items: baseline;
  gap: 2px;
  min-width: 0;
  /* 窄窗里格式名 + 「需要 rar」必须留在一行，超了用省略号，不能把行高顶开 */
  flex: 1 1 auto;
  white-space: nowrap;
  overflow: hidden;
}

.format-name > span { overflow: hidden; text-overflow: ellipsis; }

/* 预设区：菜单下半截，窄窗口里也要放得下两行文案 */
.menu-sep {
  height: 1px;
  margin: 5px 4px;
  background: rgb(var(--ink-rgb) / 0.1);
}

.menu-label {
  padding: 2px 6px 3px;
  color: rgb(var(--ink-rgb) / 0.4);
  font-size: 10.5px;
}

.preset-row {
  display: flex;
  align-items: center;
  border-radius: 5px;
}

.preset-row:hover { background: rgb(var(--ink-rgb) / 0.08); }

.format-item.preset {
  flex: 1 1 auto;
  height: auto;
  padding: 4px 6px;
  border-radius: 5px;
  min-width: 0;
}

.format-item.preset:hover { background: transparent; }
.format-item.preset.on { background: rgb(10 132 255 / 0.18); }

.preset-text {
  display: flex;
  flex-direction: column;
  min-width: 0;
  gap: 1px;
}

.preset-name,
.preset-sub {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.preset-name { font-size: 12px; }
.preset-sub { color: rgb(var(--ink-rgb) / 0.45); font-size: 10.5px; }

.preset-del {
  flex: 0 0 auto;
  width: 18px;
  height: 18px;
  margin-right: 4px;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  border: 0;
  border-radius: 4px;
  background: transparent;
  color: rgb(var(--ink-rgb) / 0.4);
  cursor: default;
  opacity: 0;
}

.preset-row:hover .preset-del { opacity: 1; }
.preset-del:hover { background: rgb(var(--ink-rgb) / 0.12); color: rgb(var(--ink-rgb) / 0.75); }

.preset-form {
  display: flex;
  gap: 4px;
  padding: 3px 4px 2px;
}

.preset-input {
  flex: 1 1 auto;
  min-width: 0;
  height: 22px;
  padding: 0 6px;
  border: 1px solid rgb(var(--ink-rgb) / 0.14);
  border-radius: 5px;
  background: rgb(var(--ink-rgb) / 0.06);
  color: rgb(var(--ink-rgb) / 0.92);
  font-family: inherit;
  font-size: 12px;
  outline: none;
}

.preset-input:focus { border-color: rgb(10 132 255 / 0.7); }

.preset-ok {
  flex: 0 0 auto;
  height: 22px;
  padding: 0 8px;
  border: 0;
  border-radius: 5px;
  background: rgb(10 132 255 / 0.85);
  color: #fff;
  font-family: inherit;
  font-size: 11.5px;
  cursor: default;
}

.preset-add { color: rgb(var(--ink-rgb) / 0.7); font-size: 11.5px; }

.task-list {
  flex: 1 1 auto;
  min-height: 0;
  overflow-y: auto;
  padding: 0 10px 6px;
}

.task {
  display: flex;
  gap: 9px;
  padding: 8px 8px 9px;
  border-radius: 8px;
}

.task + .task { margin-top: 2px; }
.task:hover { background: rgb(var(--ink-rgb) / 0.04); }
.task.clickable { cursor: pointer; }
.task.queued { cursor: grab; }
.task.queued:active { cursor: grabbing; }

/* 插队只在排队任务上出现，且平时不挡标题 */
.task-priority {
  flex: 0 0 auto;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  padding: 0;
  border: 0;
  background: transparent;
  color: rgb(var(--ink-rgb) / 0.45);
  cursor: default;
  opacity: 0;
}

.task:hover .task-priority { opacity: 1; }
.task-priority:hover { color: rgb(var(--ink-rgb) / 0.8); }

/* 断点续传的行：还没开始跑，给一个实心小按钮，比任务行的图标按钮更好点 */
.task.resume { background: rgb(10 132 255 / 0.06); }
.task.resume:hover { background: rgb(10 132 255 / 0.1); }

.task-resume {
  flex: 0 0 auto;
  height: 20px;
  padding: 0 9px;
  border: 0;
  border-radius: 10px;
  background: rgb(10 132 255 / 0.9);
  color: #fff;
  font-family: inherit;
  font-size: 11.5px;
  line-height: 20px;
  cursor: default;
}

.task-resume:hover { background: rgb(10 132 255 / 1); }

.task-icon {
  flex: 0 0 auto;
  width: 16px;
  margin-top: 1px;
  color: #6f7782;
}

.task-icon[data-kind="create"] { color: #7d8a99; }

.task-main { flex: 1 1 auto; min-width: 0; }

.task-row {
  display: flex;
  align-items: center;
  gap: 6px;
}

.task-title {
  flex: 1 1 auto;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  font-weight: 600;
  font-size: 12.5px;
  color: rgb(var(--ink-rgb) / 0.94);
}

.task-pause,
.task-stop,
.gear {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  border: 0;
  background: transparent;
  color: rgb(var(--ink-rgb) / 0.55);
  cursor: default;
  padding: 0;
}

.task-pause:hover,
.task-stop:hover { color: rgb(var(--ink-rgb) / 0.8); }
.task-check { color: #32d74b; font-size: 11px; }

/* 速率与剩余时间：右对齐的小字，标题被挤到省略号也不换行 */
.task-speed {
  flex: 0 0 auto;
  margin-left: 4px;
  color: rgb(var(--ink-rgb) / 0.45);
  font-size: 10.5px;
  font-variant-numeric: tabular-nums;
  white-space: nowrap;
}

.task-bar {
  height: 3px;
  margin: 5px 0 4px;
  border-radius: 2px;
  background: rgb(var(--ink-rgb) / 0.12);
  overflow: hidden;
}

.task-bar i {
  display: block;
  height: 100%;
  border-radius: 2px;
  background: #0a84ff;
  transition: width 0.18s linear;
}

.task-sub {
  margin-top: 2px;
  font-size: 11px;
  color: rgb(var(--ink-rgb) / 0.42);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.task-sub.bad { color: #ff6961; }

.empty {
  flex: 1 1 auto;
  display: flex;
  /* 内容比窗口高时能滚，而不是被 .keka 的 overflow:hidden 裁掉上下 */
  overflow-y: auto;
  padding: 0 16px;
  text-align: center;
}

.empty-inner {
  /* margin:auto 让内容在有余量时居中、不足时从顶部开始并保留滚动空间 */
  margin: auto;
  display: flex;
  flex-direction: column;
  align-items: center;
  width: 100%;
  padding: 4px 0 14px;
}

.empty-art { margin-bottom: 12px; opacity: 0.9; }

.empty-title {
  margin: 0;
  font-size: 13px;
  font-weight: 600;
  color: rgb(var(--ink-rgb) / 0.88);
}

.empty-hint {
  margin: 6px 0 14px;
  font-size: 11.5px;
  line-height: 1.5;
  color: rgb(var(--ink-rgb) / 0.4);
}

.empty-actions { display: flex; gap: 8px; margin-top: 14px; }

.pill {
  height: 24px;
  padding: 0 12px;
  border: 1px solid rgb(var(--ink-rgb) / 0.12);
  border-radius: 6px;
  background: rgb(var(--ink-rgb) / 0.07);
  color: rgb(var(--ink-rgb) / 0.86);
  font-size: 12px;
  cursor: default;
}

.pill:hover { background: rgb(var(--ink-rgb) / 0.12); }

.keka-foot {
  flex: 0 0 auto;
  display: flex;
  align-items: center;
  gap: 8px;
  height: 24px;
  padding: 0 10px;
  color: rgb(var(--ink-rgb) / 0.38);
  font-size: 10.5px;
}

.ver { margin-right: auto; }
.gear:hover { color: rgb(var(--ink-rgb) / 0.7); }
</style>