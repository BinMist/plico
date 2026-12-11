<script setup lang="ts">
/**
 * 没有打开归档时的主窗口：Keka 的窄窗形态。
 * 顶栏右侧选格式，中间一块虚线拖放区，下面是四个勾选项。
 * 拖进来就压——Keka 没有「开始」按钮，这里也不加。
 */
import { computed, nextTick, onMounted, onUnmounted, ref, watch } from "vue";
import { getVersion } from "@tauri-apps/api/app";
import { homeDir, join } from "@tauri-apps/api/path";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import { useArchiveStore } from "../stores/archive";
import { usePrefsStore } from "../stores/prefs";
import { FORMATS, stemOf } from "../formats";
import type { CreateFormatValue } from "../formats";
import { t } from "../i18n";

const store = useArchiveStore();
const prefs = usePrefsStore();

/** 版本号由 Tauri 从 tauri.conf.json 读，和 Release 里的 tag 对得上 */
const version = ref("");
void getVersion().then((value) => {
  version.value = value;
});

// 初始值来自设置面板；用户在首页改过就只影响本次
const format = ref<CreateFormatValue>(prefs.defaultFormat as CreateFormatValue);
const formatTouched = ref(false);
const menuOpen = ref(false);
const formatButton = ref<HTMLButtonElement | null>(null);
const menuStyle = ref<Record<string, string>>({});
const dragging = ref(false);

const excludeMac = ref(prefs.excludeMac);
const verify = ref(prefs.verify);
const deleteSource = ref(false);
const each = ref(false);

const meta = computed(() => FORMATS.find((f) => f.value === format.value) ?? FORMATS[0]);
const busy = computed(() => store.busy);

function toggleMenu() {
  menuOpen.value = !menuOpen.value;
  if (!menuOpen.value) return;
  void nextTick(() => {
    const rect = formatButton.value?.getBoundingClientRect();
    if (!rect) return;
    menuStyle.value = {
      top: `${Math.round(rect.bottom + 4)}px`,
      left: `${Math.round(rect.left)}px`,
      width: `${Math.round(rect.width)}px`,
    };
  });
}

function pickFormat(value: CreateFormatValue) {
  formatTouched.value = true;
  format.value = value;
  menuOpen.value = false;
}

function closeMenu(event: MouseEvent) {
  if (!menuOpen.value) return;
  const target = event.target as Node | null;
  if (formatButton.value?.contains(target)) return;
  menuOpen.value = false;
}

/** 拖进来的东西直接打包，落在桌面。 */
async function compress(paths: string[]) {
  if (paths.length === 0 || busy.value) return;
  const home = await homeDir();
  const stem = stemOf(paths[0]);
  const dest = await join(home, "Desktop", `${stem}.${meta.value.ext}`);
  void store.create(dest, [...paths], format.value, 6, {
    excludeMac: excludeMac.value,
    verify: verify.value,
    deleteSource: deleteSource.value,
    each: each.value,
  });
}

async function chooseFiles() {
  const picked = await openDialog({
    directory: false,
    multiple: true,
    title: t("home.pickFiles", { format: meta.value.ext.toUpperCase() }),
  });
  const list = Array.isArray(picked) ? picked : picked ? [picked] : [];
  if (list.length === 0) return;
  await compress(list);
}

/** App 把系统拖放事件转进来 */
function accept(paths: string[]) {
  void compress(paths);
}

function setDragging(value: boolean) {
  dragging.value = value;
}

// 偏好是异步读回来的（App 挂载时才 load），到了再对齐默认值；
// 用户已经手动选过就不动他的选择
watch(
  () => prefs.defaultFormat,
  (value) => {
    if (!formatTouched.value) format.value = value as CreateFormatValue;
  },
);
watch(
  () => prefs.excludeMac,
  (value) => {
    excludeMac.value = value;
  },
);
watch(
  () => prefs.verify,
  (value) => {
    verify.value = value;
  },
);

onMounted(() => {
  window.addEventListener("mousedown", closeMenu);
  // 启动时自动查一次：只在真有新版时弹卡片，安静失败或「已是最新」都不打扰
  if (prefs.autoCheckUpdate) void store.checkUpdate();
});
onUnmounted(() => window.removeEventListener("mousedown", closeMenu));

defineExpose({ accept, setDragging });
</script>

<template>
  <div class="home">
    <header class="home-head">
      <span v-if="busy" class="home-status">{{ store.percent }}%</span>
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
          <path
            d="M2 5.5 5 2.5l3 3M2 8.5l3 3 3-3"
            fill="none"
            stroke="currentColor"
            stroke-width="1.4"
            stroke-linecap="round"
            stroke-linejoin="round"
          />
        </svg>
      </button>
    </header>

    <div v-if="store.error" class="home-notice is-error">
      {{ store.error }}
      <button class="home-notice-close" type="button" @click="store.error = null">×</button>
    </div>
    <div v-else-if="store.notice" class="home-notice">
      {{ store.notice }}
      <button class="home-notice-close" type="button" @click="store.notice = null">×</button>
    </div>

    <div class="home-body">
      <button
        class="drop-zone"
        :class="{ 'is-over': dragging, 'is-busy': busy }"
        type="button"
        @click="chooseFiles"
      >
        <svg class="drop-icon" viewBox="0 0 56 56" aria-hidden="true">
          <path
            d="M28 12v22m0 0 9-9m-9 9-9-9M14 40v3.5c0 2 1.6 3.5 3.5 3.5h21c2 0 3.5-1.5 3.5-3.5V40"
            fill="none"
            stroke="currentColor"
            stroke-width="3.2"
            stroke-linecap="round"
            stroke-linejoin="round"
          />
        </svg>
      </button>

      <ul class="home-options">
        <li class="option-row">
          <input id="home-exclude-mac" v-model="excludeMac" type="checkbox" class="option-box" />
          <label for="home-exclude-mac">{{ t("home.excludeMac") }}</label>
        </li>
        <li class="option-row">
          <input id="home-verify" v-model="verify" type="checkbox" class="option-box" />
          <label for="home-verify">{{ t("home.verify") }}</label>
        </li>
        <li class="option-row">
          <input id="home-delete" v-model="deleteSource" type="checkbox" class="option-box" />
          <label for="home-delete">{{ t("home.deleteAfter") }}</label>
        </li>
        <li class="option-row">
          <input id="home-each" v-model="each" type="checkbox" class="option-box" />
          <label for="home-each">{{ t("home.each") }}</label>
        </li>
      </ul>

      <p v-if="deleteSource" class="home-warn">{{ t("home.deleteWarn") }}</p>
    </div>

    <footer class="home-foot">
      <span class="version">Plico {{ version }}</span>
      <button
        class="update-link"
        type="button"
        :disabled="store.updateChecking"
        @click="store.checkUpdate()"
      >
        {{ store.updateChecking ? t("home.checking") : t("home.checkUpdate") }}
      </button>
    </footer>

    <Teleport to="body">
      <div v-if="menuOpen" class="format-menu" :style="menuStyle">
        <button
          v-for="item in FORMATS"
          :key="item.value"
          type="button"
          class="format-item"
          :class="{ 'is-on': item.value === format }"
          @click="pickFormat(item.value)"
        >
          <span class="fmt-icon" :style="{ background: item.color }">{{ item.short }}</span>
          <span class="format-item-name">{{ item.value.toUpperCase() }}</span>
          <svg v-if="item.value === format" class="check" viewBox="0 0 10 8" aria-hidden="true">
            <path
              d="M1 4.2 3.8 7 9 1.2"
              fill="none"
              stroke="currentColor"
              stroke-width="1.5"
              stroke-linecap="round"
              stroke-linejoin="round"
            />
          </svg>
        </button>
      </div>
    </Teleport>
  </div>
</template>

<style scoped>
.home-foot {
  flex: none;
  display: flex;
  align-items: center;
  justify-content: space-between;
  height: 24px;
  padding: 0 18px 6px;
  font-size: 10px;
  line-height: 18px;
  color: var(--text-tertiary, rgba(0, 0, 0, 0.38));
}

.update-link {
  padding: 0;
  border: none;
  background: none;
  font-family: inherit;
  font-size: 10px;
  color: inherit;
  cursor: default;
}

.update-link:hover:not(:disabled) {
  color: var(--text-secondary, rgba(0, 0, 0, 0.55));
}

.update-link:disabled {
  opacity: 0.5;
}

@media (prefers-color-scheme: dark) {
  .home-foot {
    color: rgba(255, 255, 255, 0.34);
  }

  .update-link:hover:not(:disabled) {
    color: rgba(255, 255, 255, 0.55);
  }
}

.home {
  height: 100vh;
  display: flex;
  flex-direction: column;
  background: var(--bg-window);
}

/* 顶栏：红绿灯由系统画在左边，这里让出位置 */
.home-head {
  flex: none;
  display: flex;
  align-items: center;
  justify-content: flex-end;
  height: var(--toolbar-height);
  padding: 0 10px 0 84px;
  border-bottom: 0.5px solid rgba(0, 0, 0, 0.08);
}

.home-status {
  margin-right: auto;
  font-size: 11px;
  font-variant-numeric: tabular-nums;
  color: var(--text-secondary);
}

.home-notice {
  flex: none;
  display: flex;
  align-items: flex-start;
  gap: 8px;
  margin: 0 16px 10px;
  padding: 6px 8px;
  border-radius: 6px;
  background: var(--accent-soft);
  font-size: 11px;
  line-height: 15px;
  color: var(--text);
}

.home-notice.is-error {
  background: rgba(217, 83, 79, 0.14);
  color: #b03b37;
}

.home-notice-close {
  margin-left: auto;
  border: none;
  background: transparent;
  font-family: inherit;
  font-size: 12px;
  line-height: 15px;
  color: var(--text-secondary);
  cursor: default;
}

.home-body {
  flex: 1;
  min-height: 0;
  display: flex;
  flex-direction: column;
  gap: 12px;
  padding: 12px 18px 6px;
  overflow: hidden;
}

.drop-zone {
  flex: 1 1 auto;
  min-height: 0;
  display: flex;
  align-items: center;
  justify-content: center;
  padding: 0;
  border: 2px dashed rgba(0, 0, 0, 0.2);
  border-radius: 8px;
  background: transparent;
  color: rgba(0, 0, 0, 0.34);
  cursor: default;
  transition:
    border-color 120ms ease,
    background 120ms ease,
    color 120ms ease;
}

.drop-zone:hover {
  border-color: rgba(0, 0, 0, 0.3);
  color: rgba(0, 0, 0, 0.44);
}

.drop-zone.is-over {
  border-color: var(--accent);
  background: var(--accent-soft);
  color: var(--accent);
}

.drop-zone.is-busy {
  opacity: 0.55;
}

.drop-icon {
  width: 46px;
  height: 46px;
}

.home-options {
  list-style: none;
  margin: 0;
  padding: 0;
  display: flex;
  flex-direction: column;
  gap: 9px;
}

.option-row {
  display: flex;
  align-items: center;
  gap: 8px;
}

.option-box {
  width: 14px;
  height: 14px;
  margin: 0;
  accent-color: var(--accent);
  cursor: default;
}

.option-row label {
  font-size: 13px;
  color: var(--text);
}

.home-warn {
  margin: 0;
  font-size: 11px;
  color: #d9534f;
}

/* 格式选择器与压缩面板里那套保持同一份观感 */
.format-picker {
  display: flex;
  align-items: center;
  gap: 6px;
  height: 24px;
  padding: 0 6px 0 5px;
  border: 1px solid rgba(0, 0, 0, 0.12);
  border-radius: 6px;
  background: var(--bg-content);
  cursor: default;
}

.fmt-icon {
  display: flex;
  align-items: center;
  justify-content: center;
  width: 16px;
  height: 16px;
  border-radius: 3px;
  font-size: 6px;
  font-weight: 700;
  letter-spacing: 0.02em;
  color: #fff;
}

.format-picker-name {
  font-size: 11px;
  font-weight: 600;
  letter-spacing: 0.03em;
  color: var(--text);
}

.chevron {
  width: 8px;
  height: 11px;
  color: var(--text-secondary);
}

.format-menu {
  position: fixed;
  z-index: 60;
  padding: 4px;
  border-radius: 8px;
  background: var(--bg-content);
  box-shadow:
    0 0 0 0.5px rgba(0, 0, 0, 0.12),
    0 10px 26px rgba(0, 0, 0, 0.22);
}

.format-item {
  display: flex;
  align-items: center;
  gap: 7px;
  width: 100%;
  height: 24px;
  padding: 0 6px;
  border: none;
  border-radius: 5px;
  background: transparent;
  font-family: inherit;
  cursor: default;
}

.format-item:hover {
  background: var(--bg-row-hover);
}

.format-item.is-on {
  background: var(--accent-soft);
}

.format-item-name {
  flex: 1;
  font-size: 11px;
  font-weight: 600;
  letter-spacing: 0.03em;
  color: var(--text);
  text-align: left;
}

.check {
  width: 9px;
  height: 7px;
  color: var(--accent);
}

@media (prefers-color-scheme: dark) {
  .drop-zone {
    border-color: rgba(255, 255, 255, 0.2);
    color: rgba(255, 255, 255, 0.32);
  }

  .drop-zone:hover {
    border-color: rgba(255, 255, 255, 0.28);
    color: rgba(255, 255, 255, 0.42);
  }

  .home-head {
    border-bottom-color: rgba(255, 255, 255, 0.08);
  }

  .format-picker {
    border-color: rgba(255, 255, 255, 0.14);
  }

  .format-menu {
    box-shadow:
      0 0 0 0.5px rgba(255, 255, 255, 0.14),
      0 10px 26px rgba(0, 0, 0, 0.55);
  }
}
</style>