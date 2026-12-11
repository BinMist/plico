import { defineConfig } from "vite";
import vue from "@vitejs/plugin-vue";

// Tauri 在开发时固定吃 1420 端口，端口被占就报错而不是悄悄换端口，
// 否则窗口会去连一个不存在的地址。
export default defineConfig({
  plugins: [vue()],
  clearScreen: false,
  server: {
    port: 1420,
    strictPort: true,
    watch: {
      ignored: ["**/src-tauri/**", "**/target/**"],
    },
  },
  build: {
    // Vite 8 默认用 oxc 压缩；显式指定 esbuild 反而要额外装依赖
    target: "safari16",
    sourcemap: false,
  },
});