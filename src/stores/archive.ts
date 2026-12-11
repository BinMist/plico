import { defineStore } from "pinia";
import { listen } from "@tauri-apps/api/event";
import { relaunch } from "@tauri-apps/plugin-process";
import { getVersion } from "@tauri-apps/api/app";
import type { CreateFormat, CreateOptions } from "../api";
import {
  cancelJob,
  checkUpdaterUpdate,
  checkUpdate as checkUpdateRequest,
  createArchive,
  extractArchive,
  historyClear,
  historyList,
  listArchive,
  openExternalUrl,
  readArchiveInfo,
  readEntry,
} from "../api";
import type { History } from "../api";
import type { ArchiveInfo, Entry, SortField, UpdateInfo } from "../types";
import { highlight, langOf } from "../highlight";
import { t } from "../i18n";
import { usePrefsStore } from "./prefs";

interface JobState {
  id: string;
  filesDone: number;
  filesTotal: number;
  bytesDone: number;
  bytesTotal: number;
  current: string;
}

export type PreviewKind = "text" | "image" | "pdf" | "unsupported";

/** 预览面板状态。内容不落临时文件：图片走 data URL，PDF 走 blob URL，关闭即释放。 */
export interface PreviewState {
  entry: Entry;
  kind: PreviewKind;
  text?: string;
  /** 已转义的高亮 HTML；为空时退回 `text` 原样显示 */
  html?: string;
  url?: string;
  truncated: boolean;
  loading: boolean;
  error?: string;
}

/** 每页条数。条目过万时靠它分批过 IPC，前端列表再做窗口化。 */
export const PAGE_SIZE = 500;

const TEXT_EXT = new Set([
  "txt", "md", "markdown", "json", "jsonc", "js", "mjs", "cjs", "ts", "tsx", "jsx",
  "css", "scss", "less", "html", "htm", "xml", "svg", "yml", "yaml", "toml", "ini",
  "conf", "cfg", "log", "csv", "tsv", "rs", "py", "java", "kt", "c", "h", "cpp", "hpp",
  "go", "rb", "php", "sh", "zsh", "bash", "sql", "gradle", "properties", "env", "gitignore",
]);

const IMAGE_EXT = new Set(["png", "jpg", "jpeg", "gif", "webp", "bmp", "ico", "avif"]);

export type ViewKind = "archive" | "opened" | "created";

interface State {
  /** 侧栏当前选中的视图；历史视图下 path 仍保留，方便切回来 */
  view: ViewKind;
  history: History;
  path: string | null;
  info: ArchiveInfo | null;
  /** 收起的目录路径（归档内相对路径），参与服务端视图计算 */
  collapsed: string[];
  /** 条目总数，来自 archive_list 的 total（筛选后是命中数） */
  total: number;
  /** 页号 → 该页条目。没加载的页不占位置，列表渲染成空白占位。 */
  pages: Record<number, Entry[]>;
  loadingPages: number[];
  /** 筛选/排序每变一次就加一，用来丢弃迟到的旧响应 */
  viewId: number;
  query: string;
  sort: SortField;
  desc: boolean;
  selection: string[];
  preview: PreviewState | null;
  loading: boolean;
  error: string | null;
  job: JobState | null;
  /** 当前任务是解压还是压缩，决定进度文案与完成提示 */
  jobKind: "extract" | "create";
  /** 加密归档的密码，解开后本次会话内复用 */
  password: string | null;
  /** 等用户输入密码 */
  needPassword: boolean;
  /** 压缩任务的目标文件，完成后自动打开 */
  jobDest: string | null;
  notice: string | null;
  /** 有新版本时填充，非 null 就弹更新卡片 */
  update: UpdateInfo | null;
  updateChecking: boolean;
  /** 更新包下载中 */
  updateInstalling: boolean;
  /** 下载进度 0–100 */
  updateProgress: number;
}

interface ProgressPayload {
  jobId: string;
  filesDone: number;
  filesTotal: number;
  bytesDone: number;
  bytesTotal: number;
  current: string;
}

interface DonePayload {
  jobId: string;
  files: number;
  bytes: number;
  skipped: number;
  unsafeEntries: number;
  /** 压缩任务实际落盘路径（同名会加序号），解压不带 */
  dest?: string;
  /** 压成了几卷，0 或缺失表示没分割 */
  parts?: number;
  /** 实际产生的所有文件（分卷各段 / each 模式的多个包） */
  outputs?: string[];
  /** 已删除的源个数 */
  deleted?: number;
}

interface ErrorPayload {
  jobId: string;
  message: string;
}

function extensionOf(path: string): string {
  const name = path.split("/").pop() ?? path;
  const dot = name.lastIndexOf(".");
  return dot > 0 ? name.slice(dot + 1).toLowerCase() : "";
}

function base64ToBytes(base64: string): Uint8Array {
  const binary = atob(base64);
  const bytes = new Uint8Array(binary.length);
  for (let i = 0; i < binary.length; i += 1) bytes[i] = binary.charCodeAt(i);
  return bytes;
}

export const useArchiveStore = defineStore("archive", {
  state: (): State => ({
    view: "archive" as ViewKind,
    history: { opened: [], created: [] } as History,
    path: null,
    info: null,
    collapsed: [],
    total: 0,
    pages: {},
    loadingPages: [],
    viewId: 0,
    query: "",
    sort: null,
    desc: false,
    selection: [],
    preview: null,
    loading: false,
    error: null,
    job: null,
    jobKind: "extract",
    password: null,
    needPassword: false,
    jobDest: null,
    notice: null,
    update: null,
    updateChecking: false,
    updateInstalling: false,
    updateProgress: 0,
  }),

  getters: {
    isEmpty: (state) => !state.path && !state.loading,
    entryCount: (state) => state.total,
    title: (state) => (state.path ? state.path.split("/").pop() ?? state.path : "Plico"),
    busy: (state) => state.job !== null,
    extracting: (state) => state.job !== null,
    filtered: (state) => state.query.trim().length > 0,
    percent: (state) => {
      if (!state.job) return 0;
      if (state.job.bytesTotal === 0) return 0;
      return Math.min(100, (state.job.bytesDone / state.job.bytesTotal) * 100);
    },
  },

  actions: {
    /** 侧栏三个入口：当前归档 / 最近打开 / 压缩记录 */
    showView(view: ViewKind) {
      this.view = view;
      if (view !== "archive") {
        this.closePreview();
        void this.loadHistory();
      }
    },

    async loadHistory() {
      try {
        this.history = await historyList();
      } catch (err) {
        this.error = err instanceof Error ? err.message : String(err);
      }
    },

    async clearHistory(kind: "opened" | "created") {
      try {
        await historyClear(kind);
        this.history = {
          opened: kind === "opened" ? [] : this.history.opened,
          created: kind === "created" ? [] : this.history.created,
        };
      } catch (err) {
        this.error = err instanceof Error ? err.message : String(err);
      }
    },

    async open(path: string) {
      this.view = "archive";
      this.loading = true;
      this.error = null;
      this.pages = {};
      this.total = 0;
      this.loadingPages = [];
      this.selection = [];
      this.closePreview();
      try {
        // info 只读头部，第一页随后就取；两万条目也不会一次性塞过 IPC
        const info = await readArchiveInfo(path);
        this.path = path;
        this.info = info;
        this.password = null;
        // 普通加密包条目表是明文的，先问密码省得每次报错；
        // 加密头（-mhe=on）连文件名都读不到，必须等密码才能列目录
        this.needPassword = info.encrypted;
        this.query = "";
        this.sort = null;
        this.desc = false;
        this.collapsed = [];
        this.viewId += 1;
        // 加密头还没解锁时条目表为空，先别去取，免得闪「没有匹配的条目」
        if (!(info.headerEncrypted && info.entryCount === 0)) await this.loadPage(0);
      } catch (err) {
        this.error = err instanceof Error ? err.message : String(err);
        this.path = null;
        this.info = null;
        this.total = 0;
        this.pages = {};
      } finally {
        this.loading = false;
      }
    },

    /** 取第 index 条；所在页还没回来就是 undefined，列表渲染占位行。 */
    entryAt(index: number): Entry | undefined {
      const page = this.pages[Math.floor(index / PAGE_SIZE)];
      return page ? page[index % PAGE_SIZE] : undefined;
    },

    /** 目录行点击三角：收起/展开，重新拉一遍视图。 */
    toggleCollapse(path: string) {
      const index = this.collapsed.indexOf(path);
      if (index >= 0) this.collapsed.splice(index, 1);
      else this.collapsed.push(path);
      // 刚收起：子树里的选中项看不见了，一并清掉；刚展开：选中项原样留着
      if (this.collapsed.includes(path)) {
        this.selection = this.selection.filter(
          (item) => item !== path && !item.startsWith(`${path}/`),
        );
      }
      this.refreshView(true);
    },

    isCollapsed(path: string): boolean {
      return this.collapsed.includes(path);
    },

    /** 收起所有顶层目录：整棵树只剩最外面一层。 */
    collapseAll() {
      const dirs: string[] = [];
      for (const page of Object.values(this.pages)) {
        for (const entry of page) {
          if (entry.isDir) dirs.push(entry.path);
        }
      }
      if (dirs.length === 0) return;
      const depth = (path: string) => path.split("/").length;
      const shallowest = Math.min(...dirs.map(depth));
      this.collapsed = dirs.filter((path) => depth(path) === shallowest);
      this.refreshView();
    },

    expandAll() {
      if (this.collapsed.length === 0) return;
      this.collapsed = [];
      this.refreshView();
    },

    /** 折叠或筛选变了之后回到第一页重取。 */
    refreshView(keepSelection = false) {
      if (!keepSelection) this.selection = [];
      this.pages = {};
      this.loadingPages = [];
      this.viewId += 1;
      this.total = 0;
      this.ensureRange(0, PAGE_SIZE);
    },

    /** 保证 [start, end) 落在的页都已请求过。滚动时每帧调用，靠页号去重。 */
    ensureRange(start: number, end: number) {
      if (!this.path) return;
      const first = Math.max(0, Math.floor(start / PAGE_SIZE));
      const last = Math.floor(Math.max(start, end - 1) / PAGE_SIZE);
      for (let page = first; page <= last; page += 1) {
        if (this.pages[page] !== undefined) continue;
        if (this.loadingPages.includes(page)) continue;
        void this.loadPage(page);
      }
    },

    async loadPage(page: number) {
      if (!this.path) return;
      const viewId = this.viewId;
      this.loadingPages.push(page);
      try {
        const result = await listArchive(
          this.path,
          page * PAGE_SIZE,
          PAGE_SIZE,
          this.query,
          this.sort,
          this.desc,
          this.collapsed,
          this.password,
        );
        // 筛选/排序已经变了，这页是过期数据，丢掉
        if (viewId !== this.viewId) return;
        this.total = result.total;
        this.pages = { ...this.pages, [page]: result.entries };
      } catch (err) {
        this.error = err instanceof Error ? err.message : String(err);
      } finally {
        this.loadingPages = this.loadingPages.filter((p) => p !== page);
      }
    },

    /** 换筛选条件：清空已加载页，重新从第一页取。 */
    async setQuery(query: string) {
      if (query === this.query) return;
      this.query = query;
      await this.reloadView();
    },

    async setSort(field: Exclude<SortField, null>) {
      if (this.sort === field) {
        this.desc = !this.desc;
      } else {
        this.sort = field;
        this.desc = false;
      }
      await this.reloadView();
    },

    async reloadView() {
      this.viewId += 1;
      this.pages = {};
      this.loadingPages = [];
      this.selection = [];
      this.closePreview();
      await this.ensureRange(0, PAGE_SIZE);
    },

    select(path: string, additive = false) {
      if (!additive) {
        this.selection = [path];
        return;
      }
      this.selection = this.selection.includes(path)
        ? this.selection.filter((p) => p !== path)
        : [...this.selection, path];
    },

    selectAllLoaded() {
      const paths: string[] = [];
      for (const page of Object.values(this.pages)) {
        for (const entry of page) if (!entry.isDir) paths.push(entry.path);
      }
      this.selection = paths;
    },

    clearSelection() {
      this.selection = [];
    },

    /** 打开预览。目录、超限的二进制直接走提示分支，不浪费一次读盘。 */
    async openPreview(entry: Entry) {
      if (entry.isDir || !this.path) return;
      const ext = extensionOf(entry.path);
      const kind: PreviewKind = IMAGE_EXT.has(ext)
        ? "image"
        : ext === "pdf"
          ? "pdf"
          : TEXT_EXT.has(ext)
            ? "text"
            : "unsupported";

      const state: PreviewState = {
        entry,
        kind,
        truncated: false,
        loading: kind !== "unsupported",
      };
      this.preview = state;
      if (kind === "unsupported") return;

      try {
        const result = await readEntry(
          this.path,
          entry.path,
          undefined,
          this.password ?? undefined,
        );
        const bytes = base64ToBytes(result.base64);

        if (kind === "text") {
          // 后缀是文本但内容不是合法 UTF-8：按二进制处理，别渲染乱码
          if (!result.isText) {
            this.preview = { ...state, kind: "unsupported", loading: false };
            return;
          }
          const text = new TextDecoder("utf-8").decode(bytes);
          this.preview = {
            ...state,
            text,
            html: highlight(text, langOf(entry.path)) ?? undefined,
            truncated: result.truncated,
            loading: false,
          };
          return;
        }

        const mime =
          kind === "pdf"
            ? "application/pdf"
            : `image/${ext === "jpg" ? "jpeg" : ext}`;
        const blob = new Blob([bytes as BlobPart], { type: mime });
        this.preview = {
          ...state,
          url: URL.createObjectURL(blob),
          truncated: result.truncated,
          loading: false,
        };
      } catch (err) {
        const message = err instanceof Error ? err.message : String(err);
        if (message.includes("密码")) this.rejectPassword();
        this.preview = { ...state, loading: false, error: message };
      }
    },

    closePreview() {
      if (this.preview?.url) URL.revokeObjectURL(this.preview.url);
      this.preview = null;
    },

    async extractTo(dest: string, only?: string[]) {
      if (!this.path) return;
      this.notice = null;
      try {
        const id = await extractArchive(
          this.path,
          dest,
          // 冲突策略来自设置面板，默认「保留两者」
          usePrefsStore().conflict,
          only,
          this.password ?? undefined,
        );
        this.jobKind = "extract";
        this.jobDest = null;
        this.job = {
          id,
          filesDone: 0,
          filesTotal: only?.length ?? 0,
          bytesDone: 0,
          bytesTotal: only ? 0 : this.info?.totalSize ?? 0,
          current: "",
        };
      } catch (err) {
        this.error = err instanceof Error ? err.message : String(err);
      }
    },

    /** 压缩一组源路径到 dest；进度复用 job:// 事件。 */
    async create(
      dest: string,
      sources: string[],
      format: CreateFormat,
      level: number,
      options: CreateOptions = {},
    ) {
      this.notice = null;
      this.error = null;
      try {
        const id = await createArchive(sources, dest, format, level, options);
        this.jobKind = "create";
        this.jobDest = dest;
        this.job = {
          id,
          filesDone: 0,
          filesTotal: sources.length,
          bytesDone: 0,
          bytesTotal: 0,
          current: "",
        };
      } catch (err) {
        this.error = err instanceof Error ? err.message : String(err);
      }
    },

    /** 用户提交密码：记住并关掉弹窗；之前失败的预览由调用方决定是否重试。 */
    setPassword(password: string) {
      this.password = password;
      this.needPassword = false;
      this.error = null;
      // 加密头的包这一刻才拿得到条目表：带着密码重读 info 再取第一页
      if (this.path && this.info?.headerEncrypted && this.info.entryCount === 0) {
        void this.unlockHeader();
      }
    },

    /** 加密头解锁：重读 info 与列表。 */
    async unlockHeader() {
      if (!this.path) return;
      const viewId = this.viewId;
      this.loading = true;
      try {
        const info = await readArchiveInfo(this.path, this.password);
        if (viewId !== this.viewId) return;
        this.info = info;
        this.pages = {};
        this.total = 0;
        this.viewId += 1;
        await this.loadPage(0);
      } catch (err) {
        this.error = err instanceof Error ? err.message : String(err);
        this.needPassword = true;
      } finally {
        this.loading = false;
      }
    },

    /** 密码被拒（解压或预览时报“密码错误”），重新问一次。 */
    rejectPassword() {
      this.password = null;
      this.needPassword = true;
    },

      /** 检查更新：只在真有新版时弹卡片，最新/出错都走提示条。 */
    /**
     * 检查更新：先问 latest.json（能直接装），问不到再退回 Gitee Release（只能看说明）。
     *
     * 两条路都要，是因为 latest.json 是我们自己发的静态文件，可能落后于 Release；
     * 反过来 Release API 有限流，不能当唯一入口。
     */
    async checkUpdate() {
      if (this.updateChecking) return;
      this.updateChecking = true;
      this.error = null;
      try {
        const current = await getVersion();
        const installable = await checkUpdaterUpdate().catch(() => null);
        if (installable) {
          this.update = {
            current,
            latest: installable.version,
            notes: installable.body ?? "",
            hasUpdate: true,
            publishedAt: new Date().toISOString(),
            url: "https://gitee.com/binsail/plico/releases/latest",
          };
          return;
        }
        const info = await checkUpdateRequest();
        if (info.hasUpdate) this.update = info;
        else this.notice = t("app.notice.upToDate", { version: info.current });
      } catch (err) {
        this.error = err instanceof Error ? err.message : String(err);
      } finally {
        this.updateChecking = false;
      }
    },

    /**
     * 应用内更新：latest.json + 签名校验，下载完直接替换 app 并重启。
     *
     * 和 checkUpdate 是两条路：这条拿不到更新（比如 latest.json 还没发）就退回提示，
     * 不报错——用户点的是「下载并安装」，没有就是没有。
     */
    async installUpdate() {
      if (this.updateInstalling) return;
      this.updateInstalling = true;
      this.updateProgress = 0;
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
            this.updateProgress = total ? Math.min(99, Math.round((done / total) * 100)) : 0;
          } else if (event.event === "Finished") {
            this.updateProgress = 100;
          }
        });
        await relaunch();
      } catch (err) {
        this.error = t("update.failed", {
          error: err instanceof Error ? err.message : String(err),
        });
      } finally {
        this.updateInstalling = false;
      }
    },

    async openUpdatePage(url: string) {
      try {
        await openExternalUrl(url);
        this.update = null;
      } catch (err) {
        this.error = err instanceof Error ? err.message : String(err);
      }
    },

  async cancel() {
      if (!this.job) return;
      await cancelJob(this.job.id);
    },

    /** 事件只注册一次，由 App 在挂载时调用。 */
    bindJobEvents() {
      void listen<ProgressPayload>("job://progress", (event) => {
        if (!this.job || event.payload.jobId !== this.job.id) return;
        this.job = { ...this.job, ...event.payload };
      });

      void listen<DonePayload>("job://done", (event) => {
        if (!this.job || event.payload.jobId !== this.job.id) return;
        const { files, skipped, unsafeEntries } = event.payload;
        const kind = this.jobKind;
        // 以服务端返回的实际路径为准：同名时它已经变成 `xxx (1).zip`
        const dest = event.payload.dest ?? this.jobDest;
        this.job = null;
        this.jobDest = null;

        if (kind === "create") {
          const name = dest ? (dest.split("/").pop() ?? dest) : t("create.defaultName");
          const volumes = event.payload.parts ?? 0;
          const outputs = event.payload.outputs ?? [];
          const deleted = event.payload.deleted ?? 0;
          const parts = [
            outputs.length > 1
              ? t("app.job.createdEach", { n: outputs.length, count: files })
              : volumes > 1
                ? t("app.job.createdSplit", { name, n: volumes, count: files })
                : t("app.job.created", { name, n: files }),
          ];
          if (skipped) parts.push(t("app.job.symlinks", { n: skipped }));
          if (deleted) parts.push(t("app.job.deleted", { n: deleted }));
          this.notice = parts.join("，");
          if (dest) void this.open(dest);
          return;
        }

        const parts = [t("app.job.extracted", { n: files })];
        if (skipped) parts.push(t("app.job.skipped", { n: skipped }));
        if (unsafeEntries) parts.push(t("app.job.unsafe", { n: unsafeEntries }));
        this.notice = parts.join("，");
      });

      void listen<ErrorPayload>("job://error", (event) => {
        if (!this.job || event.payload.jobId !== this.job.id) return;
        this.error = event.payload.message;
        this.job = null;
        this.jobDest = null;
        // 密码错了就再问一次，而不是让用户对着一句“密码错误”发呆
        if (event.payload.message.includes("密码")) this.rejectPassword();
      });
    },

    reset() {
      this.closePreview();
      this.path = null;
      this.info = null;
      this.total = 0;
      this.pages = {};
      this.loadingPages = [];
      this.selection = [];
      this.query = "";
      this.sort = null;
      this.desc = false;
      this.error = null;
      this.notice = null;
      this.job = null;
    },
  },
});