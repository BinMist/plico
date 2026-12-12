<script setup lang="ts">
/**
 * 「检查更新」的结果卡片。只在真的有新版本时出现，
 * 已是最新 / 出错都走提示条，不弹窗打扰。
 */
import { onMounted, onUnmounted } from "vue";
import type { UpdateInfo } from "../types";
import { t } from "../i18n";

const props = defineProps<{
  info: UpdateInfo;
  installing: boolean;
  progress: number;
}>();
const emit = defineEmits<{ (e: "install"): void; (e: "close"): void }>();

function onKeydown(event: KeyboardEvent) {
  if (event.key === "Escape") {
    event.preventDefault();
    emit("close");
  }
}

onMounted(() => window.addEventListener("keydown", onKeydown));
onUnmounted(() => window.removeEventListener("keydown", onKeydown));

const published = (value: string) => {
  if (!value) return "";
  const date = new Date(value);
  if (Number.isNaN(date.getTime())) return value;
  const pad = (n: number) => String(n).padStart(2, "0");
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())}`;
};

const notes = () => props.info.notes.trim();
</script>

<template>
  <div class="backdrop" @click.self="emit('close')">
    <section class="panel" role="dialog" :aria-label="t('update.aria')">
      <h2 class="title">{{ t("update.title", { version: info.latest }) }}</h2>
      <p class="sub">
        {{ t("update.current", { version: info.current }) }}
        <template v-if="published(info.publishedAt)"> · {{ published(info.publishedAt) }}</template>
      </p>
      <pre v-if="notes()" class="notes">{{ notes() }}</pre>
      <footer class="foot">
        <button class="mini-button" type="button" @click="emit('close')">
          {{ t("update.later") }}
        </button>
        <button
          class="primary-button"
          type="button"
          :disabled="installing"
          @click="emit('install')"
        >
          {{
            installing
              ? t("update.installing", { n: progress })
              : t("update.install")
          }}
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
  background: rgba(0, 0, 0, 0.16);
  z-index: 50;
}

.panel {
  width: min(360px, calc(100vw - 24px));
  max-height: calc(100vh - 24px);
  overflow: auto;
  padding: 16px 20px 14px;
  border-radius: 12px;
  background: var(--bg-content);
  box-shadow:
    0 0 0 0.5px rgba(0, 0, 0, 0.12),
    0 18px 48px rgba(0, 0, 0, 0.24);
}

.title {
  margin: 0;
  font-size: 13px;
  font-weight: 600;
}

.sub {
  margin: 4px 0 10px;
  font-size: 11px;
  color: var(--text-secondary);
}

.notes {
  max-height: 168px;
  margin: 0;
  padding: 8px 10px;
  overflow: auto;
  border-radius: 6px;
  background: rgba(0, 0, 0, 0.04);
  font-family: inherit;
  font-size: 11px;
  line-height: 1.55;
  color: var(--text);
  white-space: pre-wrap;
  word-break: break-word;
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
  border: 1px solid rgba(0, 0, 0, 0.12);
  border-radius: 6px;
  background: rgba(255, 255, 255, 0.9);
  color: var(--text);
  font-family: inherit;
  font-size: 12px;
  cursor: default;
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

@media (prefers-color-scheme: dark) {
  .panel {
    box-shadow:
      0 0 0 0.5px rgba(255, 255, 255, 0.14),
      0 18px 48px rgba(0, 0, 0, 0.6);
  }

  .mini-button {
    border-color: rgba(255, 255, 255, 0.16);
    background: rgba(255, 255, 255, 0.08);
  }

  .notes {
    background: rgba(255, 255, 255, 0.06);
  }
}

/* 主窗口现在常驻深色，弹层跟着走，不再看系统明暗 */
.backdrop { background: rgba(0, 0, 0, 0.45); }
.panel {
  background: #2c2c30;
  color: rgba(255, 255, 255, 0.92);
  border: 1px solid rgba(255, 255, 255, 0.1);
  box-shadow: 0 18px 48px rgba(0, 0, 0, 0.55);
}
.sub { color: rgba(255, 255, 255, 0.45); }
.input {
  border-color: rgba(255, 255, 255, 0.14);
  background: #3a3a3f;
  color: rgba(255, 255, 255, 0.92);
}
.input:focus {
  border-color: #0a84ff;
  box-shadow: 0 0 0 3px rgba(10, 132, 255, 0.25);
}
.mini-button {
  border-color: rgba(255, 255, 255, 0.14);
  background: rgba(255, 255, 255, 0.08);
  color: rgba(255, 255, 255, 0.88);
}
.primary-button { background: #0a84ff; }
.notes {
  background: rgba(255, 255, 255, 0.05);
  color: rgba(255, 255, 255, 0.75);
}
</style>