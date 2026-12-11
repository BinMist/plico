<script setup lang="ts">
/**
 * 设置面板（⌘,）。做成 sheet 而不是单独窗口：
 * 设置项不多，单独一个窗口反而多一层窗口管理；Keka 也是同窗口弹面板。
 *
 * 每改一项就立刻落盘，没有「保存」按钮——macOS 上大部分偏好面板都这样。
 */
import { onMounted, onUnmounted } from "vue";
import { FORMATS } from "../formats";
import { t } from "../i18n";
import { usePrefsStore } from "../stores/prefs";
import type { ConflictPolicy } from "../stores/prefs";

const emit = defineEmits<{ (e: "close"): void }>();
const prefs = usePrefsStore();

const TEMP_OPTIONS = [
  { value: 0, label: () => t("settings.tempKeep.never") },
  { value: 1, label: () => t("settings.tempKeep.day") },
  { value: 3, label: () => t("settings.tempKeep.days", { n: 3 }) },
  { value: 7, label: () => t("settings.tempKeep.days", { n: 7 }) },
  { value: 30, label: () => t("settings.tempKeep.days", { n: 30 }) },
];

function setLocale(value: string) {
  void prefs.patch({ locale: value as "system" | "zh" | "en" });
}

function setConflict(value: string) {
  void prefs.patch({ conflict: value as ConflictPolicy });
}

function setFormat(value: string) {
  void prefs.patch({ defaultFormat: value });
}

function setTempKeep(value: string) {
  void prefs.patch({ tempKeepDays: Number(value) });
}

function toggle(key: "autoCheckUpdate" | "showPathHint" | "revealAfterExtract" | "excludeMac" | "verify", value: boolean) {
  void prefs.patch({ [key]: value } as never);
}

function onKeydown(event: KeyboardEvent) {
  if (event.key === "Escape") {
    event.preventDefault();
    emit("close");
  }
}

onMounted(() => window.addEventListener("keydown", onKeydown));
onUnmounted(() => window.removeEventListener("keydown", onKeydown));
</script>

<template>
  <div class="sheet-backdrop" @click.self="emit('close')">
    <section class="sheet" role="dialog" :aria-label="t('settings.aria')">
      <header class="sheet-head">
        <h2 class="sheet-title">{{ t("settings.title") }}</h2>
      </header>

      <div class="sheet-body">
        <p class="pref-section">{{ t("settings.section.general") }}</p>

        <div class="pref-row">
          <span class="pref-label">{{ t("settings.locale") }}</span>
          <select
            class="popup"
            :value="prefs.locale"
            @change="setLocale(($event.target as HTMLSelectElement).value)"
          >
            <option value="system">{{ t("settings.locale.system") }}</option>
            <option value="zh">{{ t("settings.locale.zh") }}</option>
            <option value="en">{{ t("settings.locale.en") }}</option>
          </select>
        </div>

        <label class="pref-row">
          <span class="pref-label">{{ t("settings.autoUpdate") }}</span>
          <input
            class="check"
            type="checkbox"
            :checked="prefs.autoCheckUpdate"
            @change="toggle('autoCheckUpdate', ($event.target as HTMLInputElement).checked)"
          />
        </label>

        <label class="pref-row">
          <span class="pref-label">{{ t("settings.showPathHint") }}</span>
          <input
            class="check"
            type="checkbox"
            :checked="prefs.showPathHint"
            @change="toggle('showPathHint', ($event.target as HTMLInputElement).checked)"
          />
        </label>

        <p class="pref-section">{{ t("settings.section.extract") }}</p>

        <div class="pref-row">
          <span class="pref-label">{{ t("settings.conflict") }}</span>
          <select
            class="popup is-wide"
            :value="prefs.conflict"
            @change="setConflict(($event.target as HTMLSelectElement).value)"
          >
            <option value="rename">{{ t("settings.conflict.rename") }}</option>
            <option value="skip">{{ t("settings.conflict.skip") }}</option>
            <option value="overwrite">{{ t("settings.conflict.overwrite") }}</option>
          </select>
        </div>

        <label class="pref-row">
          <span class="pref-label">{{ t("settings.reveal") }}</span>
          <input
            class="check"
            type="checkbox"
            :checked="prefs.revealAfterExtract"
            @change="toggle('revealAfterExtract', ($event.target as HTMLInputElement).checked)"
          />
        </label>

        <p class="pref-section">{{ t("settings.section.compress") }}</p>

        <div class="pref-row">
          <span class="pref-label">{{ t("settings.defaultFormat") }}</span>
          <select
            class="popup"
            :value="prefs.defaultFormat"
            @change="setFormat(($event.target as HTMLSelectElement).value)"
          >
            <option v-for="item in FORMATS" :key="item.value" :value="item.value">
              {{ item.value.toUpperCase() }}
            </option>
          </select>
        </div>

        <label class="pref-row">
          <span class="pref-label">{{ t("settings.excludeMac") }}</span>
          <input
            class="check"
            type="checkbox"
            :checked="prefs.excludeMac"
            @change="toggle('excludeMac', ($event.target as HTMLInputElement).checked)"
          />
        </label>

        <label class="pref-row">
          <span class="pref-label">{{ t("settings.verify") }}</span>
          <input
            class="check"
            type="checkbox"
            :checked="prefs.verify"
            @change="toggle('verify', ($event.target as HTMLInputElement).checked)"
          />
        </label>

        <p class="pref-section">{{ t("settings.section.maintenance") }}</p>

        <div class="pref-row">
          <span class="pref-label">{{ t("settings.tempKeep") }}</span>
          <select
            class="popup"
            :value="String(prefs.tempKeepDays)"
            @change="setTempKeep(($event.target as HTMLSelectElement).value)"
          >
            <option v-for="item in TEMP_OPTIONS" :key="item.value" :value="String(item.value)">
              {{ item.label() }}
            </option>
          </select>
        </div>
      </div>

      <footer class="sheet-foot">
        <p class="foot-note">{{ t("settings.foot.hint") }}</p>
        <button class="primary-button" type="button" @click="emit('close')">
          {{ t("settings.done") }}
        </button>
      </footer>
    </section>
  </div>
</template>

<style scoped>
.sheet-backdrop {
  position: fixed;
  inset: 0;
  padding: 12px;
  display: flex;
  align-items: center;
  justify-content: center;
  background: rgba(0, 0, 0, 0.16);
  z-index: 45;
}

.sheet {
  /* 主窗口最窄 340：面板不能比窗口还宽，窄窗下贴着边站 */
  width: min(380px, calc(100vw - 24px));
  max-height: calc(100vh - 24px);
  display: flex;
  flex-direction: column;
  border-radius: 12px;
  background: var(--bg-content);
  box-shadow:
    0 0 0 0.5px rgba(0, 0, 0, 0.12),
    0 18px 48px rgba(0, 0, 0, 0.24);
  overflow: hidden;
}

.sheet-head {
  flex: none;
  padding: 14px 16px 6px;
}

.sheet-title {
  margin: 0;
  font-size: 13px;
  font-weight: 600;
}

.sheet-body {
  flex: 1;
  min-height: 0;
  overflow: auto;
  padding: 0 16px 12px;
}

.pref-section {
  margin: 12px 0 6px;
  font-size: 11px;
  font-weight: 600;
  color: var(--text-secondary);
}

.pref-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  min-height: 26px;
  padding: 2px 0;
}

.pref-label {
  font-size: 12px;
  color: var(--text);
}

.popup {
  height: 22px;
  min-width: 108px;
  max-width: 190px;
  padding: 0 4px;
  border: 1px solid rgba(0, 0, 0, 0.12);
  border-radius: 5px;
  background: var(--bg-content);
  font-family: inherit;
  font-size: 11px;
  color: var(--text);
  cursor: default;
}

.popup.is-wide {
  max-width: 200px;
}

.check {
  width: 14px;
  height: 14px;
  margin: 0;
  accent-color: var(--accent);
  cursor: default;
}

.sheet-foot {
  flex: none;
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  padding: 10px 16px 12px;
}

.foot-note {
  margin: 0;
  font-size: 10px;
  color: var(--text-tertiary, rgba(0, 0, 0, 0.38));
}

@media (prefers-color-scheme: dark) {
  .popup {
    border-color: rgba(255, 255, 255, 0.14);
  }
}
</style>