/**
 * 更新：检查与安装。
 *
 * 检查走「插件 → Gitee Release → version.json」三条，安装只走插件（minisign 验签）。
 * 从原来的 archive store 里拆出来，主窗口不再关心归档浏览，只关心"该不该提示升级"。
 */
import { defineStore } from "pinia";
import { relaunch } from "@tauri-apps/plugin-process";
import { checkUpdaterUpdate, checkUpdate as checkUpdateRequest, openExternalUrl } from "../api";
import type { UpdateInfo } from "../types";
import { t } from "../i18n";

interface State {
  update: UpdateInfo | null;
  checking: boolean;
  installing: boolean;
  progress: number;
  notice: string | null;
}

export const useUpdateStore = defineStore("update", {
  state: (): State => ({
    update: null,
    checking: false,
    installing: false,
    progress: 0,
    notice: null,
  }),

  actions: {
    /** 启动时静默检查：没新版就只飘一条提示，不弹卡片。 */
    async check(silent = false) {
      if (this.checking) return;
      this.checking = true;
      try {
        const info = await checkUpdateRequest();
        if (info.hasUpdate) {
          this.update = info;
        } else if (!silent) {
          this.notice = t("app.notice.upToDate", { version: info.current });
        }
      } catch (err) {
        if (!silent) {
          this.notice = t("update.failed", {
            error: err instanceof Error ? err.message : String(err),
          });
        }
      } finally {
        this.checking = false;
      }
    },

    /** 真的下载安装：插件验签、解包、替换、重启。 */
    async install() {
      if (this.installing) return;
      this.installing = true;
      this.progress = 0;
      try {
        const update = await checkUpdaterUpdate();
        if (!update) {
          const current = this.update?.current ?? "";
          this.update = null;
          this.notice = t("app.notice.upToDate", { version: current });
          return;
        }
        let total = 0;
        let done = 0;
        await update.downloadAndInstall((event) => {
          if (event.event === "Started") {
            total = event.data.contentLength ?? 0;
          } else if (event.event === "Progress") {
            done += event.data.chunkLength;
            this.progress = total ? Math.min(99, Math.round((done / total) * 100)) : 0;
          } else if (event.event === "Finished") {
            this.progress = 100;
          }
        });
        await relaunch();
      } catch (err) {
        this.notice = t("update.failed", {
          error: err instanceof Error ? err.message : String(err),
        });
      } finally {
        this.installing = false;
      }
    },

    async openPage(url: string) {
      try {
        await openExternalUrl(url);
        this.update = null;
      } catch (err) {
        this.notice = err instanceof Error ? err.message : String(err);
      }
    },
  },
});