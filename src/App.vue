<script setup lang="ts">
import { computed, nextTick, onMounted, onUnmounted, ref, watch } from "vue";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { LogicalSize } from "@tauri-apps/api/dpi";
import { listen } from "@tauri-apps/api/event";
import { invoke } from "@tauri-apps/api/core";
import { useArchiveStore } from "./stores/archive";
import {
  archiveNeighbor,
  copyToClipboard,
  newWindow,
  prepareDrag,
  openEntryExternally,
  pickArchive,
  pickDirectory,
  revealInFinder,
} from "./api";
import CreateDialog from "./components/CreateDialog.vue";
import HomeView from "./components/HomeView.vue";
import PasswordDialog from "./components/PasswordDialog.vue";
import SettingsDialog from "./components/SettingsDialog.vue";
import UpdateDialog from "./components/UpdateDialog.vue";
import { usePrefsStore } from "./stores/prefs";
import { t, tError } from "./i18n";
import { basename, humanSize, ratio, relativeTime } from "./types";
import type { DragItem, Entry } from "./types";

const store = useArchiveStore();
const prefs = usePrefsStore();
/** 设置面板：⌘, 打开，和压缩面板一样是 sheet */
const settingsOpen = ref(false);

/** 行高与列表滚动位置：条目过万时只渲染视口内的行。 */
const ROW_HEIGHT = 28;
const listBody = ref<HTMLElement | null>(null);
const scrollTop = ref(0);
const viewportHeight = ref(600);
const searchText = ref("");
/** 压缩面板是否打开 */
const createOpen = ref(false);
const createDialog = ref<InstanceType<typeof CreateDialog> | null>(null);
const homeView = ref<InstanceType<typeof HomeView> | null>(null);

const totalHeight = computed(() => store.entryCount * ROW_HEIGHT);

/** 图片预览的缩放/平移：滚轮缩放、拖动平移、双击在 1x 与 2x 间切 */
const zoom = ref(1);
const panX = ref(0);
const panY = ref(0);

function resetZoom() {
  zoom.value = 1;
  panX.value = 0;
  panY.value = 0;
}

function zoomBy(factor: number) {
  zoom.value = Math.min(8, Math.max(0.15, zoom.value * factor));
  if (zoom.value === 1) {
    panX.value = 0;
    panY.value = 0;
  }
}

function onPreviewWheel(event: WheelEvent) {
  if (store.preview?.kind !== "image") return;
  event.preventDefault();
  zoomBy(event.deltaY < 0 ? 1.12 : 1 / 1.12);
}

let panStart: { x: number; y: number; px: number; py: number } | null = null;

function startPan(event: MouseEvent) {
  if (store.preview?.kind !== "image" || zoom.value <= 1) return;
  event.preventDefault();
  panStart = { x: event.clientX, y: event.clientY, px: panX.value, py: panY.value };
  window.addEventListener("mousemove", movePan);
  window.addEventListener("mouseup", endPan, { once: true });
}

function movePan(event: MouseEvent) {
  if (!panStart) return;
  panX.value = panStart.px + (event.clientX - panStart.x);
  panY.value = panStart.py + (event.clientY - panStart.y);
}

function endPan() {
  panStart = null;
  window.removeEventListener("mousemove", movePan);
}

async function openExternally() {
  const preview = store.preview;
  if (!preview || !store.path) return;
  try {
    await openEntryExternally(store.path, preview.entry.path, store.password);
  } catch (err) {
    store.error = err instanceof Error ? err.message : String(err);
  }
}

function toggleZoom() {
  if (store.preview?.kind !== "image") return;
  if (zoom.value === 1) zoom.value = 2;
  else resetZoom();
}

watch(() => store.preview?.entry.path, resetZoom);

/** 历史视图下的行：最多 30 条，不需要分页 */
const historyItems = computed(() =>
  store.view === "created" ? store.history.created : store.history.opened,
);

const viewTitle = computed(() => {
  if (store.view === "opened") return t("app.sidebar.recent");
  if (store.view === "created") return t("app.sidebar.created");
  return store.title;
});

const viewSubtitle = computed(() => {
  if (store.view === "archive") return subtitle.value;
  return historyItems.value.length
    ? t("app.history.count", { n: historyItems.value.length })
    : "";
});

const shortPath = (path: string) => path.replace(/^\/Users\/[^/]+/, "~");

const rangeStart = computed(() =>
  Math.max(0, Math.floor(scrollTop.value / ROW_HEIGHT) - 8),
);
const rangeEnd = computed(
  () => rangeStart.value + Math.ceil(viewportHeight.value / ROW_HEIGHT) + 16,
);

/** 只渲染视口内的行；条目本身可能还没取回来，渲染成空白占位。 */
const visibleRows = computed(() => {
  const rows: { index: number; top: number; entry: Entry | undefined }[] = [];
  const end = Math.min(rangeEnd.value, store.entryCount);
  for (let index = rangeStart.value; index < end; index += 1) {
    rows.push({
      index,
      top: index * ROW_HEIGHT,
      entry: store.entryAt(index),
    });
  }
  return rows;
});

// 视口或数据量变化时补齐缺的页；页号去重交给 store
watch(
  [rangeStart, rangeEnd, () => store.path, () => store.viewId, () => store.entryCount],
  () => store.ensureRange(rangeStart.value, rangeEnd.value),
  { immediate: true },
);

function onScroll(event: Event) {
  scrollTop.value = (event.target as HTMLElement).scrollTop;
  // 滚动后菜单的锚点就失效了，直接收起来
  closeContextMenu();
}

let listObserver: ResizeObserver | undefined;

function observeList() {
  const el = listBody.value;
  if (!el) return;
  viewportHeight.value = el.clientHeight;
  listObserver?.disconnect();
  listObserver = new ResizeObserver(() => {
    viewportHeight.value = el.clientHeight;
  });
  listObserver.observe(el);
}

watch(
  () => store.path,
  () => {
    scrollTop.value = 0;
    if (listBody.value) listBody.value.scrollTop = 0;
    nextTick(observeList);
  },
);

// 搜索框防抖：每敲一个字都重排会闪烁
let searchTimer: number | undefined;
watch(searchText, (value) => {
  window.clearTimeout(searchTimer);
  searchTimer = window.setTimeout(() => {
    void store.setQuery(value);
    scrollTop.value = 0;
    if (listBody.value) listBody.value.scrollTop = 0;
  }, 180);
});

const subtitle = computed(() => {
  if (!store.info) return "";
  const parts = [store.info.format, t("app.status.items", { n: store.info.entryCount })];
  if (store.info.encrypted) parts.push(t("app.status.encrypted"));
  return parts.join(" · ");
});

const summary = computed(() => {
  if (store.view !== "archive") {
    return t("app.status.records", { n: historyItems.value.length });
  }
  if (!store.info) return t("app.status.unopened");
  if (store.filtered) {
    return t("app.status.filtered", {
      n: store.entryCount,
      size: humanSize(store.info.totalSize),
    });
  }
  return t("app.status.summary", {
    n: store.info.entryCount,
    size: humanSize(store.info.totalSize),
  });
});

const selectionLabel = computed(() => {
  if (store.selection.length === 0) return "";
  return t("app.status.selected", { n: store.selection.length });
});

const ratioLabel = computed(() => {
  if (!store.info || store.info.totalCompressed === 0) return "";
  return t("app.status.ratio", { value: ratio(store.info).toFixed(2) });
});

const percentText = computed(() => {
  if (!store.job) return "";
  return `${store.percent.toFixed(0)}%`;
});

const progressWidth = computed(() => `${store.percent.toFixed(1)}%`);

const sortedBy = computed(() => (store.sort ? `${store.sort}:${store.desc}` : ""));

function sortMark(field: "name" | "size" | "compressed"): string {
  if (store.sort !== field) return "";
  return store.desc ? "▲" : "▼";
}

/** 解锁后如果正卡在预览上，直接重试一次。 */
function onPassword(password: string) {
  const pending = store.preview?.entry ?? null;
  store.setPassword(password);
  if (pending) void store.openPreview(pending);
}

async function extractSelected() {
  if (!store.path || store.selection.length === 0) return;
  const dest = await pickDirectory(
    t("app.pick.extractSelected", { n: store.selection.length }),
  );
  if (dest) await store.extractTo(dest, store.selection);
}

async function extractArchive() {
  if (!store.path) return;
  const dest = await pickDirectory(t("app.pick.extractDest"));
  if (dest) await store.extractTo(dest);
}

/** 双击/回车：把这一项（目录则整棵子树）解到选定位置。 */
async function extractEntry(entry: Entry) {
  const dest = await pickDirectory(t("app.pick.extractEntry", { name: basename(entry.path) }));
  if (!dest) return;
  const paths = entry.isDir
    ? [entry.path]
    : store.selection.includes(entry.path) && store.selection.length > 1
      ? store.selection
      : [entry.path];
  await store.extractTo(dest, paths);
}

let noticeTimer: number | undefined;

watch(
  () => store.notice,
  (value) => {
    window.clearTimeout(noticeTimer);
    if (value) {
      noticeTimer = window.setTimeout(() => {
        store.notice = null;
      }, 6000);
    }
  },
);

function depth(path: string): number {
  return path.split("/").length - 1;
}

function onRowClick(entry: Entry, event: MouseEvent) {
  if (event.metaKey || event.ctrlKey) {
    store.select(entry.path, true);
    return;
  }
  store.select(entry.path);
  store.closePreview();
}

function onRowDoubleClick(entry: Entry) {
  if (entry.isDir) {
    store.closePreview();
    return;
  }
  void extractEntry(entry);
}

function togglePreview() {
  if (store.preview) {
    store.closePreview();
    return;
  }
  const path = store.selection[0];
  if (!path) return;
  for (const page of Object.values(store.pages)) {
    const entry = page.find((item) => item.path === path);
    if (entry) {
      void store.openPreview(entry);
      return;
    }
  }
}

async function openArchive() {
  const path = await pickArchive();
  if (path) await store.open(path);
}

let unlisten: (() => void) | null = null;
let unlistenOpen: (() => void) | null = null;
let unlistenService: (() => void) | null = null;
let unlistenFinder: (() => void) | null = null;

/** 右键菜单：位置按窗口坐标记，打开前先把该行选中。 */
const ctxMenu = ref<{ x: number; y: number } | null>(null);

function openContextMenu(entry: Entry, event: MouseEvent) {
  if (!store.selection.includes(entry.path)) store.selection = [entry.path];
  // 贴边时往回收，别让菜单跑出窗口
  const width = 208;
  const height = 158;
  const x = Math.min(event.clientX, window.innerWidth - width - 8);
  const y = Math.min(event.clientY, window.innerHeight - height - 8);
  ctxMenu.value = { x: Math.max(8, x), y: Math.max(8, y) };
}

function closeContextMenu() {
  ctxMenu.value = null;
}

function ctxPreview() {
  const path = store.selection[0];
  const entry = path ? entryByPath(path) : undefined;
  closeContextMenu();
  if (entry) void store.openPreview(entry);
}

function ctxExtract() {
  closeContextMenu();
  void extractSelected();
}

function ctxCopyPath() {
  const text = store.selection.join("\n");
  closeContextMenu();
  if (!text) return;
  void copyText(text);
}

async function copyText(text: string) {
  try {
    await copyToClipboard(text);
  } catch {
    // 后端不可用时退回 webview 自己的剪贴板 API
    try {
      await navigator.clipboard.writeText(text);
      return;
    } catch {
      /* 继续往下走 textarea 的老办法 */
    }
    const area = document.createElement("textarea");
    area.value = text;
    area.style.position = "fixed";
    area.style.opacity = "0";
    document.body.appendChild(area);
    area.select();
    document.execCommand("copy");
    area.remove();
  }
  store.notice =
    store.selection.length > 1
      ? t("app.notice.copiedMany", { n: store.selection.length })
      : t("app.notice.copied");
}

function ctxReveal() {
  closeContextMenu();
  if (store.path) void revealInFinder(store.path);
}

/** 拖拽缓存：归档路径 + 排好序的条目集合 → 已落地的临时文件。 */
const dragCache = new Map<string, DragItem[]>();
const dragPending = new Set<string>();

function dragKey(entries: string[]): string {
  return `${store.path}|${[...entries].sort().join("\n")}`;
}

function dragTargets(entry?: Entry): string[] {
  if (entry && !store.selection.includes(entry.path)) return [entry.path];
  return store.selection.length > 0 ? [...store.selection] : entry ? [entry.path] : [];
}

/** 按下就先把条目解到临时目录，等真正拖动时文件已经在盘上了。 */
function warmDrag(entry?: Entry) {
  if (!store.path || store.job) return;
  const entries = dragTargets(entry);
  if (entries.length === 0 || entries.length > 50) return;
  const key = dragKey(entries);
  if (dragCache.has(key) || dragPending.has(key)) return;
  dragPending.add(key);
  const archive = store.path;
  void prepareDrag(archive, entries, store.password)
    .then((items) => {
      if (store.path === archive) dragCache.set(key, items);
    })
    .catch(() => {
      /* 预热失败不打扰用户，真拖的时候再报 */
    })
    .finally(() => dragPending.delete(key));
}

function onRowDragStart(entry: Entry, event: DragEvent) {
  const entries = dragTargets(entry);
  const items = dragCache.get(dragKey(entries));
  if (!items || items.length === 0) {
    // 还没解好：先别让拖动开始，把热身补上并提示
    event.preventDefault();
    warmDrag(entry);
    store.notice = t("app.notice.dragPreparing");
    return;
  }
  event.dataTransfer?.setData(
    "text/uri-list",
    items.map((item) => `file://${encodeURI(item.path)}`).join("\r\n"),
  );
  event.dataTransfer?.setData(
    "text/plain",
    items.map((item) => item.name).join("\n"),
  );
  if (event.dataTransfer) event.dataTransfer.effectAllowed = "copy";
}

let navPending = false;
let navQueued = 0;

/** 把某一行滚进视口，顺便把它的分页请求发出去。 */
function revealRow(index: number) {
  const body = listBody.value;
  if (!body) return;
  store.ensureRange(index, index + 1);
  const top = index * ROW_HEIGHT;
  const bottom = top + ROW_HEIGHT;
  if (top < body.scrollTop) body.scrollTop = top;
  else if (bottom > body.scrollTop + body.clientHeight) {
    body.scrollTop = bottom - body.clientHeight;
  }
}

/** ↑/↓：在视图里挪一行，到头就停住。 */
async function moveSelection(delta: number) {
  if (!store.path) return;
  try {
    const next = await archiveNeighbor(
      store.path,
      store.selection[0] ?? "",
      delta,
      store.query,
      store.sort,
      store.desc,
      store.collapsed,
      store.password,
    );
    if (!next) return;
    store.selection = [next.path];
    revealRow(next.index);
  } catch (err) {
    store.error = err instanceof Error ? err.message : String(err);
  }
}

function entryByPath(path: string): Entry | undefined {
  for (const page of Object.values(store.pages)) {
    const hit = page.find((item) => item.path === path);
    if (hit) return hit;
  }
  return undefined;
}

function onKeydown(event: KeyboardEvent) {
  // 压缩面板 / 设置面板开着时，列表快捷键让位（面板自己处理 Esc / ⌘↩）
  if (createOpen.value || settingsOpen.value) return;
  const meta = event.metaKey;

  if (meta && event.key === ",") {
    event.preventDefault();
    settingsOpen.value = true;
    return;
  }

  if (meta && event.key.toLowerCase() === "o") {
    event.preventDefault();
    void openArchive();
    return;
  }
  if (meta && event.key.toLowerCase() === "n") {
    // Finder 的习惯：⌘N 新窗口，⌘O 才是在当前窗口换归档
    event.preventDefault();
    void newWindow().catch((err) => {
      store.notice = t("app.notice.newWindowFailed", { error: String(err) });
    });
    return;
  }
  if (meta && event.key.toLowerCase() === "a") {
    event.preventDefault();
    store.selectAllLoaded();
    return;
  }

  if (event.key === "Escape") {
    if (ctxMenu.value) {
      closeContextMenu();
      return;
    }
    if (store.preview) store.closePreview();
    else store.clearSelection();
    return;
  }

  if (event.key === " " && !meta) {
    // 空格是 Finder 的 Quick Look 习惯；输入框里要正常打空格
    const target = event.target as HTMLElement | null;
    if (target && ["INPUT", "TEXTAREA"].includes(target.tagName)) return;
    event.preventDefault();
    togglePreview();
    return;
  }

  if (event.key === "ArrowUp" || event.key === "ArrowDown") {
    const target = event.target as HTMLElement | null;
    if (target && ["INPUT", "TEXTAREA"].includes(target.tagName)) return;
    event.preventDefault();
    // ⌘↑ / ⌘↓ 一次跳到头：传个足够大的位移，后端会钳在首尾
    const step = event.metaKey ? 1_000_000_000 : 1;
    // 按住连续移动时别把一串请求堆起来
    if (navPending) {
      navQueued = event.key === "ArrowDown" ? step : -step;
      return;
    }
    navPending = true;
    void moveSelection(event.key === "ArrowDown" ? step : -step).finally(() => {
      navPending = false;
      if (navQueued !== 0) {
        const delta = navQueued;
        navQueued = 0;
        void moveSelection(delta);
      }
    });
    return;
  }

  if (event.key === "ArrowLeft" || event.key === "ArrowRight") {
    const target = event.target as HTMLElement | null;
    if (target && ["INPUT", "TEXTAREA"].includes(target.tagName)) return;
    const path = store.selection[0];
    if (!path) return;
    const entry = entryByPath(path);
    if (!entry) return;
    event.preventDefault();
    if (event.key === "ArrowLeft") {
      // 展开的目录先收起来，收起的（或文件）退回父目录，和 Finder 一致
      if (entry.isDir && !store.isCollapsed(path)) {
        store.toggleCollapse(path);
        return;
      }
      const slash = path.lastIndexOf("/");
      if (slash > 0) store.selection = [path.slice(0, slash)];
      return;
    }
    if (entry.isDir && store.isCollapsed(path)) {
      store.toggleCollapse(path);
      return;
    }
    if (entry.isDir) {
      const child = Object.values(store.pages)
        .flat()
        .find(
          (item) =>
            item.path.startsWith(`${path}/`) &&
            !item.path.slice(path.length + 1).includes("/"),
        );
      if (child) store.selection = [child.path];
    }
    return;
  }

  if (event.key === "Enter") {
    const path = store.selection[0];
    if (!path) return;
    const entry = Object.values(store.pages)
      .flat()
      .find((item) => item.path === path);
    if (entry) void extractEntry(entry);
  }
}

/**
 * 窗口跟着形态走：没开归档时是 Keka 那种窄窗，打开归档才撑成浏览用的宽窗。
 * 先放小 min 再 setSize，否则会被旧的 min 卡住。
 */
const HOME_SIZE = { width: 340, height: 310 };
const BROWSE_SIZE = { width: 1000, height: 680 };

async function syncWindowSize(browse: boolean) {
  const win = getCurrentWindow();
  try {
    if (browse) {
      await win.setMinSize(new LogicalSize(760, 460));
      await win.setSize(new LogicalSize(BROWSE_SIZE.width, BROWSE_SIZE.height));
    } else {
      await win.setMinSize(new LogicalSize(HOME_SIZE.width, HOME_SIZE.height));
      await win.setSize(new LogicalSize(HOME_SIZE.width, HOME_SIZE.height));
    }
  } catch {
    // 窗口在拖拽/缩放中偶发失败，尺寸不是关键路径，忽略即可
  }
}

watch(
  () => store.path,
  (path, previous) => {
    if (!path && !previous) return;
    void syncWindowSize(Boolean(path));
  },
);

onMounted(async () => {
  // 新窗口里任何一步失败都会让后面的待开路径取不到，这里兜住并显示出来
  try {
  // 语言得先定下来：下面这些事件回调里的文案都按它选词
  await prefs.load();
  window.addEventListener("keydown", onKeydown);
  window.addEventListener("click", closeContextMenu);
  window.addEventListener("blur", closeContextMenu);
  window.addEventListener("resize", closeContextMenu);
  store.bindJobEvents();
  nextTick(observeList);
  // 拖拽进窗口是最常用的入口，比菜单快得多
  unlisten = await getCurrentWebview().onDragDropEvent((event) => {
    if (event.payload.type === "over") {
      homeView.value?.setDragging(true);
      return;
    }
    if (event.payload.type === "leave") {
      homeView.value?.setDragging(false);
      return;
    }
    if (event.payload.type !== "drop" || event.payload.paths.length === 0) return;
    homeView.value?.setDragging(false);
    // 没开归档时拖进来就是「压这个」，和 Keka 一致
    if (!store.path) {
      homeView.value?.accept(event.payload.paths);
      return;
    }
    // 面板开着说明这次拖拽是为了加源，不是打开归档
    if (createOpen.value) {
      createDialog.value?.addPaths(event.payload.paths);
      return;
    }
    void store.open(event.payload.paths[0]);
  });
  // 由 Rust 侧在带路径启动时推过来（运行期唤起）
  unlistenOpen = await listen<string>("plico://open", (event) => {
    // 当前窗口已经有归档：另开一个窗口去装，别把手上这份顶掉
    if (store.path) {
      void newWindow(event.payload).catch((err) => {
        store.notice = t("app.notice.newWindowFailed", { error: String(err) });
      });
      return;
    }
    void store.open(event.payload);
  });
  // Finder「服务」菜单在后台干的活，干完推一句结果过来
  unlistenService = await listen<{ message: string }>("service://result", (event) => {
    store.notice = event.payload.message;
  });
  // Finder 同步扩展（右键菜单）干完活回一句，失败也走这里
  unlistenFinder = await listen<[string, boolean]>("finder-action", (event) => {
    const [message, failed] = event.payload;
    store.notice = message;
    if (failed) store.error = message;
  });
  // 启动时主动取一次待打开路径，避免事件早于监听注册而丢失
  const pending = await invoke<string | null>("take_pending_open");
  if (pending) await store.open(pending);
  await syncWindowSize(Boolean(store.path));
  } catch (err) {
    store.error = t("app.error.init", {
      error: err instanceof Error ? err.message : String(err),
    });
  }
});

onUnmounted(() => {
  window.removeEventListener("click", closeContextMenu);
  window.removeEventListener("blur", closeContextMenu);
  window.removeEventListener("resize", closeContextMenu);
  listObserver?.disconnect();
  window.removeEventListener("keydown", onKeydown);
  unlisten?.();
  unlistenOpen?.();
  unlistenService?.();
  unlistenFinder?.();
  store.closePreview();
});
</script>

<template>
  <HomeView v-if="!store.path" ref="homeView" />

  <!-- 检查更新的卡片是独立浮层，首页形态没有 .window，所以挂到根上 -->
  <UpdateDialog
    v-if="store.update"
    :info="store.update"
    :installing="store.updateInstalling"
    :progress="store.updateProgress"
    @install="store.installUpdate"
    @close="store.update = null"
  />

  <div v-else class="window">
    <header class="toolbar">
      <div class="title-block">
        <span class="title">{{ viewTitle }}</span>
        <span v-if="viewSubtitle" class="subtitle">{{ viewSubtitle }}</span>
      </div>
      <div class="toolbar-actions">
        <input
          v-model="searchText"
          class="search-field"
          type="search"
          :placeholder="t('app.search.placeholder')"
          spellcheck="false"
          :disabled="!store.path"
        />
        <button
          v-if="store.selection.length > 0 && store.view === 'archive'"
          class="open-button is-accent"
          type="button"
          :disabled="!store.path || store.busy"
          @click="extractSelected"
        >
          {{ t("app.action.extractSelected", { n: store.selection.length }) }}
        </button>
        <button
          class="open-button"
          type="button"
          :disabled="!store.path || store.busy || store.view !== 'archive'"
          @click="extractArchive"
        >
          {{ t("app.action.extract") }}
        </button>
        <button
          class="open-button"
          type="button"
          :disabled="store.busy"
          @click="createOpen = true"
        >
          {{ t("app.action.compress") }}
        </button>
        <button class="open-button" type="button" @click="settingsOpen = true">
          {{ t("home.settings") }}
        </button>
        <button class="open-button" type="button" @click="openArchive">
          {{ t("app.action.open") }}
        </button>
      </div>
    </header>

    <div v-if="store.extracting" class="progress-track">
      <div class="progress-fill" :style="{ width: progressWidth }"></div>
    </div>

    <div v-if="store.error" class="banner banner-error">{{ tError(store.error) }}</div>
    <div v-if="store.notice" class="banner banner-notice">
      {{ store.notice }}
      <button class="banner-close" type="button" @click="store.notice = null">×</button>
    </div>

    <div class="body">
      <aside class="sidebar">
        <div class="sidebar-section">{{ t("app.sidebar.location") }}</div>
        <button
          class="sidebar-item"
          :class="{ 'is-active': store.view === 'archive' }"
          type="button"
          @click="store.showView('archive')"
        >
          {{ t("app.sidebar.current") }}
        </button>
        <div class="sidebar-section">{{ t("app.sidebar.common") }}</div>
        <button
          class="sidebar-item"
          :class="{ 'is-active': store.view === 'opened' }"
          type="button"
          @click="store.showView('opened')"
        >
          {{ t("app.sidebar.recent") }}
        </button>
        <button
          class="sidebar-item"
          :class="{ 'is-active': store.view === 'created' }"
          type="button"
          @click="store.showView('created')"
        >
          {{ t("app.sidebar.created") }}
        </button>
      </aside>

      <main class="content">
        <div v-if="store.view !== 'archive'" class="history">
          <div class="history-head">
            <button
              v-if="historyItems.length > 0"
              class="open-button"
              type="button"
              @click="store.clearHistory(store.view === 'opened' ? 'opened' : 'created')"
            >
              {{ t("app.action.clear") }}
            </button>
          </div>

          <div v-if="historyItems.length === 0" class="empty">
            <p class="empty-title">{{ t("app.history.empty") }}</p>
            <p class="empty-hint">{{ t("app.history.emptyHint") }}</p>
          </div>

          <div v-else class="history-list">
            <button
              v-for="item in historyItems"
              :key="item.path"
              class="history-row"
              type="button"
              :title="item.path"
              @click="store.open(item.path)"
            >
              <svg class="history-icon" viewBox="0 0 14 16" aria-hidden="true">
                <path
                  d="M3 1.5h5L12 5.5v9a1 1 0 0 1-1 1H3a1 1 0 0 1-1-1v-12a1 1 0 0 1 1-1Z"
                  fill="none"
                  stroke="currentColor"
                  stroke-width="1.1"
                  stroke-linejoin="round"
                />
                <path d="M8 1.6V5.5h3.9" fill="none" stroke="currentColor" stroke-width="1.1" stroke-linejoin="round" />
              </svg>
              <span class="history-name">{{ item.name }}</span>
              <span class="history-path">{{ shortPath(item.path) }}</span>
              <span class="history-meta">{{
                t("app.history.item", {
                  count: item.count,
                  size: humanSize(item.bytes),
                  when: relativeTime(item.at),
                })
              }}</span>
            </button>
          </div>
        </div>

        <div v-else class="list">
          <div class="list-head" :data-sort="sortedBy">
            <button
              class="col-name col-head"
              type="button"
              @click="store.setSort('name')"
            >
              {{ t("app.column.name") }}<span v-if="sortMark('name')" class="sort-mark">{{ sortMark("name") }}</span>
            </button>
            <button
              class="col-size col-head"
              type="button"
              @click="store.setSort('size')"
            >
              {{ t("app.column.size") }}<span v-if="sortMark('size')" class="sort-mark">{{ sortMark("size") }}</span>
            </button>
            <button
              class="col-size col-head"
              type="button"
              @click="store.setSort('compressed')"
            >
              {{ t("app.column.compressed") }}<span v-if="sortMark('compressed')" class="sort-mark">{{
                sortMark("compressed")
              }}</span>
            </button>
            <button
              class="collapse-all"
              type="button"
              :title="
                store.collapsed.length
                  ? t('app.collapse.hintExpanded')
                  : t('app.collapse.hint')
              "
              @click="store.collapsed.length ? store.expandAll() : store.collapseAll()"
            >
              {{ store.collapsed.length ? t("app.collapse.expand") : t("app.collapse.all") }}
            </button>
          </div>

          <div class="list-body" ref="listBody" @scroll="onScroll">
            <div
              class="rows"
              role="listbox"
              aria-multiselectable="true"
              :style="{ height: `${totalHeight}px` }"
            >
              <!-- 行用 div 而不是 button：Safari/WKWebView 不会从 button 起拖拽 -->
              <div
                v-for="row in visibleRows"
                :key="row.index"
                class="row"
                role="option"
                :aria-selected="row.entry ? store.selection.includes(row.entry.path) : false"
                :class="{
                  'is-selected': row.entry && store.selection.includes(row.entry.path),
                  'is-previewing': row.entry && store.preview?.entry.path === row.entry.path,
                  'is-placeholder': !row.entry,
                }"
                :style="{ top: `${row.top}px` }"
                @click="row.entry && onRowClick(row.entry, $event)"
                @dblclick="row.entry && onRowDoubleClick(row.entry)"
                @contextmenu.prevent="row.entry && openContextMenu(row.entry, $event)"
                draggable="true"
                @pointerdown="row.entry && warmDrag(row.entry)"
                @dragstart="row.entry && onRowDragStart(row.entry, $event)"
              >
                <template v-if="row.entry">
                  <span
                    class="col-name"
                    :style="{ paddingLeft: `${depth(row.entry.path) * 14}px` }"
                  >
                    <button
                      v-if="row.entry.isDir"
                      class="row-disclosure"
                      :class="{ 'is-collapsed': store.isCollapsed(row.entry.path) }"
                      type="button"
                      :aria-expanded="!store.isCollapsed(row.entry.path)"
                      @click.stop="store.toggleCollapse(row.entry.path)"
                    >
                      <svg viewBox="0 0 8 10" aria-hidden="true">
                        <path
                          d="M2 1.5 6.5 5 2 8.5"
                          fill="none"
                          stroke="currentColor"
                          stroke-width="1.3"
                          stroke-linecap="round"
                          stroke-linejoin="round"
                        />
                      </svg>
                    </button>
                    <span v-else class="row-disclosure is-empty"></span>
                    <svg class="row-icon" viewBox="0 0 16 16" aria-hidden="true">
                      <path
                        v-if="row.entry.isDir"
                        d="M1.6 4.6c0-.5.4-.9.9-.9h3.2l1.3 1.4h6.5c.5 0 .9.4.9.9v6.9c0 .5-.4.9-.9.9H2.5c-.5 0-.9-.4-.9-.9V4.6z"
                        fill="none"
                        stroke="currentColor"
                        stroke-width="1.1"
                        stroke-linejoin="round"
                      />
                      <path
                        v-else
                        d="M4 1.8h4.6L12 5.2v9H4z"
                        fill="none"
                        stroke="currentColor"
                        stroke-width="1.1"
                        stroke-linejoin="round"
                      />
                    </svg>
                    <span class="name-text">{{ basename(row.entry.path) }}</span>
                    <span
                      v-if="prefs.showPathHint && row.entry.path !== basename(row.entry.path)"
                      class="path-hint"
                      >{{ row.entry.path }}</span
                    >
                  </span>
                  <span class="col-size">{{
                    row.entry.isDir ? "—" : humanSize(row.entry.size)
                  }}</span>
                  <span class="col-size">
                    {{
                      row.entry.isDir || row.entry.compressed === 0
                        ? "—"
                        : humanSize(row.entry.compressed)
                    }}
                  </span>
                </template>
              </div>
            </div>

            <div v-if="store.isEmpty" class="empty">
              <p class="empty-title">{{ t("app.empty.drop") }}</p>
              <p class="empty-hint">{{ t("app.empty.dropHint") }}</p>
              <button class="open-button" type="button" @click="openArchive">
                {{ t("app.action.open") }}
              </button>
            </div>

            <div v-else-if="store.entryCount === 0 && store.loading === false" class="empty">
              <p class="empty-title">{{ t("app.empty.noMatch") }}</p>
              <p class="empty-hint">{{ t("app.empty.noMatchHint") }}</p>
            </div>
          </div>
        </div>
      </main>

      <aside v-if="store.preview" class="preview-panel">
        <header class="preview-head">
          <span class="preview-title">{{ basename(store.preview.entry.path) }}</span>
          <button class="preview-close" type="button" @click="store.closePreview()">✕</button>
        </header>
        <div class="preview-meta">
          <span>
            {{ humanSize(store.preview.entry.size) }}
            <span v-if="store.preview.truncated"> · {{ t("app.preview.truncated") }}</span>
          </span>
          <span v-if="store.preview.kind === 'image'" class="zoom-controls">
            <button class="zoom-button" type="button" title="t('app.preview.zoomOut')" @click="zoomBy(1 / 1.25)">−</button>
            <button class="zoom-button is-value" type="button" title="t('app.preview.reset')" @click="resetZoom">
              {{ Math.round(zoom * 100) }}%
            </button>
            <button class="zoom-button" type="button" title="t('app.preview.zoomIn')" @click="zoomBy(1.25)">＋</button>
          </span>
          <button
            v-else-if="store.preview.kind === 'pdf'"
            class="zoom-button is-wide"
            type="button"
            :title="t('app.preview.openInPreviewHint')"
            @click="openExternally"
          >
            {{ t("app.preview.openInPreview") }}
          </button>
        </div>
        <div class="preview-body">
          <p v-if="store.preview.loading" class="preview-hint">{{ t("app.preview.loading") }}</p>
          <p v-else-if="store.preview.error" class="preview-hint">
            {{ tError(store.preview.error) }}
          </p>
          <pre v-else-if="store.preview.kind === 'text'" class="preview-text"><span v-if="store.preview.html" v-html="store.preview.html"></span><template v-else>{{ store.preview.text }}</template></pre>
          <div
            v-else-if="store.preview.kind === 'image'"
            class="preview-zoom"
            :class="{ 'is-pannable': zoom > 1 }"
            @wheel="onPreviewWheel"
            @mousedown="startPan"
            @dblclick="toggleZoom"
          >
            <img
              class="preview-image"
              :src="store.preview.url"
              :style="{ transform: `translate(${panX}px, ${panY}px) scale(${zoom})` }"
              alt=""
              draggable="false"
            />
          </div>
          <embed
            v-else-if="store.preview.kind === 'pdf'"
            class="preview-pdf"
            :src="store.preview.url"
            type="application/pdf"
          />
          <p v-else class="preview-hint">{{ t("app.preview.unsupported") }}</p>
        </div>
        <footer class="preview-foot">
          <button
            class="open-button"
            type="button"
            @click="store.preview && extractEntry(store.preview.entry)"
          >
            {{ t("app.preview.extract") }}
          </button>
        </footer>
      </aside>
    </div>

    <div
      v-if="ctxMenu"
      class="ctx-menu"
      :style="{ left: `${ctxMenu.x}px`, top: `${ctxMenu.y}px` }"
      @click.stop
      @contextmenu.prevent
    >
      <button class="ctx-item" type="button" @click="ctxPreview">{{ t("app.ctx.preview") }}</button>
      <button class="ctx-item" type="button" @click="ctxExtract">
        {{ t("app.ctx.extract", { n: store.selection.length }) }}
      </button>
      <div class="ctx-separator"></div>
      <button class="ctx-item" type="button" @click="ctxCopyPath">{{ t("app.ctx.copyPath") }}</button>
      <button class="ctx-item" type="button" @click="ctxReveal">{{ t("app.ctx.reveal") }}</button>
    </div>

    <footer class="statusbar">
      <span>{{ summary }}</span>
      <span v-if="selectionLabel" class="status-selection">{{ selectionLabel }}</span>
      <span v-if="store.job" class="status-right status-job">
        <span class="job-text">
          {{ store.jobKind === "create" ? t("app.job.creating") : t("app.job.extracting") }}
          {{ percentText }}
          <span v-if="store.job.current" class="job-current">· {{ store.job.current }}</span>
        </span>
        <button class="link-button" type="button" @click="store.cancel()">
          {{ t("app.action.cancel") }}
        </button>
      </span>
      <span v-else-if="ratioLabel && store.view === 'archive'" class="status-right">{{ ratioLabel }}</span>
    </footer>

    <CreateDialog
      v-if="createOpen"
      ref="createDialog"
      @close="createOpen = false"
    />

    <SettingsDialog v-if="settingsOpen" @close="settingsOpen = false" />

    <PasswordDialog
      v-if="store.needPassword && store.path"
      @submit="onPassword"
      @close="store.needPassword = false"
    />

  </div>
</template>