/**
 * 任务队列：Keka 形态的核心。
 *
 * 窗口里只有"正在干什么"，没有归档浏览器。拖进来文件就压，拖进来包就解；
 * 每个任务对应后端一个 job，进度靠 `job://progress` 事件回来。
 * 多个任务可以并存（后端本来就是按 jobId 分流的），这里只负责排队与状态。
 */
import { defineStore } from "pinia";
import { listen } from "@tauri-apps/api/event";
import {
  cancelJob,
  createArchive,
  jobsDrop,
  jobsPending,
  jobsResume,
  pauseJob,
  extractArchive,
  resolveArchivePath,
  revealInFinder,
  showMain,
} from "../api";
import type { PendingJob } from "../api";
import type { CreateFormat } from "../api";
import { basename } from "../types";
import { t } from "../i18n";
import { LEVEL_PRESETS, usePrefsStore } from "./prefs";

export type TaskKind = "create" | "extract";
export type TaskStatus = "queued" | "running" | "paused" | "done" | "failed" | "cancelled";

export interface Task {
  /** 界面自己的 id：排队时就存在，后端 job 要到真正启动后才有 */
  id: string;
  /** 后端 jobId，启动后由 `createArchive` / `extractArchive` 返回 */
  jobId?: string;
  kind: TaskKind;
  status: TaskStatus;
  /** 归档文件名，任务行的主文案 */
  name: string;
  /** 输出路径（压缩）/ 目标目录（解压） */
  dest: string;
  /** 源路径：压缩时的第一个源、解压时的归档本身 */
  source: string;
  filesDone: number;
  filesTotal: number;
  bytesDone: number;
  bytesTotal: number;
  /** 后端报的当前条目 */
  current: string;
  /** 最近的平均速度（字节/秒），后端每 80ms 估一次 */
  speed: number;
  /** 预估剩余秒数，估不出来就是 null */
  etaSeconds: number | null;
  /** 完成后的副文案（解压了几个、跳过几个…） */
  message: string;
  /** 失败原因 */
  error: string;
  /** 批量建包：这一批有几个源（非批量时不设） */
  batchSize?: number;
  startedAt: number;
}

interface ProgressPayload {
  jobId: string;
  filesDone: number;
  filesTotal: number;
  bytesDone: number;
  bytesTotal: number;
  current: string;
  speed?: number;
  etaSeconds?: number | null;
}

interface DonePayload {
  jobId: string;
  files: number;
  bytes: number;
  skipped: number;
  unsafeEntries: number;
  dest?: string;
  parts?: number;
  outputs?: string[];
  deleted?: number;
  /** each 模式下没建成的源个数 */
  failed?: number;
}

interface ErrorPayload {
  jobId: string;
  message: string;
}

/**
 * 排队中的任务：id → 真正去调后端的动作。
 *
 * 放在 store 外面，是因为闭包不可响应式，也不需要；队列顺序由 `tasks` 数组维护。
 */
const launches = new Map<string, () => Promise<string>>();

const ARCHIVE_EXT = [
  ".tar.gz", ".tar.bz2", ".tar.xz", ".tar.zst",
  ".zip", ".7z", ".rar", ".tar", ".gz", ".tgz", ".bz2", ".xz", ".zst",
  // 分卷包的第一段：引擎会去拼 .002…，界面这边只要认得它是个包
  ".001",
];

/** `a.7z.001` 显示成 `a.7z`：分卷序号不是名字的一部分 */
function displayName(path: string): string {
  return basename(path).replace(/\.001$/i, "");
}

/** 拖进来的东西是不是"可解的包"：按扩展名判断，Keka 也是这么分流的。 */
export function isArchivePath(path: string): boolean {
  const lower = path.toLowerCase();
  return ARCHIVE_EXT.some((ext) => lower.endsWith(ext));
}

/** 去掉尾部斜杠：`open -a` 和拖拽给的路径有时带 `/`，会算空名字 */
function normalize(path: string): string {
  if (path.length <= 1) return path;
  return path.replace(/\/+$/, "") || "/";
}

function dirname(path: string): string {
  const idx = path.lastIndexOf("/");
  return idx > 0 ? path.slice(0, idx) : "/";
}

function stem(path: string): string {
  const name = basename(path);
  const lower = name.toLowerCase();
  const hit = ARCHIVE_EXT.find((ext) => lower.endsWith(ext) && lower.length > ext.length);
  return hit ? name.slice(0, name.length - hit.length) : name;
}

/** 归档名去掉分卷序号与扩展名：`a.tar.gz.001` → `a` */
function archiveStem(path: string): string {
  const name = displayName(path);
  const lower = name.toLowerCase();
  const hit = ARCHIVE_EXT.find((ext) => lower.endsWith(ext) && lower.length > ext.length);
  return hit ? name.slice(0, name.length - hit.length) : name;
}

/** 格式 → 落盘扩展名 */
const EXT_OF: Record<CreateFormat, string> = {
  zip: ".zip",
  "7z": ".7z",
  rar: ".rar",
  tar: ".tar",
  "tar.gz": ".tar.gz",
  "tar.bz2": ".tar.bz2",
  "tar.xz": ".tar.xz",
  "tar.zst": ".tar.zst",
  lzma: ".lzma",
  lz: ".lz",
  br: ".br",
  lz4: ".lz4",
};

export function formatLabel(format: string): string {
  return format.toUpperCase();
}

interface State {
  tasks: Task[];
  /** 上次没跑完的解压（断点续传入口），启动时扫一次 */
  pending: PendingJob[];
  /** 拖拽悬停在窗口上 */
  dragging: boolean;
  /** 需要密码的包：App 据此弹密码框 */
  pendingPassword: { path: string; error: string } | null;
  /** 一次性提示（底部飘一条） */
  notice: string | null;
}

let bound = false;

export const useTasksStore = defineStore("tasks", {
  state: (): State => ({
    tasks: [],
    pending: [],
    dragging: false,
    pendingPassword: null,
    notice: null,
  }),

  getters: {
    running(): Task[] {
      return this.tasks.filter(
        (task) => task.status === "running" || task.status === "paused",
      );
    },
    anyRunning(): boolean {
      return this.tasks.some(
        (task) => task.status === "running" || task.status === "paused",
      );
    },
  },

  actions: {
    bindEvents() {
      if (bound) return;
      bound = true;

      const find = (jobId: string) =>
        this.tasks.find((task) => (task.jobId ?? task.id) === jobId);

      void listen<ProgressPayload>("job://progress", (event) => {
        const task = find(event.payload.jobId);
        if (!task) return;
        task.filesDone = event.payload.filesDone;
        task.filesTotal = event.payload.filesTotal;
        task.bytesDone = event.payload.bytesDone;
        task.bytesTotal = event.payload.bytesTotal;
        task.current = event.payload.current;
        if (typeof event.payload.speed === "number") task.speed = event.payload.speed;
        task.etaSeconds =
          typeof event.payload.etaSeconds === "number" ? event.payload.etaSeconds : null;
      });

      void listen<DonePayload>("job://done", (event) => {
        const task = find(event.payload.jobId);
        if (!task) return;
        const { files, skipped, deleted = 0, outputs = [], parts = 0, failed = 0 } = event.payload;
        if (event.payload.dest) task.dest = event.payload.dest;
        task.status = "done";
        this.pump();
        task.filesDone = files;
        if (event.payload.bytes) task.bytesDone = event.payload.bytes;
        if (task.kind === "create") {
          // 判断顺序不能反：分卷时 outputs 也多于一条，先看 parts 才不会被当成「分别创建」
          const split = parts > 1;
          const batch = !split && Boolean(task.batchSize);
          if (split) {
            // 分卷的 dest 是第一段，标题回到整包名，段数写在副标题里
            task.name = basename(task.dest).replace(/\.\d{3}$/, "");
            task.message = t("keka.done.split", { n: parts });
          } else if (batch) {
            // 批量建包：标题写总项数，副标题报成功与失败
            task.name = t("keka.batchName", { n: task.batchSize ?? outputs.length });
            task.message = failed
              ? t("keka.done.batchFailed", { n: outputs.length, m: failed })
              : t("keka.done.each", { n: outputs.length });
            // 点一下定位的是第一批产物所在的目录
            task.dest = outputs[0].replace(/\/[^/]+$/, "");
          } else {
            task.name = basename(task.dest);
            task.message = t("keka.done.created");
          }
          if (deleted) task.message += ` · ${t("keka.done.deleted", { n: deleted })}`;
        } else {
          const bits = [t("keka.done.extracted", { n: files })];
          if (skipped) bits.push(t("keka.done.skipped", { n: skipped }));
          task.message = bits.join(" · ");
        }
      });

      void listen<ErrorPayload>("job://error", (event) => {
        const task = find(event.payload.jobId);
        if (!task) return;
        task.status = "failed";
        task.error = event.payload.message;
        this.pump();
        // 加密包：把密码框叫出来，用户填完直接重试。窗口可能是藏着的
        //（双击压缩包启动），先把它显示出来，否则弹窗弹在一个看不见的地方。
        if (event.payload.message.includes("密码")) {
          void showMain();
          this.pendingPassword = {
            path: task.kind === "extract" ? task.source : "",
            error: event.payload.message,
          };
        }
      });
    },

    /** 压缩一批路径。多选时打成一个包，名字取第一个。 */
    async compress(paths: string[]) {
      const sources = paths.map(normalize).filter(Boolean);
      if (sources.length === 0) return;
      const prefs = usePrefsStore();
      const format = (prefs.defaultFormat || "zip") as CreateFormat;
      const dir = dirname(sources[0]);
      // 批量建包：多个项目时各自成包，每个包用源名，落回源旁边
      const each = prefs.eachSource && sources.length > 1;
      const base = sources.length === 1
        ? stem(sources[0])
        : each
          ? t("keka.batchName", { n: sources.length })
          : t("keka.multiName");
      const wanted = `${dir}/${base}${EXT_OF[format] ?? ".zip"}`;

      let dest = wanted;
      try {
        dest = await resolveArchivePath(wanted);
      } catch {
        // 解析失败就用原名，写的时候后端还会再兜一次
      }

      this.enqueue(
        {
          kind: "create",
          name: each ? t("keka.batchName", { n: sources.length }) : basename(dest),
          dest,
          source: sources[0],
          filesTotal: sources.length,
          batchSize: each ? sources.length : undefined,
        },
        () =>
          createArchive(sources, dest, format, LEVEL_PRESETS[prefs.level] ?? 5, {
            each,
            // 密码不经过前端：设过「记住密码」由后端从钥匙串取
            split: prefs.splitMb > 0 ? prefs.splitMb * 1024 * 1024 : undefined,
            excludeMac: prefs.excludeMac,
            keepXattrs: prefs.keepXattrs,
            verify: prefs.verify,
            solid: prefs.solid,
            // 文件名加密只在 7z 且真的设了密码时才有意义
            headerEncryption: prefs.encryptHeader && format === "7z",
            symlinks: prefs.symlinks,
            threads: prefs.threads > 0 ? prefs.threads : undefined,
            exclude: prefs.excludePatterns,
          }),
      );
    },

    /** 解压一个包，目标默认是它所在目录（Keka 行为）。 */
    async extract(path: string, password?: string, to?: string) {
      const prefs = usePrefsStore();
      // 目标目录：默认先建同名文件夹（Keka 的做法），偏好里可以关掉；
      // 用户在「解压到…」里自己挑了落点，就照挑的地方放，不再套一层
      const into = dirname(path);
      const dest = to ?? (prefs.extractIntoFolder ? `${into}/${archiveStem(path)}` : into);
      this.enqueue(
        { kind: "extract", name: displayName(path), dest, source: path },
        () => extractArchive(path, dest, prefs.conflict, undefined, password),
      );
    },

    /**
     * 入队：任务先以 `queued` 出现，调度器按并发上限逐个启动。
     *
     * 以前是「拖进来就直接调后端」，同时丢十个包就是十个引擎进程抢磁盘；
     * 现在超出上限的排着，界面上能看见还有几个在等。
     */
    enqueue(
      seed: Pick<Task, "kind" | "name" | "dest" | "source"> & {
        filesTotal?: number;
        batchSize?: number;
      },
      launch: () => Promise<string>,
    ) {
      const id = `t${Date.now().toString(36)}${Math.random().toString(36).slice(2, 8)}`;
      launches.set(id, launch);
      this.tasks.push({
        id,
        kind: seed.kind,
        status: "queued",
        name: seed.name,
        dest: seed.dest,
        source: seed.source,
        filesDone: 0,
        filesTotal: seed.filesTotal ?? 0,
        bytesDone: 0,
        bytesTotal: 0,
        current: "",
        speed: 0,
        etaSeconds: null,
        message: "",
        error: "",
        batchSize: seed.batchSize,
        startedAt: 0,
      });
      this.trim();
      this.pump();
    },

    /**
     * 调整队列顺序。`index` 是目标任务在数组里的位置；只有还没启动（queued）
     * 的任务能动，正在跑的和已经结束的都不接受拖动。
     */
    move(id: string, index: number) {
      const from = this.tasks.findIndex((task) => task.id === id);
      if (from < 0 || this.tasks[from].status !== "queued") return;
      const task = this.tasks.splice(from, 1)[0];
      const to = Math.max(0, Math.min(index, this.tasks.length));
      this.tasks.splice(to, 0, task);
    },

    /** 插队：挪到所有排队任务的最前面（已经跑着的动不了，只能排到它们后面）。 */
    prioritize(id: string) {
      const task = this.tasks.find((item) => item.id === id);
      if (!task || task.status !== "queued") return;
      const firstQueued = this.tasks.findIndex((item) => item.status === "queued");
      this.move(id, firstQueued);
    },

    /** 把队列里的任务补到并发上限。任何任务结束时都要再调一次。 */
    pump() {
      const limit = Math.max(1, usePrefsStore().concurrency || 1);
      // 暂停中的任务仍然占着引擎和磁盘，同样计入并发
      let running = this.tasks.filter(
        (task) => task.status === "running" || task.status === "paused",
      ).length;
      while (running < limit) {
        // 列表顺序就是执行顺序：最上面那个还没启动的就是下一个
        const next = this.tasks.find((task) => task.status === "queued");
        if (!next) break;
        const launch = launches.get(next.id);
        launches.delete(next.id);
        if (!launch) {
          this.tasks = this.tasks.filter((task) => task.id !== next.id);
          continue;
        }
        next.status = "running";
        next.startedAt = Date.now();
        running += 1;
        void launch()
          .then((jobId) => {
            next.jobId = jobId;
          })
          .catch((err) => {
            // 后端在启动阶段就拒了（路径写不进去之类）：这条任务算失败，接着跑下一个
            next.status = "failed";
            next.error = err instanceof Error ? err.message : String(err);
            this.pump();
          });
      }
    },

    /** 启动时扫一遍账本：有哪些解压上次没跑完。 */
    async scanPending() {
      try {
        this.pending = await jobsPending();
      } catch {
        this.pending = [];
      }
    },

    /** 从断点接着解。和普通解压一样进队列，受并发上限约束。 */
    async resumePending(id: string, password?: string) {
      const item = this.pending.find((entry) => entry.id === id);
      if (!item) return;
      this.pending = this.pending.filter((entry) => entry.id !== id);
      this.enqueue(
        {
          kind: "extract",
          name: displayName(item.source),
          dest: item.dest,
          source: item.source,
          filesTotal: item.total || 0,
        },
        () => jobsResume(id, password),
      );
    },

    /** 不续了：把账本删掉。 */
    async forgetPending(id: string) {
      this.pending = this.pending.filter((entry) => entry.id !== id);
      try {
        await jobsDrop(id);
      } catch {
        /* 记录可能已经被清掉 */
      }
    },

    /**
     * 拖进来的路径：包和解混在一起时各归各的。
     *
     * `beside` 表示这批是「从访达双击 / 用 Plico 打开」进来的：这种动作发生在
     * 应用之外，用户没地方去挑落点，就别再套同名文件夹，直接把内容摊在压缩包
     * 所在目录（拖进窗口那种应用内操作仍按偏好走）。
     */
    async accept(paths: string[], beside = false) {
      if (paths.length === 0) return;
      const archives = paths.filter(isArchivePath);
      const plain = paths.filter((path) => !isArchivePath(path));
      // 一次拖进多个包，按 Keka 的做法每个都解出来
      for (const archive of archives) {
        if (beside) await this.extract(archive, undefined, dirname(archive));
        else await this.extract(archive);
      }
      if (plain.length) await this.compress(plain);
    },

    /**
     * 暂停 / 恢复。真正的停点在引擎的条目边界上，所以按钮点下去会先显示「已暂停」，
     * 手头这一条写完才真的停住。
     */
    async pause(id: string) {
      const task = this.tasks.find((item) => item.id === id);
      if (!task || (task.status !== "running" && task.status !== "paused")) return;
      const next = task.status !== "paused";
      try {
        await pauseJob(task.jobId ?? task.id, next);
      } catch {
        return;
      }
      task.status = next ? "paused" : "running";
      // 恢复后可能又腾出位置（并发上限）
      if (!next) this.pump();
    },

    /** 用户填了密码：所有因密码失败的任务都重来一遍。 */
    async submitPassword(password: string) {
      const failed = this.tasks.filter(
        (task) => task.kind === "extract" && task.status === "failed" && task.error.includes("密码"),
      );
      this.pendingPassword = null;
      for (const task of failed) {
        this.tasks = this.tasks.filter((item) => item.id !== task.id);
        await this.extract(task.source, password);
      }
    },

    dismissPassword() {
      this.pendingPassword = null;
    },

    async cancel(id: string) {
      const task = this.tasks.find((item) => item.id === id);
      if (!task) return;
      // 还没启动的任务：把排队动作丢掉就行，后端压根不知道有它
      if (task.status === "queued") {
        launches.delete(id);
        task.status = "cancelled";
        task.message = t("keka.done.cancelled");
        return;
      }
      try {
        await cancelJob(task.jobId ?? id);
      } catch {
        // 任务可能刚好自己结束了，忽略
      }
      if (task.status === "running") {
        task.status = "cancelled";
        task.message = t("keka.done.cancelled");
        this.pump();
        // 解压被中途取消：账本已经记下了写到哪，把它摆到列表顶上让用户决定续不续。
        // 稍等一下再扫——后端要把缓冲区里的记录落盘才会被拣出来。
        if (task.kind === "extract") {
          setTimeout(() => void this.scanPending(), 900);
        }
      }
    },

    /** 已完成的任务点一下在访达里定位产物。 */
    async reveal(task: Task) {
      if (task.status !== "done") return;
      const target = task.dest;
      try {
        await revealInFinder(target);
      } catch {
        /* 文件可能已被移走 */
      }
    },

    clearFinished() {
      // 排队的也是「没跑完」，一并留下
      this.tasks = this.tasks.filter(
        (task) => task.status === "running" || task.status === "queued",
      );
    },

    remove(id: string) {
      launches.delete(id);
      this.tasks = this.tasks.filter((task) => task.id !== id);
    },

    /** 只留最近 30 条，窗口不是日志 */
    trim() {
      // 超长时只淘汰最早的已结束任务，不能把还在排队的任务顺手删掉
      while (this.tasks.length > 30) {
        const idx = this.tasks.findIndex(
          (task) => task.status === "done" || task.status === "failed" || task.status === "cancelled",
        );
        if (idx < 0) break;
        this.tasks.splice(idx, 1);
      }
    },
  },
});