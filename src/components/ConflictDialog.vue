<script setup lang="ts">
/**
 * 同名文件询问。
 *
 * 后端解压线程碰到撞名会停下来发 `job://conflict`，这里给出选择后它才继续。
 * 同一时间可能有多个任务各问一句，所以排队；先答先走。
 */
import { computed, onMounted, onUnmounted, ref } from "vue";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { answerConflict } from "../api";
import { t } from "../i18n";

interface Question {
  jobId: string;
  path: string;
}

const queue = ref<Question[]>([]);
const applyAll = ref(false);
let off: UnlistenFn | null = null;

const current = computed(() => queue.value[0] ?? null);

const fileName = computed(() => {
  const path = current.value?.path ?? "";
  const idx = path.lastIndexOf("/");
  return idx >= 0 ? path.slice(idx + 1) : path;
});

const parentDir = computed(() => {
  const path = current.value?.path ?? "";
  const idx = path.lastIndexOf("/");
  return idx > 0 ? path.slice(0, idx) : path;
});

function reply(choice: "overwrite" | "skip" | "rename") {
  const question = current.value;
  if (!question) return;
  void answerConflict(question.jobId, choice, applyAll.value);
  queue.value = queue.value.slice(1);
  if (queue.value.length === 0) applyAll.value = false;
}

function onKeydown(event: KeyboardEvent) {
  if (!current.value) return;
  if (event.key === "Escape") {
    event.preventDefault();
    // Esc 等于「保留两者」：不丢数据，也不拦着任务
    reply("rename");
  }
}

onMounted(async () => {
  window.addEventListener("keydown", onKeydown);
  off = await listen<Question>("job://conflict", (event) => {
    // 同一个任务重复问同一个文件时只留一条，避免连点出双份
    if (queue.value.some((item) => item.jobId === event.payload.jobId && item.path === event.payload.path)) {
      return;
    }
    queue.value = [...queue.value, event.payload];
  });
});

onUnmounted(() => {
  window.removeEventListener("keydown", onKeydown);
  off?.();
});
</script>

<template>
  <div v-if="current" class="backdrop">
    <section class="panel" role="dialog" aria-modal="true" :aria-label="t('conflict.title')">
      <h2 class="title">{{ t("conflict.title") }}</h2>
      <p class="sub">{{ t("conflict.sub") }}</p>
      <p class="name" :title="parentDir">{{ fileName }}</p>
      <p class="where">{{ parentDir }}</p>

      <label class="all">
        <input v-model="applyAll" type="checkbox" />
        <span>{{ t("conflict.all") }}</span>
      </label>

      <footer class="foot">
        <button class="mini-button" type="button" @click="reply('skip')">
          {{ t("conflict.skip") }}
        </button>
        <button class="mini-button" type="button" @click="reply('rename')">
          {{ t("conflict.rename") }}
        </button>
        <button class="primary-button" type="button" @click="reply('overwrite')">
          {{ t("conflict.overwrite") }}
        </button>
      </footer>
    </section>
  </div>
</template>

<style scoped>
.backdrop {
  position: fixed;
  inset: 0;
  display: flex;
  align-items: center;
  justify-content: center;
  background: rgba(0, 0, 0, 0.45);
  z-index: 60;
}

.panel {
  width: 340px;
  padding: 16px 20px 14px;
  border-radius: 12px;
  background: #2c2c30;
  color: rgba(255, 255, 255, 0.92);
  border: 1px solid rgba(255, 255, 255, 0.1);
  box-shadow: 0 18px 48px rgba(0, 0, 0, 0.55);
}

.title {
  margin: 0;
  font-size: 13px;
  font-weight: 600;
}

.sub {
  margin: 4px 0 10px;
  font-size: 11px;
  color: rgba(255, 255, 255, 0.45);
}

.name {
  margin: 0;
  font-size: 12px;
  font-weight: 600;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.where {
  margin: 2px 0 0;
  font-size: 11px;
  color: rgba(255, 255, 255, 0.45);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.all {
  display: flex;
  align-items: center;
  gap: 6px;
  margin-top: 14px;
  font-size: 11px;
  color: rgba(255, 255, 255, 0.7);
}

.all input {
  width: 13px;
  height: 13px;
  margin: 0;
}

.foot {
  display: flex;
  justify-content: flex-end;
  gap: 8px;
  margin-top: 14px;
}

.mini-button {
  height: 24px;
  padding: 0 12px;
  border: 1px solid rgba(255, 255, 255, 0.14);
  border-radius: 6px;
  background: rgba(255, 255, 255, 0.08);
  color: rgba(255, 255, 255, 0.88);
  font-family: inherit;
  font-size: 12px;
  cursor: default;
}

.primary-button {
  height: 24px;
  padding: 0 16px;
  border: none;
  border-radius: 6px;
  background: #0a84ff;
  color: #fff;
  font-family: inherit;
  font-size: 12px;
  font-weight: 500;
  cursor: default;
}
</style>