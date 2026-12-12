<script setup lang="ts">
import { onMounted, onUnmounted, ref } from "vue";
import { t } from "../i18n";

const emit = defineEmits<{ (e: "submit", password: string): void; (e: "close"): void }>();

const value = ref("");
const input = ref<HTMLInputElement | null>(null);

function submit() {
  if (value.value.length === 0) return;
  emit("submit", value.value);
}

function onKeydown(event: KeyboardEvent) {
  if (event.key === "Escape") {
    event.preventDefault();
    emit("close");
  }
}

onMounted(() => {
  window.addEventListener("keydown", onKeydown);
  input.value?.focus();
});

onUnmounted(() => window.removeEventListener("keydown", onKeydown));
</script>

<template>
  <div class="backdrop" @click.self="emit('close')">
    <section class="panel" role="dialog" :aria-label="t('password.title')">
      <h2 class="title">{{ t("password.title") }}</h2>
      <p class="sub">{{ t("password.sub") }}</p>
      <input
        ref="input"
        v-model="value"
        class="input"
        type="password"
        :placeholder="t('password.placeholder')"
        autocomplete="off"
        spellcheck="false"
        @keydown.enter.prevent="submit"
      />
      <footer class="foot">
        <button class="mini-button" type="button" @click="emit('close')">
          {{ t("password.later") }}
        </button>
        <button class="primary-button" type="button" :disabled="!value" @click="submit">
          {{ t("password.unlock") }}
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
  width: 320px;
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
  margin: 4px 0 12px;
  font-size: 11px;
  color: var(--text-secondary);
}

.input {
  width: 100%;
  height: 24px;
  padding: 0 8px;
  border: 1px solid rgba(0, 0, 0, 0.12);
  border-radius: 6px;
  background: var(--bg-content);
  font-family: inherit;
  font-size: 12px;
  color: var(--text);
  outline: none;
}

.input:focus {
  border-color: AccentColor;
  box-shadow: 0 0 0 3px var(--accent-soft);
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

  .input {
    border-color: rgba(255, 255, 255, 0.16);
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