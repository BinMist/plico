import { createApp } from "vue";
import { createPinia } from "pinia";
import App from "./App.vue";
import BrowseApp from "./BrowseApp.vue";
import SettingsApp from "./SettingsApp.vue";
import "./styles.css";

// 设置和归档浏览都是独立窗口：同一个 index.html，靠 query 分流
const view = new URLSearchParams(window.location.search).get("view");
const root = view === "settings" ? SettingsApp : view === "browse" ? BrowseApp : App;

createApp(root)
  .use(createPinia())
  .mount("#app");