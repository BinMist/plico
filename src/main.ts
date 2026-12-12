import { createApp } from "vue";
import { createPinia } from "pinia";
import App from "./App.vue";
import SettingsApp from "./SettingsApp.vue";
import "./styles.css";

// 设置是独立窗口：同一个 index.html，靠 query 分流
const isSettings = new URLSearchParams(window.location.search).get("view") === "settings";

createApp(isSettings ? SettingsApp : App)
  .use(createPinia())
  .mount("#app");