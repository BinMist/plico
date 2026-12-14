<script setup lang="ts">
/**
 * 最近记录抽屉。
 *
 * 数据早就在 `history_list` 里躺着（各 30 条，存在 app data 的 JSON），这里只
 * 负责展示与动作：打开过的可以点开重看，压缩过的定位到产物，都能在访达里显示。
 * 按「今天 / 昨天 / 本周 / 更早」分组——比一列平铺的时间戳好扫。
 */
import { computed, onMounted, ref, watch } from "vue";
import { historyClear, historyList, openBrowse, revealInFinder } from "../api";
import type { History, HistoryItem } from "../api";
import { basename, humanSize } from "../types";
import { t } from "../i18n";

const props = defineProps<{ open: boolean }>();
const emit = defineEmits<{ close: [] }>();

const kind = ref<"opened" | "created">("opened");
const query = ref("");
const items = ref<History>({ opened: [], created: [] });
const loading = ref(false);

async function refresh() {
  loading.value = true;
  try {
    items.value = await historyList();
  } catch {
    items.value = { opened: [], created: [] };
  } finally {
    loading.value = false;
  }
}

onMounted(refresh);
watch(
  () => props.open,
  (open) => {
    if (open) {
      query.value = "";
      void refresh();
    }
  },
);

const list = computed(() => (kind.value === "opened" ? items.value.opened : items.value.created));

const filtered = computed(() => {
  const keyword = query.value.trim().toLowerCase();
  if (!keyword) return list.value;
  return list.value.filter(
    (item) =>
      item.name.toLowerCase().includes(keyword) || item.path.toLowerCase().includes(keyword),
  );
});

/** 分组：按「今天 / 昨天 / 本周 / 更早」，组内保持后端给的倒序 */
function groupLabel(key: string): string {
  switch (key) {
    case "today":
      return t("keka.history.today");
    case "yesterday":
      return t("keka.history.yesterday");
    case "week":
      return t("keka.history.week");
    default:
      return t("keka.history.older");
  }
}

const groups = computed(() => {
  const now = new Date();
  const startOfToday = new Date(now.getFullYear(), now.getMonth(), now.getDate()).getTime() / 1000;
  const startOfYesterday = startOfToday - 86400;
  const startOfWeek = startOfToday - ((now.getDay() + 6) % 7) * 86400;

  const buckets: { key: string; items: HistoryItem[] }[] = [
    { key: "today", items: [] },
    { key: "yesterday", items: [] },
    { key: "week", items: [] },
    { key: "older", items: [] },
  ];
  for (const item of filtered.value) {
    if (item.at >= startOfToday) buckets[0].items.push(item);
    else if (item.at >= startOfYesterday) buckets[1].items.push(item);
    else if (item.at >= startOfWeek) buckets[2].items.push(item);
    else buckets[3].items.push(item);
  }
  return buckets.filter((bucket) => bucket.items.length);
});

function timeOf(at: number): string {
  const date = new Date(at * 1000);
  const pad = (n: number) => String(n).padStart(2, "0");
  return `${pad(date.getHours())}:${pad(date.getMinutes())}`;
}

async function activate(item: HistoryItem) {
  if (kind.value === "opened") {
    await openBrowse(item.path);
    emit("close");
  } else {
    await revealInFinder(item.path).catch(() => {});
  }
}

async function reveal(item: HistoryItem) {
  await revealInFinder(item.path).catch(() => {});
}

async function clearKind() {
  await historyClear(kind.value).catch(() => {});
  await refresh();
}
</script>

<template>
  <div v-if="open" class="backdrop" @click="emit('close')" />
  <aside v-if="open" class="drawer">
    <header class="drawer-head" data-tauri-drag-region>
      <span class="drawer-title">{{ t("keka.history.title") }}</span>
      <button type="button" class="close" :title="t('app.action.cancel')" @click="emit('close')">
        <svg width="9" height="9" viewBox="0 0 8 8" aria-hidden="true">
          <path d="M1 1l6 6M7 1L1 7" fill="none" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" />
        </svg>
      </button>
    </header>

    <div class="tabs">
      <button type="button" class="tab" :class="{ on: kind === 'opened' }" @click="kind = 'opened'">
        {{ t("keka.history.opened") }}
      </button>
      <button type="button" class="tab" :class="{ on: kind === 'created' }" @click="kind = 'created'">
        {{ t("keka.history.created") }}
      </button>
    </div>

    <div class="search-row">
      <input v-model="query" class="search" type="search" spellcheck="false" :placeholder="t('keka.history.search')" />
    </div>

    <div class="hlist">
      <template v-for="group in groups" :key="group.key">
        <div class="hgroup">{{ groupLabel(group.key) }}</div>
        <article
          v-for="item in group.items"
          :key="`${item.path}-${item.at}`"
          class="hrow"
          :title="item.path"
          @click="activate(item)"
        >
          <div class="hrow-main">
            <div class="hname">{{ item.name || basename(item.path) }}</div>
            <div class="hsub">{{ item.count }} · {{ humanSize(item.bytes) }}</div>
          </div>
          <span class="htime">{{ timeOf(item.at) }}</span>
          <button type="button" class="act" :title="t('keka.history.reveal')" @click.stop="reveal(item)">
            <svg width="12" height="12" viewBox="0 0 14 14" aria-hidden="true">
              <path d="M2 4.2h3.1l1.1-1.3h5.6c.6 0 1.1.5 1.1 1.1v6.3c0 .6-.5 1.1-1.1 1.1H2.1c-.6 0-1.1-.5-1.1-1.1V5.3c0-.6.5-1.1 1-1.1z" fill="none" stroke="currentColor" stroke-width="1.1" stroke-linejoin="round" />
            </svg>
          </button>
        </article>
      </template>

      <div v-if="!groups.length" class="hempty">{{ loading ? "…" : t("keka.history.empty") }}</div>
    </div>

    <footer class="drawer-foot">
      <button type="button" class="clear" :disabled="!list.length" @click="clearKind">
        {{ t("keka.history.clear") }}
      </button>
    </footer>
  </aside>
</template>

<style scoped>
.backdrop {
  position: absolute;
  inset: 0;
  z-index: 30;
  background: rgb(0 0 0 / 0.06);
}

.drawer {
  position: absolute;
  top: 0;
  right: 0;
  bottom: 0;
  z-index: 31;
  display: flex;
  flex-direction: column;
  width: 300px;
  border-left: 1px solid rgb(var(--ink-rgb) / 0.09);
  background: var(--bg-elevated);
  box-shadow: -8px 0 24px rgb(0 0 0 / 0.12);
}

.drawer-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  flex: 0 0 auto;
  height: 46px;
  padding: 0 10px 0 14px;
}

.drawer-title {
  font-size: 12.5px;
  font-weight: 600;
}

.close {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 20px;
  height: 20px;
  border: 0;
  border-radius: 5px;
  background: transparent;
  color: rgb(var(--ink-rgb) / 0.5);
  cursor: default;
}

.close:hover {
  background: rgb(var(--ink-rgb) / 0.08);
  color: rgb(var(--ink-rgb) / 0.8);
}

.tabs {
  display: flex;
  gap: 2px;
  flex: 0 0 auto;
  margin: 0 10px 8px;
  padding: 2px;
  border-radius: 7px;
  background: rgb(var(--ink-rgb) / 0.06);
}

.tab {
  flex: 1;
  height: 22px;
  border: 0;
  border-radius: 5px;
  background: transparent;
  color: rgb(var(--ink-rgb) / 0.6);
  font-size: 11.5px;
  cursor: default;
}

.tab.on {
  background: var(--bg-window);
  color: rgb(var(--ink-rgb) / 0.9);
  box-shadow: 0 1px 2px rgb(0 0 0 / 0.12);
}

.search-row {
  flex: 0 0 auto;
  padding: 0 10px 8px;
}

.search {
  width: 100%;
  height: 24px;
  padding: 0 8px;
  border: 1px solid rgb(var(--ink-rgb) / 0.12);
  border-radius: 6px;
  background: var(--bg-window);
  color: rgb(var(--ink-rgb) / 0.9);
  font-size: 11.5px;
  outline: none;
}

.search:focus {
  border-color: rgba(10, 132, 255, 0.55);
}

.hlist {
  flex: 1;
  min-height: 0;
  overflow-y: auto;
  padding: 0 6px 8px;
}

.hgroup {
  padding: 8px 8px 3px;
  color: rgb(var(--ink-rgb) / 0.4);
  font-size: 10.5px;
  font-weight: 600;
  letter-spacing: 0.02em;
}

.hrow {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 5px 8px;
  border-radius: 6px;
  cursor: default;
}

.hrow:hover {
  background: rgb(var(--ink-rgb) / 0.07);
}

.hrow-main {
  min-width: 0;
  flex: 1;
}

.hname {
  font-size: 12px;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}

.hsub {
  margin-top: 1px;
  color: rgb(var(--ink-rgb) / 0.42);
  font-size: 10.5px;
}

.htime {
  flex: 0 0 auto;
  color: rgb(var(--ink-rgb) / 0.36);
  font-size: 10.5px;
  font-variant-numeric: tabular-nums;
}

.act {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  flex: 0 0 auto;
  width: 18px;
  height: 18px;
  border: 0;
  border-radius: 4px;
  background: transparent;
  color: rgb(var(--ink-rgb) / 0.42);
  opacity: 0;
  cursor: default;
}

.hrow:hover .act {
  opacity: 1;
}

.act:hover {
  background: rgb(var(--ink-rgb) / 0.1);
  color: rgb(var(--ink-rgb) / 0.8);
}

.hempty {
  padding: 28px 12px;
  color: rgb(var(--ink-rgb) / 0.35);
  font-size: 11.5px;
  text-align: center;
}

.drawer-foot {
  display: flex;
  justify-content: flex-end;
  flex: 0 0 auto;
  padding: 8px 10px;
  border-top: 1px solid rgb(var(--ink-rgb) / 0.07);
}

.clear {
  height: 22px;
  padding: 0 9px;
  border: 1px solid rgb(var(--ink-rgb) / 0.12);
  border-radius: 6px;
  background: transparent;
  color: rgb(var(--ink-rgb) / 0.7);
  font-size: 11px;
  cursor: default;
}

.clear:hover:not(:disabled) {
  background: rgb(var(--ink-rgb) / 0.07);
}

.clear:disabled {
  opacity: 0.4;
}
</style>