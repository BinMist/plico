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
  extractArchive,
  resolveArchivePath,
  revealInFinder,
} from "../api";
import type { CreateFormat } from "../api";
import { basename } from "../types";
import { t } from "../i18n";
import { LEVEL_PRESETS, usePrefsStore } from "./prefs";

export type TaskKind = "create" | "extract";
export type TaskStatus = "running" | "done" | "failed" | "cancelled";

export interface Task {
  id: string;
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
  /** 完成后的副文案（解压了几个、跳过几个…） */
  message: string;
  /** 失败原因 */
  error: string;
  startedAt: number;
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
  dest?: string;
  parts?: number;
  outputs?: string[];
  deleted?: number;
}

interface ErrorPayload {
  jobId: string;
  message: string;
}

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
  tar: ".tar",
  "tar.gz": ".tar.gz",
  "tar.bz2": ".tar.bz2",
  "tar.xz": ".tar.xz",
  "tar.zst": ".tar.zst",
};

export function formatLabel(format: string): string {
  return format.toUpperCase();
}

interface State {
  tasks: Task[];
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
    dragging: false,
    pendingPassword: null,
    notice: null,
  }),

  getters: {
    running(): Task[] {
      return this.tasks.filter((task) => task.status === "running");
    },
    anyRunning(): boolean {
      return this.tasks.some((task) => task.status === "running");
    },
  },

  actions: {
    bindEvents() {
      if (bound) return;
      bound = true;

      const find = (id: string) => this.tasks.find((task) => task.id === id);

      void listen<ProgressPayload>("job://progress", (event) => {
        const task = find(event.payload.jobId);
        if (!task) return;
        task.filesDone = event.payload.filesDone;
        task.filesTotal = event.payload.filesTotal;
        task.bytesDone = event.payload.bytesDone;
        task.bytesTotal = event.payload.bytesTotal;
        task.current = event.payload.current;
      });

      void listen<DonePayload>("job://done", (event) => {
        const task = find(event.payload.jobId);
        if (!task) return;
        const { files, skipped, deleted = 0, outputs = [], parts = 0 } = event.payload;
        if (event.payload.dest) task.dest = event.payload.dest;
        task.status = "done";
        task.filesDone = files;
        if (event.payload.bytes) task.bytesDone = event.payload.bytes;
        if (task.kind === "create") {
          // 分卷的 dest 是第一段，标题回到整包名，段数写在副标题里
          const name = parts > 1
            ? basename(task.dest).replace(/\.\d{3}$/, "")
            : basename(task.dest);
          // 判断顺序不能反：分卷时 outputs 也多于一条，先看 parts 才不会被当成「分别创建」
          if (parts > 1) {
            task.message = t("keka.done.split", { n: parts });
          } else if (outputs.length > 1) {
            task.message = t("keka.done.each", { n: outputs.length });
          } else {
            task.message = t("keka.done.created");
          }
          task.name = name;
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
        // 加密包：把密码框叫出来，用户填完直接重试
        if (event.payload.message.includes("密码")) {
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
      const base = sources.length === 1 ? stem(sources[0]) : t("keka.multiName");
      const wanted = `${dir}/${base}${EXT_OF[format] ?? ".zip"}`;

      let dest = wanted;
      try {
        dest = await resolveArchivePath(wanted);
      } catch {
        // 解析失败就用原名，写的时候后端还会再兜一次
      }

      try {
        const id = await createArchive(
          sources,
          dest,
          format,
          LEVEL_PRESETS[prefs.level] ?? 5,
          {
            // 密码不经过前端：设过「记住密码」由后端从钥匙串取
            split: prefs.splitMb > 0 ? prefs.splitMb * 1024 * 1024 : undefined,
            excludeMac: prefs.excludeMac,
            verify: prefs.verify,
            solid: prefs.solid,
            symlinks: prefs.symlinks,
          },
        );
        this.tasks.unshift({
          id,
          kind: "create",
          status: "running",
          name: basename(dest),
          dest,
          source: sources[0],
          filesDone: 0,
          filesTotal: sources.length,
          bytesDone: 0,
          bytesTotal: 0,
          current: "",
          message: "",
          error: "",
          startedAt: Date.now(),
        });
        this.trim();
      } catch (err) {
        this.notice = t("keka.error.compress", {
          error: err instanceof Error ? err.message : String(err),
        });
      }
    },

    /** 解压一个包，目标默认是它所在目录（Keka 行为）。 */
    async extract(path: string, password?: string) {
      const prefs = usePrefsStore();
      try {
        // 目标目录：默认先建同名文件夹（Keka 的做法），偏好里可以关掉
        const into = dirname(path);
        const dest = prefs.extractIntoFolder ? `${into}/${archiveStem(path)}` : into;
        const id = await extractArchive(
          path,
          dest,
          prefs.conflict,
          undefined,
          password,
        );
        this.tasks.unshift({
          id,
          kind: "extract",
          status: "running",
          name: displayName(path),
          dest,
          source: path,
          filesDone: 0,
          filesTotal: 0,
          bytesDone: 0,
          bytesTotal: 0,
          current: "",
          message: "",
          error: "",
          startedAt: Date.now(),
        });
        this.trim();
      } catch (err) {
        this.notice = t("keka.error.extract", {
          error: err instanceof Error ? err.message : String(err),
        });
      }
    },

    /** 拖进来的路径：包和解混在一起时各归各的。 */
    async accept(paths: string[]) {
      if (paths.length === 0) return;
      const archives = paths.filter(isArchivePath);
      const plain = paths.filter((path) => !isArchivePath(path));
      // 一次拖进多个包，按 Keka 的做法每个都解出来
      for (const archive of archives) await this.extract(archive);
      if (plain.length) await this.compress(plain);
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
      try {
        await cancelJob(id);
      } catch {
        // 任务可能刚好自己结束了，忽略
      }
      const task = this.tasks.find((item) => item.id === id);
      if (task && task.status === "running") {
        task.status = "cancelled";
        task.message = t("keka.done.cancelled");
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
      this.tasks = this.tasks.filter((task) => task.status === "running");
    },

    remove(id: string) {
      this.tasks = this.tasks.filter((task) => task.id !== id);
    },

    /** 只留最近 30 条，窗口不是日志 */
    trim() {
      if (this.tasks.length > 30) this.tasks.length = 30;
    },
  },
});