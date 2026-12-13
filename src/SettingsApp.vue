<script setup lang="ts">
/**
 * 设置窗口的入口：同一个 bundle，第二个窗口带 ?view=settings 启动。
 * 关掉窗口就是关掉设置，没有"保存"。
 */
import { onMounted } from "vue";
import { getCurrentWindow } from "@tauri-apps/api/window";
import SettingsDialog from "./components/SettingsDialog.vue";
import { usePrefsStore } from "./stores/prefs";

const prefs = usePrefsStore();

onMounted(() => {
  void prefs.load();
});

function close() {
  void getCurrentWindow().close();
}
</script>

<template>
  <SettingsDialog embedded @close="close" />
</template>

<style scoped>
:global(html),
:global(body),
:global(#app) {
  height: 100%;
  background: var(--bg-elevated);
}
</style>
