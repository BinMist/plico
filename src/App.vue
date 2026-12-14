<script setup lang="ts">
/**
 * 应用外壳：一个 Keka 形态的窗口 + 三个浮层。
 *
 * 归档浏览、预览、列表这些已经随 P6 撤掉（窗口回归"压缩器"），
 * 这里只剩入口接线：拖拽、`plico://` 唤起、Finder 服务回执、更新检查。
 */
import { onMounted, onUnmounted, ref, watch } from "vue";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { listen } from "@tauri-apps/api/event";
import { invoke } from "@tauri-apps/api/core";
import KekaWindow from "./components/KekaWindow.vue";
import PasswordDialog from "./components/PasswordDialog.vue";
import ConflictDialog from "./components/ConflictDialog.vue";
import UpdateDialog from "./components/UpdateDialog.vue";
import { openBrowse, pickArchive, pickDirectory, pickFiles, showMain, verifyArchive } from "./api";
import { basename, dirname } from "./types";
import { usePrefsStore } from "./stores/prefs";
import { isArchivePath, useTasksStore } from "./stores/tasks";
import { useUpdateStore } from "./stores/update";
import { t } from "./i18n";

const prefs = usePrefsStore();
const tasks = useTasksStore();
const updater = useUpdateStore();

const notice = ref<string | null>(null);

/** 设置在独立窗口里（和 Keka 的 Preferences 一样），这里只负责叫出来 */
function openSettings() {
  void invoke("open_settings").catch((err) => {
    flash(String(err));
  });
}

let noticeTimer: number | undefined;

function flash(message: string) {
  notice.value = message;
  window.clearTimeout(noticeTimer);
  noticeTimer = window.setTimeout(() => {
    notice.value = null;
  }, 5000);
}

watch(
  () => tasks.notice,
  (value) => {
    if (!value) return;
    flash(value);
    tasks.notice = null;
  },
);

let unlistenDrag: (() => void) | null = null;
let unlistenOpen: (() => void) | null = null;
let unlistenService: (() => void) | null = null;
let unlistenFinder: (() => void) | null = null;
let unlistenPrefs: (() => void) | null = null;
let unlistenMenu: Array<() => void> = [];

function onKeydown(event: KeyboardEvent) {
  const meta = event.metaKey;
  if (meta && event.key === ",") {
    event.preventDefault();
    openSettings();
    return;
  }
  if (meta && event.key.toLowerCase() === "o") {
    event.preventDefault();
    void (async () => {
      const path = await pickArchive();
      if (path) await tasks.extract(path);
    })();
  }
}

onMounted(async () => {
  try {
    await prefs.load();
    window.addEventListener("keydown", onKeydown);
    tasks.bindEvents();

    // 拖进来就干活：文件压、包解，混着拖就各归各的
    unlistenDrag = await getCurrentWebview().onDragDropEvent((event) => {
      if (event.payload.type === "over") {
        tasks.dragging = true;
        return;
      }
      if (event.payload.type === "leave") {
        tasks.dragging = false;
        return;
      }
      if (event.payload.type !== "drop" || event.payload.paths.length === 0) return;
      tasks.dragging = false;
      void tasks.accept(event.payload.paths);
    });

    // Finder 里「用 Plico 打开」：包就解，别的就压（Keka 也是这么分流）。
    // 一次选了多个也只发一个信号，这里整批取走再分流——批量建包要靠这一整批。
    // 启动时窗口是藏着的（tauri.conf 里 visible=false），由这里决定要不要露脸：
    // 有东西等着处理就继续藏着（双击压缩包静默解压），空手启动才显示。
    let openedWithFiles = false;
    // 访达双击 / 「用 Plico 打开」进来的一批：窗口别弹，包直接解在它旁边
    //（用户要的就是「不用弹窗，解到当前目录」）。
    const drainPending = async () => {
      const paths = await invoke<string[]>("take_pending_files").catch(() => [] as string[]);
      if (paths.length) {
        openedWithFiles = true;
        await tasks.accept(paths, true);
      }
    };
    unlistenOpen = await listen<boolean>("plico://pending", () => {
      void drainPending();
    });

    unlistenService = await listen<{ message: string }>("service://result", (event) => {
      flash(event.payload.message);
    });

    unlistenFinder = await listen<[string, boolean]>("finder-action", (event) => {
      flash(event.payload[0]);
    });

    // 另一个窗口（设置 / 主窗）改了偏好，这里跟着刷新，别让界面和实际行为对不上
    unlistenPrefs = await listen<Record<string, unknown>>("prefs://changed", (event) => {
      prefs.apply(event.payload as never);
    });

    // 顶部菜单的几项要走前端（Rust 侧只管设置、关于、帮助这些能直连的）
    unlistenMenu = await Promise.all([
      listen("menu://open-archive", async () => {
        const path = await pickArchive();
        if (path) await tasks.extract(path);
      }),
      listen("menu://verify-archive", async () => {
        const archive = await pickArchive();
        if (!archive) return;
        flash(t("verify.running", { name: basename(archive) }));
        try {
          const report = await verifyArchive(archive);
          flash(t("verify.ok", { size: `${(report.bytes / 1024 / 1024).toFixed(1)} MB` }));
        } catch (err) {
          flash(t("verify.failed", { msg: err instanceof Error ? err.message : String(err) }));
        }
      }),
      listen("menu://extract-to", async () => {
        const archive = await pickArchive();
        if (!archive) return;
        const dest = await pickDirectory(t("keka.pick.dest"));
        if (dest) await tasks.extract(archive, undefined, dest);
      }),
      listen("menu://browse-archive", async () => {
        const path = await pickArchive();
        if (path) await openBrowse(path);
      }),
      listen("menu://pick-files", async () => {
        const files = await pickFiles(t("keka.pick.files"));
        if (files.length) await tasks.compress(files);
      }),
      listen("menu://check-update", () => {
        void updater.check(false);
      }),
    ]);

    // 事件可能早于监听注册，启动时补取一次待打开路径（深链给的单个路径）与
    // 「用 Plico 打开」攒下的一批
    const pending = await invoke<string | null>("take_pending_open");
    if (pending) {
      openedWithFiles = true;
      // 从外面丢进来的，包直接解在它旁边（不套同名文件夹）
      if (isArchivePath(pending)) {
        await tasks.extract(pending, undefined, dirname(pending));
      } else {
        await tasks.compress([pending]);
      }
    }
    await drainPending();

    // 空手启动才把窗口显示出来；带着压缩包来的就留在后面安静解完
    //（点 Dock 图标仍能把它叫回来，走系统的 Reopen）
    if (!openedWithFiles) await showMain();

    if (prefs.autoCheckUpdate) void updater.check(true);
  } catch (err) {
    flash(t("app.error.init", { error: err instanceof Error ? err.message : String(err) }));
  }
});

onUnmounted(() => {
  window.removeEventListener("keydown", onKeydown);
  window.clearTimeout(noticeTimer);
  unlistenDrag?.();
  unlistenOpen?.();
  unlistenService?.();
  unlistenFinder?.();
  unlistenPrefs?.();
  unlistenMenu.forEach((off) => off());
  unlistenMenu = [];
});
</script>

<template>
  <div class="shell">
    <KekaWindow @settings="openSettings" />

    <PasswordDialog
      v-if="tasks.pendingPassword"
      @submit="tasks.submitPassword"
      @close="tasks.dismissPassword"
    />

    <ConflictDialog />

    <UpdateDialog
      v-if="updater.update"
      :info="updater.update"
      :installing="updater.installing"
      :progress="updater.progress"
      @install="updater.install"
      @close="updater.update = null"
    />

    <Transition name="toast">
      <div v-if="notice" class="toast" role="status">{{ notice }}</div>
    </Transition>
  </div>
</template>

<style scoped>
.shell {
  position: relative;
  height: 100vh;
  overflow: hidden;
  background: var(--bg-window);
}

.toast {
  position: absolute;
  left: 12px;
  right: 12px;
  bottom: 30px;
  padding: 7px 10px;
  border-radius: 7px;
  background: rgba(58, 58, 62, 0.96);
  border: 1px solid rgb(var(--ink-rgb) / 0.08);
  color: rgb(var(--ink-rgb) / 0.86);
  font-size: 11.5px;
  line-height: 1.45;
  box-shadow: 0 8px 20px var(--scrim);
  z-index: 40;
  pointer-events: none;
}

.toast-enter-active,
.toast-leave-active {
  transition: opacity 0.18s ease, transform 0.18s ease;
}

.toast-enter-from,
.toast-leave-to {
  opacity: 0;
  transform: translateY(4px);
}
</style>