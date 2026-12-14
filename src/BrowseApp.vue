<script setup lang="ts">
/**
 * 归档浏览窗口（P7a）：只看、不挑。
 *
 * 主窗口是队列，这里是"打开看看"——列表按需从后端分页取，几十万条目也只
 * 渲染视口里的那几十行。勾选与选择性解压留给 P7b，所以这里没有复选框。
 */
import { computed, nextTick, onMounted, onUnmounted, ref, watch } from "vue";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { archiveProperties, extractArchive, listAllPaths, listArchive, openEntryExternally, pickDirectory, prepareDrag, readArchiveInfo, verifyArchive, type Technical } from "./api";
import ConflictDialog from "./components/ConflictDialog.vue";
import type { ArchiveInfo, Entry, SortField } from "./types";
import { basename, humanSize, ratio } from "./types";
import { t } from "./i18n";
import { usePrefsStore } from "./stores/prefs";

const prefs = usePrefsStore();

const ROW = 28;
const CHUNK = 500;

const win = getCurrentWindow();

const path = ref("");
const info = ref<ArchiveInfo | null>(null);
const total = ref(0);
const error = ref("");
const needsPassword = ref(false);
const password = ref("");
const verifying = ref(false);
const passwordInput = ref<HTMLInputElement | null>(null);

/** 属性面板：点顶部那行摘要展开，技术细节要等展开时才去问 7zz */
const propsOpen = ref(false);
const technical = ref<Technical | null>(null);
const propsLoading = ref(false);

/** 「块大小」只显示最大一块，全部块放在 tooltip 里 */
const blockSizesTip = computed(() => {
  const sizes = technical.value?.blockSizes ?? [];
  if (sizes.length <= 1) return "";
  return sizes.map((size) => humanSize(size)).join(" / ");
});

/** CRC 覆盖：12/12 条；没有 CRC 的格式（如 tar）直接给破折号 */
const crcCoverage = computed(() => {
  const item = technical.value;
  if (!item || !item.entries) return "—";
  if (!item.crcEntries) return "—";
  return t("browse.props.crcN", { done: item.crcEntries, total: item.entries });
});

async function toggleProps() {
  propsOpen.value = !propsOpen.value;
  if (!propsOpen.value || technical.value || propsLoading.value) return;
  propsLoading.value = true;
  try {
    technical.value = await archiveProperties(path.value, password.value || null);
  } catch {
    technical.value = null;
  } finally {
    propsLoading.value = false;
  }
}

const query = ref("");
const sort = ref<SortField>(null);
const desc = ref(false);
const collapsed = ref<string[]>([]);

const scroller = ref<HTMLElement | null>(null);
const viewportH = ref(420);
const scrollTop = ref(0);
const selected = ref(-1);

/** 选中项：文件是完整路径，目录带尾斜杠（后端按前缀带走整棵子树） */
const picked = ref<string[]>([]);
const selecting = ref(false);
const pickedSet = computed(() => new Set(picked.value));
const extracting = ref(false);
const jobId = ref("");
const status = ref("");

const chunks = ref(new Map<number, Entry[]>());
const pending = new Set<number>();
const generation = ref(0);

/** 视口里该画的行区间；多给一行，滚动时不露白 */
const first = computed(() => Math.max(0, Math.floor(scrollTop.value / ROW)));
const last = computed(() =>
  Math.min(total.value, Math.ceil((scrollTop.value + viewportH.value) / ROW) + 1),
);

const rows = computed(() => {
  const out: { index: number; entry: Entry | null }[] = [];
  for (let i = first.value; i < last.value; i += 1) {
    const chunk = chunks.value.get(Math.floor(i / CHUNK));
    out.push({ index: i, entry: chunk?.[i % CHUNK] ?? null });
  }
  return out;
});

function message(err: unknown): string {
  return err instanceof Error ? err.message : String(err);
}

function nameOf(entry: Entry): string {
  const trimmed = entry.path.endsWith("/") ? entry.path.slice(0, -1) : entry.path;
  const idx = trimmed.lastIndexOf("/");
  return idx >= 0 ? trimmed.slice(idx + 1) : trimmed;
}

/** 扁平路径算层级：`src/a.txt` 是第 1 层 */
function depthOf(entry: Entry): number {
  const trimmed = entry.path.endsWith("/") ? entry.path.slice(0, -1) : entry.path;
  return trimmed.split("/").length - 1;
}

function isCollapsed(entry: Entry): boolean {
  return collapsed.value.includes(entry.path);
}

async function fetchChunk(index: number) {
  if (pending.has(index) || chunks.value.has(index)) return;
  const gen = generation.value;
  pending.add(index);
  try {
    const page = await listArchive(
      path.value,
      index * CHUNK,
      CHUNK,
      query.value,
      sort.value,
      desc.value,
      collapsed.value,
      password.value || null,
    );
    if (gen !== generation.value) return;
    total.value = page.total;
    const next = new Map(chunks.value);
    next.set(index, page.entries);
    chunks.value = next;
    ensure();
  } catch (err) {
    if (gen === generation.value) error.value = message(err);
  } finally {
    pending.delete(index);
  }
}

/** 把视口盖到的块都排上队 */
function ensure() {
  const from = Math.floor(first.value / CHUNK);
  const to = Math.floor(Math.max(first.value, last.value - 1) / CHUNK);
  for (let i = from; i <= to; i += 1) void fetchChunk(i);
}

function resetScroll() {
  scrollTop.value = 0;
  if (scroller.value) scroller.value.scrollTop = 0;
  selected.value = -1;
}

/** 有子项的目录才算「能展开」；空目录不该有那个三角 */
const parents = ref(new Set<string>());
const parentsKnown = ref(false);

function normPath(p: string): string {
  return p.endsWith("/") ? p.slice(0, -1) : p;
}

async function loadParents() {
  const gen = generation.value;
  const count = info.value?.entryCount ?? 0;
  if (count === 0 || count > 20000) {
    parentsKnown.value = false;
    parents.value = new Set();
    return;
  }
  try {
    const paths = await listAllPaths(path.value, "", null, false, [], password.value || null);
    if (gen !== generation.value) return;
    const set = new Set<string>();
    for (const item of paths) {
      const trimmed = normPath(item);
      const idx = trimmed.lastIndexOf("/");
      if (idx > 0) set.add(trimmed.slice(0, idx));
    }
    parents.value = set;
    parentsKnown.value = true;
  } catch {
    parentsKnown.value = false;
  }
}

function hasChild(entry: Entry): boolean {
  if (!parentsKnown.value) return true;
  return parents.value.has(normPath(entry.path));
}

async function loadFirstPage() {
  const gen = generation.value;
  const page = await listArchive(
    path.value,
    0,
    CHUNK,
    query.value,
    sort.value,
    desc.value,
    collapsed.value,
    password.value || null,
  );
  if (gen !== generation.value) return;
  total.value = page.total;
  const next = new Map(chunks.value);
  next.set(0, page.entries);
  chunks.value = next;
  ensure();
}

/** 换包 / 换筛选条件：作废在途请求，清块，取第一页 */
async function reload(fresh: boolean) {
  generation.value += 1;
  chunks.value = new Map();
  pending.clear();
  total.value = 0;
  error.value = "";
  if (fresh) {
    info.value = null;
    resetScroll();
  }
  if (!path.value) return;
  try {
    if (fresh) info.value = await readArchiveInfo(path.value, password.value || null);
    if (info.value?.headerEncrypted && !password.value) {
      needsPassword.value = true;
      await nextTick();
      passwordInput.value?.focus();
      return;
    }
    needsPassword.value = false;
    await loadFirstPage();
    void loadParents();
  } catch (err) {
    error.value = message(err);
    if (/密码/.test(error.value)) {
      needsPassword.value = true;
      await nextTick();
      passwordInput.value?.focus();
    }
  }
}

function archiveStem(): string {
  const name = basename(path.value).replace(/\.001$/i, "");
  return name.replace(/\.(tar\.(gz|bz2|xz|zst)|zip|7z|rar|tar|gz|tgz|bz2|xz|zst)$/i, "") || name;
}

async function extractSelected(to?: string) {
  if (!picked.value.length || extracting.value) return;
  const into = path.value.slice(0, path.value.lastIndexOf("/"));
  const dest = to ?? (prefs.extractIntoFolder ? `${into}/${archiveStem()}` : into);
  extracting.value = true;
  status.value = t("browse.extracting", { n: picked.value.length });
  try {
    jobId.value = await extractArchive(
      path.value,
      dest,
      prefs.conflict,
      picked.value,
      password.value || undefined,
    );
  } catch (err) {
    extracting.value = false;
    status.value = message(err);
  }
}

/** 手动校验整包：读一遍全部条目，坏在哪后端会说 */
async function verifyArchiveNow() {
  if (verifying.value) return;
  verifying.value = true;
  status.value = t("browse.verifying");
  try {
    const report = await verifyArchive(path.value, password.value || undefined);
    status.value = t("browse.verifyOk", { size: humanSize(report.bytes) });
  } catch (err) {
    status.value = t("browse.verifyBad", { msg: message(err) });
  } finally {
    verifying.value = false;
  }
}

/** 解压到…：自己挑落点，不再套同名子目录（挑了哪就是哪） */
async function extractTo() {
  if (!picked.value.length || extracting.value) return;
  const target = await pickDirectory(t("browse.pickDest"));
  if (!target) return;
  await extractSelected(target);
}

async function open(target: string) {
  if (!target) return;
  password.value = "";
  collapsed.value = [];
  query.value = "";
  sort.value = null;
  desc.value = false;
  picked.value = [];
  filesCache.clear();
  status.value = "";
  path.value = target;
  propsOpen.value = false;
  technical.value = null;
  void win.setTitle(`Plico — ${basename(target)}`);
  await reload(true);
}

function unlock() {
  if (!password.value) return;
  void reload(true);
}

/** 某行复选框的状态：勾满 / 半勾（目录下只选了一部分）/ 空 */
function pickState(entry: Entry | null): "on" | "part" | "off" {
  if (!entry) return "off";
  if (pickedSet.value.has(entry.path)) return "on";
  // 目录前缀不带尾斜杠，比较时要按路径边界判，否则 src 会把 src2 也算进去
  const covered = picked.value.some(
    (path) => entry.path === path || entry.path.startsWith(`${path}/`),
  );
  if (covered) return "on";
  if (entry.isDir && picked.value.some((path) => path.startsWith(`${entry.path}/`))) {
    return "part";
  }
  return "off";
}

/** 拉某个目录下的全部条目路径：把"整选目录"展开成具体文件要用 */
async function listUnder(dir: string): Promise<string[]> {
  const out: string[] = [];
  const limit = 1000;
  for (let offset = 0; ; offset += limit) {
    const page = await listArchive(
      path.value,
      offset,
      limit,
      dir,
      null,
      false,
      [],
      password.value || null,
    );
    if (page.entries.length === 0) break;
    for (const entry of page.entries) {
      if (entry.path !== dir && entry.path.startsWith(dir)) out.push(entry.path);
    }
    if (offset + limit >= page.total) break;
  }
  return out;
}

/** 某个目录下的文件路径（缓存住：同一份归档反复勾选不用重复问后端） */
const filesCache = new Map<string, string[]>();

async function filesUnder(dir: string): Promise<string[]> {
  const cached = filesCache.get(dir);
  if (cached) return cached;
  const prefix = `${dir}/`;
  const out: string[] = [];
  const limit = 1000;
  for (let offset = 0; ; offset += limit) {
    const page = await listArchive(
      path.value,
      offset,
      limit,
      prefix,
      null,
      false,
      [],
      password.value || null,
    );
    if (page.entries.length === 0) break;
    for (const entry of page.entries) {
      if (!entry.isDir && entry.path.startsWith(prefix)) out.push(entry.path);
    }
    if (offset + limit >= page.total) break;
  }
  filesCache.set(dir, out);
  return out;
}

/** 这个文件是否已被选中（显式勾选，或落在某个整选目录下） */
function isPicked(target: string): boolean {
  if (pickedSet.value.has(target)) return true;
  return picked.value.some((item) => target.startsWith(`${item}/`));
}

function ancestorDirs(target: string): string[] {
  const out: string[] = [];
  let cut = target.lastIndexOf("/");
  while (cut > 0) {
    out.push(target.slice(0, cut));
    cut = target.lastIndexOf("/", cut - 1);
  }
  return out.reverse();
}

/**
 * 逐条把某个目录的子项全勾上之后，把这一堆具体路径收成一个目录前缀。
 * 从浅到深处理：上层目录先收掉，下层的自然被覆盖，不用再展开一遍。
 */
async function collapseSatisfied(dirs: string[]) {
  for (const dir of dirs) {
    if (picked.value.includes(dir)) continue;
    if (picked.value.some((item) => dir.startsWith(`${item}/`))) continue;
    const files = await filesUnder(dir);
    if (files.length === 0) continue;
    if (!files.every((file) => isPicked(file))) continue;
    picked.value = [
      ...picked.value.filter((item) => item !== dir && !item.startsWith(`${dir}/`)),
      dir,
    ];
  }
}

/** 全选：把当前视图（含筛选、折叠）里的文件一次勾上 */
async function selectAll() {
  if (!total.value || selecting.value) return;
  selecting.value = true;
  try {
    const paths = await listAllPaths(
      path.value,
      query.value,
      sort.value,
      desc.value,
      collapsed.value,
      password.value || null,
    );
    picked.value = paths;
    // 整目录都选中了就收回成前缀，否则目录行会一直显示半勾
    const dirs = new Set<string>();
    for (const file of paths) {
      for (const dir of ancestorDirs(file)) dirs.add(dir);
    }
    await collapseSatisfied(
      [...dirs].sort((a, b) => a.split("/").length - b.split("/").length),
    );
  } catch (err) {
    status.value = err instanceof Error ? err.message : String(err);
  } finally {
    selecting.value = false;
  }
}

function clearSelection() {
  picked.value = [];
}

/** 取消父目录的时候要先把它的子项摊平，否则没法"少要一个" */
async function expandExcept(dir: string, skip: string) {
  const kids = await listUnder(dir);
  picked.value = [
    ...picked.value.filter((item) => item !== dir && !item.startsWith(dir)),
    ...kids.filter((item) => item !== skip && item !== dir),
  ];
}

async function toggleEntry(entry: Entry) {
  const target = entry.path;
  if (pickedSet.value.has(target)) {
    picked.value = picked.value.filter((item) => item !== target && !item.startsWith(target));
    return;
  }
  // 落在已整选的目录里：把目录摊平成具体项，再摘掉这一个
  const parent = picked.value.find((item) => item !== target && target.startsWith(item));
  if (parent) {
    await expandExcept(parent, target);
    return;
  }
  if (entry.isDir) {
    // 整选目录：把已经单独点过的子项收进来，只留一个前缀
    picked.value = [...picked.value.filter((item) => !item.startsWith(target)), target];
    return;
  }
  picked.value = [...picked.value, target];
  // 一个目录里的文件被逐条勾满时，自动转成勾整个目录
  await collapseSatisfied(ancestorDirs(target));
}

const destName = computed(() => (prefs.extractIntoFolder ? `${archiveStem()}/` : ""));

function toggleDir(entry: Entry) {
  if (!entry.isDir) return;
  const next = collapsed.value.includes(entry.path)
    ? collapsed.value.filter((item) => item !== entry.path)
    : [...collapsed.value, entry.path];
  collapsed.value = next;
  resetScroll();
  void reload(false);
}

function chooseSort(field: Exclude<SortField, null>) {
  if (sort.value === field) desc.value = !desc.value;
  else {
    sort.value = field;
    desc.value = false;
  }
}

function onRowClick(index: number) {
  if (suppressClick) {
    suppressClick = false;
    return;
  }
  selected.value = index;
}

/* 条目拖到访达：按下后移动超过阈值才起拖，纯点击不受影响 */
let dragStart: { x: number; y: number; index: number } | null = null;
let suppressClick = false;
let dragging = false;

/** 拖拽时给系统看的小图标：一张纸的文件形状，画在 canvas 上取 PNG。 */
function dragIcon(): string {
  const c = document.createElement("canvas");
  c.width = 64;
  c.height = 64;
  const g = c.getContext("2d");
  if (!g) return "";
  g.scale(2, 2);
  g.beginPath();
  g.moveTo(9, 2);
  g.lineTo(21, 2);
  g.lineTo(28, 9);
  g.lineTo(28, 30);
  g.lineTo(9, 30);
  g.closePath();
  g.fillStyle = "rgba(255,255,255,0.94)";
  g.fill();
  g.strokeStyle = "rgba(0,0,0,0.28)";
  g.lineWidth = 1;
  g.stroke();
  g.beginPath();
  g.moveTo(21, 2);
  g.lineTo(21, 9);
  g.lineTo(28, 9);
  g.stroke();
  return c.toDataURL("image/png");
}

function onRowPointerDown(row: { index: number; entry: Entry | null }, event: PointerEvent) {
  if (event.button !== 0 || !row.entry) return;
  dragStart = { x: event.clientX, y: event.clientY, index: row.index };
  dragging = false;
  window.addEventListener("pointermove", onDragMove);
  window.addEventListener("pointerup", onDragEnd, { once: true });
}

function onDragEnd() {
  dragStart = null;
  window.removeEventListener("pointermove", onDragMove);
}

function onDragMove(event: PointerEvent) {
  if (!dragStart || dragging) return;
  if (Math.hypot(event.clientX - dragStart.x, event.clientY - dragStart.y) < 5) return;
  const row = rows.value.find((r) => r.index === dragStart!.index);
  const entry = row?.entry;
  if (!entry) return;
  dragging = true;
  suppressClick = true;
  window.removeEventListener("pointermove", onDragMove);
  void startEntryDrag(entry);
}

async function startEntryDrag(entry: Entry) {
  const list = picked.value.includes(entry.path) ? picked.value : [entry.path];
  try {
    const items = await prepareDrag(path.value, list, password.value || null);
    const paths = items.map((i) => i.path);
    if (!paths.length) return;
    const drag = (window as any).__TAURI__?.drag;
    if (!drag?.startDrag) {
      error.value = t("browse.dragUnavailable");
      return;
    }
    await drag.startDrag({ item: paths, icon: dragIcon() });
  } catch (err) {
    error.value = message(err);
  }
}

async function onRowDouble(row: { index: number; entry: Entry | null }) {
  const entry = row.entry;
  if (!entry) return;
  if (entry.isDir) {
    toggleDir(entry);
    return;
  }
  try {
    await openEntryExternally(path.value, entry.path, password.value || null);
  } catch (err) {
    error.value = message(err);
  }
}

function onScroll() {
  const el = scroller.value;
  if (!el) return;
  scrollTop.value = el.scrollTop;
  ensure();
}

function scrollToIndex(index: number) {
  const el = scroller.value;
  if (!el) return;
  const top = index * ROW;
  if (top < el.scrollTop) el.scrollTop = top;
  else if (top + ROW > el.scrollTop + viewportH.value) el.scrollTop = top + ROW - viewportH.value;
}

function move(delta: number) {
  if (total.value === 0) return;
  const next = Math.min(total.value - 1, Math.max(0, (selected.value < 0 ? 0 : selected.value) + delta));
  selected.value = next;
  scrollToIndex(next);
}

async function onKeydown(event: KeyboardEvent) {
  if (event.key === "Escape") {
    if (propsOpen.value) {
      propsOpen.value = false;
      return;
    }
    if (query.value) {
      query.value = "";
      return;
    }
    void win.close();
    return;
  }
  if (event.key === "f" && (event.metaKey || event.ctrlKey)) {
    event.preventDefault();
    document.querySelector<HTMLInputElement>(".filter")?.focus();
    return;
  }
  if (event.key === "ArrowDown" || event.key === "ArrowUp") {
    event.preventDefault();
    move(event.key === "ArrowDown" ? 1 : -1);
    return;
  }
  if (event.key === "Home" || event.key === "End") {
    event.preventDefault();
    move(event.key === "Home" ? -total.value : total.value);
    return;
  }
  if (event.key === " ") {
    const entry = chunks.value.get(Math.floor(selected.value / CHUNK))?.[selected.value % CHUNK];
    if (entry) {
      event.preventDefault();
      void toggleEntry(entry);
    }
    return;
  }
  if (event.key === "Return") {
    const entry = chunks.value.get(Math.floor(selected.value / CHUNK))?.[selected.value % CHUNK];
    if (entry) await onRowDouble({ index: selected.value, entry });
  }
}

let filterTimer = 0;
watch(query, () => {
  window.clearTimeout(filterTimer);
  filterTimer = window.setTimeout(() => {
    resetScroll();
    void reload(false);
  }, 180);
});

watch([sort, desc], () => {
  resetScroll();
  void reload(false);
});

let offs: Array<() => void> = [];

onMounted(async () => {
  void prefs.load();
  window.addEventListener("keydown", onKeydown);
  const measure = () => {
    const el = scroller.value;
    if (el) viewportH.value = el.clientHeight;
    ensure();
  };
  measure();
  window.addEventListener("resize", measure);

  offs.push(await listen<string>("browse://open", (event) => void open(event.payload)));
  offs.push(
    await listen<{ jobId: string; filesDone: number; filesTotal: number; bytesDone: number; bytesTotal: number }>(
      "job://progress",
      (event) => {
        if (event.payload.jobId !== jobId.value) return;
        const total = event.payload.filesTotal;
        status.value = total
          ? `${event.payload.filesDone}/${total}`
          : t("browse.extracting", { n: picked.value.length });
      },
    ),
  );
  offs.push(
    await listen<{ jobId: string; files: number }>("job://done", (event) => {
      if (event.payload.jobId !== jobId.value) return;
      extracting.value = false;
      status.value = destName.value
        ? t("browse.extracted", { n: event.payload.files, dest: destName.value })
        : t("browse.extractedFlat", { n: event.payload.files });
      picked.value = [];
    }),
  );
  offs.push(
    await listen<{ jobId: string; message: string }>("job://error", (event) => {
      if (event.payload.jobId !== jobId.value) return;
      extracting.value = false;
      status.value = event.payload.message;
    }),
  );

  const pendingPath = await invoke<string | null>("take_pending_open").catch(() => null);
  if (pendingPath) await open(pendingPath);
});

onUnmounted(() => {
  window.removeEventListener("keydown", onKeydown);
  window.clearTimeout(filterTimer);
  offs.forEach((off) => off());
  offs = [];
});

const header = computed(() => {
  if (!info.value) return "";
  const parts = [info.value.format, t("browse.count", { n: info.value.entryCount })];
  if (info.value.totalSize) parts.push(humanSize(info.value.totalSize));
  if (info.value.totalSize && info.value.totalCompressed) {
    parts.push(t("browse.ratio", { n: ratio(info.value).toFixed(2) }));
  }
  return parts.join(" · ");
});
</script>

<template>
  <div class="browse">
    <header class="head" data-tauri-drag-region>
      <div class="head-main">
        <div class="file" :title="path">{{ basename(path) || "Plico" }}</div>
        <button
          type="button"
          class="meta"
          :class="{ on: propsOpen }"
          :disabled="!info"
          :title="t('browse.props.tip')"
          @click="toggleProps"
        >
          <span>{{ header }}</span>
          <svg width="7" height="4" viewBox="0 0 8 5" aria-hidden="true">
            <path d="M1 1l3 3 3-3" fill="none" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" />
          </svg>
        </button>
      </div>
      <input
        v-model="query"
        class="filter"
        type="search"
        spellcheck="false"
        :placeholder="t('browse.filter')"
      />
    </header>

    <div v-if="propsOpen && info" class="props" @click.stop>
      <div class="prop">
        <span class="k">{{ t("browse.props.format") }}</span>
        <span class="v">{{ info.format }}</span>
      </div>
      <div class="prop">
        <span class="k">{{ t("browse.props.entries") }}</span>
        <span class="v">{{ info.entryCount }}</span>
      </div>
      <div class="prop">
        <span class="k">{{ t("browse.props.size") }}</span>
        <span class="v">{{ humanSize(info.totalSize) }}</span>
      </div>
      <div class="prop">
        <span class="k">{{ t("browse.props.packed") }}</span>
        <span class="v">{{ info.totalCompressed ? humanSize(info.totalCompressed) : "—" }}</span>
      </div>
      <div class="prop">
        <span class="k">{{ t("browse.props.ratio") }}</span>
        <span class="v">{{ info.totalCompressed ? `${ratio(info).toFixed(2)}×` : "—" }}</span>
      </div>
      <div class="prop">
        <span class="k">{{ t("browse.props.encrypted") }}</span>
        <span class="v">{{ info.encrypted ? t("browse.props.yes") : t("browse.props.no") }}</span>
      </div>
      <div class="prop">
        <span class="k">{{ t("browse.props.volumes") }}</span>
        <span class="v">{{ technical ? t("browse.props.volumesN", { n: technical.volumes }) : "…" }}</span>
      </div>
      <div class="prop">
        <span class="k">{{ t("browse.props.method") }}</span>
        <span class="v">{{ technical?.method || technical?.entryMethod || "…" }}</span>
      </div>
      <div class="prop">
        <span class="k">{{ t("browse.props.dictionary") }}</span>
        <span class="v">{{ technical?.dictionary ? humanSize(technical.dictionary) : "—" }}</span>
      </div>
      <div class="prop">
        <span class="k">{{ t("browse.props.solid") }}</span>
        <span class="v">
          {{ technical?.solid === null || technical?.solid === undefined ? "—" : technical.solid ? t("browse.props.yes") : t("browse.props.no") }}
        </span>
      </div>
      <div class="prop">
        <span class="k">{{ t("browse.props.blocks") }}</span>
        <span class="v">{{ technical?.blocks ?? "—" }}</span>
      </div>
      <div class="prop">
        <span class="k">{{ t("browse.props.blockSize") }}</span>
        <span class="v" :title="blockSizesTip">{{ technical?.blockSize ? humanSize(technical.blockSize) : "—" }}</span>
      </div>
      <div class="prop">
        <span class="k">{{ t("browse.props.disk") }}</span>
        <span class="v">{{ technical ? humanSize(technical.diskBytes) : "…" }}</span>
      </div>
      <div class="prop">
        <span class="k">{{ t("browse.props.crcCoverage") }}</span>
        <span class="v">{{ crcCoverage }}</span>
      </div>
      <div class="prop">
        <span class="k">{{ t("browse.props.crc") }}</span>
        <span class="v mono">{{ technical?.firstCrc || "—" }}</span>
      </div>
    </div>

    <div class="cols">
      <span class="pick-pad" />
      <button class="col name" @click="chooseSort('name')">
        {{ t("app.column.name") }}
        <span v-if="sort === 'name'" class="tick">{{ desc ? "▼" : "▲" }}</span>
      </button>
      <button class="col size" @click="chooseSort('size')">
        {{ t("app.column.size") }}
        <span v-if="sort === 'size'" class="tick">{{ desc ? "▼" : "▲" }}</span>
      </button>
      <button class="col packed" @click="chooseSort('compressed')">
        {{ t("app.column.compressed") }}
        <span v-if="sort === 'compressed'" class="tick">{{ desc ? "▼" : "▲" }}</span>
      </button>
      <div class="col time">{{ t("app.column.modified") }}</div>
    </div>

    <div ref="scroller" class="scroller" @scroll.passive="onScroll">
      <div class="canvas" :style="{ height: `${total * ROW}px` }">
        <div
          v-for="row in rows"
          :key="row.index"
          class="row"
          :class="{ on: row.index === selected, dir: row.entry?.isDir }"
          :style="{ transform: `translateY(${row.index * ROW}px)` }"
          @pointerdown="onRowPointerDown(row, $event)"
          @click="onRowClick(row.index)"
          @dblclick="onRowDouble(row)"
        >
          <button
            class="pick"
            :class="pickState(row.entry)"
            :disabled="!row.entry"
            @click.stop="row.entry && toggleEntry(row.entry)"
          >
            <svg v-if="pickState(row.entry) === 'on'" viewBox="0 0 12 12" aria-hidden="true">
              <path
                d="M2.75 6.2 5 8.45 9.25 3.9"
                fill="none"
                stroke="currentColor"
                stroke-width="1.8"
                stroke-linecap="round"
                stroke-linejoin="round"
              />
            </svg>
            <span v-else-if="pickState(row.entry) === 'part'" class="dash" />
          </button>
          <div class="cell name" :style="{ paddingLeft: `${(row.entry ? depthOf(row.entry) * 16 : 0)}px` }">
            <svg
              v-if="row.entry?.isDir && hasChild(row.entry)"
              class="chev"
              :class="{ closed: isCollapsed(row.entry) }"
              viewBox="0 0 12 12"
              aria-hidden="true"
            >
              <path
                d="M2.75 4.5 6 7.75 9.25 4.5"
                fill="none"
                stroke="currentColor"
                stroke-width="1.7"
                stroke-linecap="round"
                stroke-linejoin="round"
              />
            </svg>
            <span v-else class="chev placeholder" />
            <span class="label">{{ row.entry ? nameOf(row.entry) : "" }}</span>
          </div>
          <div class="cell size">{{ row.entry && !row.entry.isDir ? humanSize(row.entry.size) : "" }}</div>
          <div class="cell packed">
            {{ row.entry && !row.entry.isDir && row.entry.compressed ? humanSize(row.entry.compressed) : "" }}
          </div>
          <div class="cell time">{{ row.entry?.mtime ? new Date(row.entry.mtime * 1000).toLocaleString() : "" }}</div>
        </div>
      </div>

      <div v-if="needsPassword" class="overlay">
        <p class="lock-text">{{ t("browse.locked") }}</p>
        <div class="lock-row">
          <input
            ref="passwordInput"
            v-model="password"
            class="lock-input"
            type="password"
            :placeholder="t('browse.password')"
            @keydown.enter="unlock"
          />
          <button class="lock-btn" @click="unlock">{{ t("browse.unlock") }}</button>
        </div>
        <p v-if="error" class="lock-error">{{ error }}</p>
      </div>

      <div v-else-if="error" class="overlay">
        <p class="lock-text">{{ t("browse.error") }}</p>
        <p class="lock-error">{{ error }}</p>
      </div>

      <div v-else-if="!total && !needsPassword" class="overlay">
        <p class="lock-text">{{ t("browse.empty") }}</p>
      </div>
    </div>

    <footer class="foot">
      <span class="foot-hint">{{ status || t("browse.hint") }}</span>
      <div class="foot-right">
        <template v-if="total">
          <button v-if="picked.length" class="ghost" type="button" @click="clearSelection">
            {{ t("browse.clearSelection") }}
          </button>
          <button v-else class="ghost" type="button" :disabled="selecting" @click="selectAll">
            {{ t("browse.selectAll") }}
          </button>
        </template>
        <span v-if="picked.length" class="picked">{{ t("browse.selected", { n: picked.length }) }}</span>
        <button v-if="picked.length" class="extract" :disabled="extracting" @click="extractSelected()">
          {{ t("browse.extractSelected") }}
        </button>
        <button v-if="picked.length" class="extract ghost" :disabled="extracting" @click="extractTo">
          {{ t("browse.extractTo") }}
        </button>
        <button v-else-if="total" class="extract ghost" :disabled="verifying" @click="verifyArchiveNow">
          {{ t("browse.verify") }}
        </button>
        <span v-if="total && !picked.length" class="count">{{ t("browse.count", { n: total }) }}</span>
      </div>
    </footer>

    <ConflictDialog />
  </div>
</template>

<style scoped>
.browse {
  display: flex;
  flex-direction: column;
  height: 100%;
  background: var(--bg-window);
  color: rgb(var(--ink-rgb) / 0.92);
  font-size: 13px;
  user-select: none;
  overflow: hidden;
}

.head {
  display: flex;
  align-items: center;
  gap: 12px;
  flex: 0 0 auto;
  height: 54px;
  padding: 0 14px 0 84px;
}

.head-main {
  min-width: 0;
  flex: 1;
}

.file {
  font-size: 13px;
  font-weight: 600;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}

.meta {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  margin-top: 1px;
  padding: 1px 4px 1px 0;
  border: 0;
  border-radius: 4px;
  background: transparent;
  color: rgb(var(--ink-rgb) / 0.45);
  font-size: 11px;
  cursor: default;
}

.meta:hover:not(:disabled) {
  color: rgb(var(--ink-rgb) / 0.7);
}

.meta.on {
  color: rgb(var(--ink-rgb) / 0.8);
}

.meta svg {
  transition: transform 0.15s ease;
}

.meta.on svg {
  transform: rotate(180deg);
}

.props {
  display: grid;
  grid-template-columns: repeat(auto-fill, minmax(180px, 1fr));
  gap: 2px 18px;
  flex: 0 0 auto;
  margin: 0 14px 8px;
  padding: 10px 12px;
  border: 1px solid rgb(var(--ink-rgb) / 0.08);
  border-radius: 8px;
  background: rgb(var(--ink-rgb) / 0.035);
}

.prop {
  display: flex;
  align-items: baseline;
  justify-content: space-between;
  gap: 10px;
  height: 20px;
  font-size: 11.5px;
}

.prop .k {
  color: rgb(var(--ink-rgb) / 0.45);
  white-space: nowrap;
}

.prop .v {
  min-width: 0;
  color: rgb(var(--ink-rgb) / 0.88);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.prop .v.mono {
  font-family: ui-monospace, SFMono-Regular, Menlo, monospace;
  font-size: 11px;
}

.filter {
  flex: 0 0 auto;
  width: 168px;
  height: 24px;
  padding: 0 8px;
  border: 1px solid rgb(var(--ink-rgb) / 0.1);
  border-radius: 6px;
  background: rgb(var(--ink-rgb) / 0.06);
  color: inherit;
  font-size: 12px;
  outline: none;
}

.filter:focus {
  border-color: rgba(10, 132, 255, 0.65);
  background: rgba(10, 132, 255, 0.1);
}

.filter::placeholder {
  color: rgb(var(--ink-rgb) / 0.35);
}

.pick-pad {
  width: 22px;
  flex: 0 0 22px;
}

.pick {
  width: 22px;
  flex: 0 0 22px;
  height: 22px;
  padding: 0;
  border: 0;
  background: transparent;
  color: #fff;
  cursor: default;
  display: flex;
  align-items: center;
  justify-content: center;
}

.pick svg {
  width: 14px;
  height: 14px;
}

.pick::before {
  content: "";
  width: 13px;
  height: 13px;
  border: 1.2px solid rgb(var(--ink-rgb) / 0.32);
  border-radius: 3.5px;
  background: rgb(var(--ink-rgb) / 0.04);
  transition: background 0.1s ease, border-color 0.1s ease;
}

.pick:hover::before {
  border-color: rgb(var(--ink-rgb) / 0.55);
}

.pick.on,
.pick.part {
  position: relative;
}

.pick.on::before,
.pick.part::before {
  border-color: #0a84ff;
  background: #0a84ff;
}

.pick svg,
.pick .dash {
  position: absolute;
}

.pick .dash {
  width: 7px;
  height: 1.8px;
  border-radius: 1px;
  background: #fff;
}

.cols {
  display: flex;
  align-items: center;
  flex: 0 0 auto;
  height: 22px;
  padding: 0 14px;
  color: rgb(var(--ink-rgb) / 0.42);
  font-size: 11px;
}

.col {
  height: 22px;
  padding: 0;
  border: 0;
  background: transparent;
  color: inherit;
  font: inherit;
  text-align: left;
  cursor: default;
}

.cols .name {
  flex: 1;
  min-width: 0;
}

.cols .size {
  width: 84px;
  text-align: right;
}

.cols .packed {
  width: 84px;
  text-align: right;
}

.cols .time {
  width: 148px;
  text-align: right;
}

.tick {
  margin-left: 3px;
  font-size: 8px;
  color: rgb(var(--ink-rgb) / 0.6);
}

.scroller {
  position: relative;
  flex: 1;
  overflow-y: auto;
  overflow-x: hidden;
}

.canvas {
  position: relative;
  width: 100%;
}

.row {
  /* 全局 styles.css 里 `.row` 是浅色主题的，这里要压回来 */
  color: inherit;
  -webkit-user-drag: none;
  position: absolute;
  top: 0;
  left: 0;
  right: 0;
  display: flex;
  align-items: center;
  height: 28px;
  padding: 0 14px;
  border-radius: 4px;
  cursor: default;
}

.row:hover {
  background: rgb(var(--ink-rgb) / 0.04);
}

.row.on {
  background: rgba(10, 132, 255, 0.22);
}

.cell {
  min-width: 0;
  overflow: hidden;
  white-space: nowrap;
  text-overflow: ellipsis;
  font-size: 12px;
}

.row .name {
  flex: 1;
  display: flex;
  align-items: center;
  gap: 4px;
}

.row .size,
.row .packed {
  width: 84px;
  text-align: right;
  color: rgb(var(--ink-rgb) / 0.62);
}

.row .time {
  width: 148px;
  text-align: right;
  color: rgb(var(--ink-rgb) / 0.42);
  font-size: 11px;
}

.chev {
  width: 14px;
  height: 14px;
  flex: 0 0 14px;
  color: rgb(var(--ink-rgb) / 0.58);
  transition: transform 0.12s ease;
}

.chev.closed {
  transform: rotate(-90deg);
}

.chev.placeholder {
  visibility: hidden;
}

.label {
  overflow: hidden;
  text-overflow: ellipsis;
}

.overlay {
  position: absolute;
  inset: 0;
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: 10px;
  padding: 0 32px;
  text-align: center;
  background: rgba(35, 35, 38, 0.9);
}

.lock-text {
  margin: 0;
  color: rgb(var(--ink-rgb) / 0.6);
  font-size: 12px;
}

.lock-row {
  display: flex;
  gap: 8px;
}

.lock-input {
  width: 180px;
  height: 26px;
  padding: 0 8px;
  border: 1px solid rgb(var(--ink-rgb) / 0.12);
  border-radius: 6px;
  background: rgba(0, 0, 0, 0.35);
  color: inherit;
  font-size: 12px;
  outline: none;
}

.lock-input:focus {
  border-color: rgba(10, 132, 255, 0.65);
}

.lock-btn {
  height: 26px;
  padding: 0 12px;
  border: 0;
  border-radius: 6px;
  background: #0a84ff;
  color: #fff;
  font-size: 12px;
  cursor: default;
}

.lock-error {
  margin: 0;
  color: #ff6b6b;
  font-size: 11px;
}

.foot {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  flex: 0 0 auto;
  height: 28px;
  padding: 0 14px;
  border-top: 1px solid rgb(var(--ink-rgb) / 0.06);
  color: rgb(var(--ink-rgb) / 0.36);
  font-size: 11px;
}

.foot-hint {
  overflow: hidden;
  white-space: nowrap;
  text-overflow: ellipsis;
}

.foot-right {
  display: flex;
  align-items: center;
  gap: 10px;
  flex: 0 0 auto;
}

.picked {
  color: rgb(var(--ink-rgb) / 0.62);
}

.extract {
  height: 20px;
  padding: 0 9px;
  border: 0;
  border-radius: 5px;
  background: #0a84ff;
  color: #fff;
  font-size: 11px;
  cursor: default;
}

.ghost {
  height: 20px;
  padding: 0 8px;
  margin-right: 6px;
  border: 1px solid rgb(var(--ink-rgb) / 0.14);
  border-radius: 5px;
  background: transparent;
  color: rgb(var(--ink-rgb) / 0.72);
  font-size: 11px;
  cursor: default;
}

.ghost:hover { background: rgb(var(--ink-rgb) / 0.08); }
.ghost:disabled { opacity: 0.45; }

.extract:disabled {
  background: rgba(10, 132, 255, 0.45);
}

::-webkit-scrollbar {
  width: 10px;
}

::-webkit-scrollbar-thumb {
  border: 3px solid transparent;
  border-radius: 6px;
  background-clip: content-box;
  background-color: rgb(var(--ink-rgb) / 0.22);
}
</style>