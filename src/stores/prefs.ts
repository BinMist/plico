/**
 * 偏好设置：Rust 侧存 JSON，这里只做一份前端镜像。
 *
 * 改一项就整体回写（文件很小，没必要做增量）；返回值以后端为准，
 * 后端会把越界的取值收回，前端跟着显示回收后的结果。
 */
import { defineStore } from "pinia";
import { prefsGet, prefsSet } from "../api";
import { setLocale } from "../i18n";
import type { LocalePref } from "../i18n";

export type ConflictPolicy = "rename" | "skip" | "overwrite" | "ask";
export type SymlinkPolicy = "skip" | "store" | "follow";

/** 五档压缩方法真正传给引擎的值（对齐 Keka：跳档，不是连续 0–9） */
export const LEVEL_PRESETS = [0, 1, 3, 5, 7, 9] as const;

export interface Prefs {
  locale: LocalePref;
  conflict: ConflictPolicy;
  defaultFormat: string;
  excludeMac: boolean;
  /** 把 Finder 标签、资源叉等扩展属性一起打进包（zip / tar 有效） */
  keepXattrs: boolean;
  /** 一次拖进多个项目时各自成包；关着就合成一个包 */
  eachSource: boolean;
  verify: boolean;
  revealAfterExtract: boolean;
  autoCheckUpdate: boolean;
  tempKeepDays: number;
  showPathHint: boolean;
  /** 解压时先建同名文件夹，而不是直接铺在当前目录 */
  extractIntoFolder: boolean;
  /** 压缩档位 0–4：存储 / 快 / 正常 / 慢 / 极限 */
  level: number;
  /** 7z 固实压缩（-ms=on） */
  solid: boolean;
  /** 7z 连文件名一起加密（-mhe=on），要配合密码 */
  encryptHeader: boolean;
  /** 符号链接：skip 跳过 / store 保留链接（仅 7z）/ follow 跟随目标 */
  symlinks: SymlinkPolicy;
  /** 分卷 MB，0 不分卷 */
  splitMb: number;
  /** 同时跑的任务数上限（1–4），超出的排队 */
  concurrency: number;
  /** 压缩线程数上限，0 = 交给引擎（7z 吃满核数） */
  threads: number;
  /** 压缩时排除的规则，`*` / `?` 通配；写目录名按路径段匹配 */
  excludePatterns: string[];
  /** 压缩密码是否记在钥匙串里（明文不写进 prefs.json） */
  rememberPassword: boolean;
  /** 首启引导卡看过了就不再出现 */
  onboarded: boolean;
}

/** 与 Rust `Prefs::default()` 保持一致：后端读不到文件时用的就是这套 */
export const DEFAULT_PREFS: Prefs = {
  locale: "system",
  conflict: "rename",
  defaultFormat: "zip",
  excludeMac: true,
  keepXattrs: true,
  eachSource: false,
  verify: false,
  revealAfterExtract: false,
  autoCheckUpdate: true,
  tempKeepDays: 1,
  showPathHint: true,
  extractIntoFolder: true,
  level: 2,
  solid: false,
  encryptHeader: false,
  symlinks: "skip",
  splitMb: 0,
  concurrency: 2,
  threads: 0,
  excludePatterns: [],
  rememberPassword: false,
  onboarded: false,
};

interface State extends Prefs {
  loaded: boolean;
}

export const usePrefsStore = defineStore("prefs", {
  state: (): State => ({ ...DEFAULT_PREFS, loaded: false }),

  actions: {
    async load() {
      try {
        this.apply(await prefsGet());
        this.loaded = true;
      } catch {
        // 后端还没就绪（比如 dev 里第一次渲染）就先按默认值跑
        setLocale(this.locale);
      }
    },

    apply(prefs: Prefs) {
      Object.assign(this, prefs);
      setLocale(prefs.locale);
    },

    /** 改一个字段并落盘；返回后端确认后的整份设置 */
    async patch(change: Partial<Prefs>) {
      Object.assign(this, change);
      setLocale(this.locale);
      try {
        const saved = await prefsSet(this.snapshot());
        this.apply(saved);
        return saved;
      } catch {
        // 写盘失败不该把界面卡住：内存里的值已经生效，下次改再试
        return this.snapshot();
      }
    },

    snapshot(): Prefs {
      return {
        locale: this.locale,
        conflict: this.conflict,
        defaultFormat: this.defaultFormat,
        excludeMac: this.excludeMac,
        keepXattrs: this.keepXattrs,
        eachSource: this.eachSource,
        verify: this.verify,
        revealAfterExtract: this.revealAfterExtract,
        extractIntoFolder: this.extractIntoFolder,
        autoCheckUpdate: this.autoCheckUpdate,
        tempKeepDays: this.tempKeepDays,
        showPathHint: this.showPathHint,
        level: this.level,
        threads: this.threads,
        excludePatterns: this.excludePatterns,
        solid: this.solid,
        encryptHeader: this.encryptHeader,
        symlinks: this.symlinks,
        splitMb: this.splitMb,
        concurrency: this.concurrency,
        rememberPassword: this.rememberPassword,
        onboarded: this.onboarded,
      };
    },
  },
});