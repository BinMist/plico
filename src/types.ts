import { t } from "./i18n";

/** 与 Rust `plico_core::Entry` 一一对应（serde camelCase）。 */
export interface Entry {
  path: string;
  size: number;
  compressed: number;
  mtime: number | null;
  mode: number | null;
  isDir: boolean;
  encrypted: boolean;
}

export interface ArchiveInfo {
  format: string;
  entryCount: number;
  totalSize: number;
  totalCompressed: number;
  encrypted: boolean;
  /** 7z 加密头（`-mhe=on`）：不给密码连文件名都读不到 */
  headerEncrypted?: boolean;
}

/** 列表排序字段；`null` 表示按归档内的自然顺序（目录结构顺序）。 */
export type SortField = "name" | "size" | "compressed" | null;

/** `archive_entry` 返回的条目内容，二进制走 base64。 */
export interface EntryPreview {
  path: string;
  size: number;
  truncated: boolean;
  isText: boolean;
  base64: string;
}

/** 拖拽前落地的临时文件。 */
export interface DragItem {
  name: string;
  path: string;
}

/** `archive_neighbor` 的返回：视图内的序号 + 条目路径。 */
export interface Neighbor {
  index: number;
  path: string;
}

/** `archive_list` 的分页返回。 */
export interface EntryPage {
  offset: number;
  total: number;
  entries: Entry[];
}

export interface OpenedArchive {
  info: ArchiveInfo;
  entries: Entry[];
}

/** 与 Rust `plico_core::ArchiveInfo` 的 ratio() 保持同一算法。 */
export function ratio(info: ArchiveInfo): number {
  if (!info.totalCompressed || !info.totalSize) return 1;
  return info.totalSize / info.totalCompressed;
}

export function humanSize(bytes: number): string {
  const units = ["B", "KB", "MB", "GB", "TB"];
  if (bytes < 1024) return `${bytes} B`;
  let value = bytes;
  let unit = 0;
  while (value >= 1024 && unit < units.length - 1) {
    value /= 1024;
    unit += 1;
  }
  return `${value.toFixed(1)} ${units[unit]}`;
}

export function dirname(path: string): string {
  const idx = path.lastIndexOf("/");
  return idx > 0 ? path.slice(0, idx) : "/";
}

export function basename(path: string): string {
  const idx = path.lastIndexOf("/");
  return idx >= 0 ? path.slice(idx + 1) : path;
}
/** 列表里的相对时间：刚刚 / N 分钟前 / N 小时前 / M月D日（英文走 i18n） */
export function relativeTime(seconds: number): string {
  if (!seconds) return "";
  const diff = Math.floor(Date.now() / 1000) - seconds;
  if (diff < 60) return t("time.justNow");
  if (diff < 3600) return t("time.minutes", { n: Math.floor(diff / 60) });
  if (diff < 86400) return t("time.hours", { n: Math.floor(diff / 3600) });
  const date = new Date(seconds * 1000);
  const now = new Date();
  const month = date.getMonth() + 1;
  const day = date.getDate();
  if (date.getFullYear() === now.getFullYear()) {
    return t("time.monthDay", { month, day });
  }
  return t("time.fullDate", { year: date.getFullYear(), month, day });
}

/** 检查更新的结果，字段与 Rust 侧 UpdateInfo 对齐。 */
export interface UpdateInfo {
  current: string;
  latest: string;
  hasUpdate: boolean;
  url: string;
  notes: string;
  publishedAt: string;
}

/** 压缩预设：与 Rust `presets::Preset` 一一对应。 */
export interface Preset {
  id: string;
  name: string;
  format: string;
  /** 0–4：存储 / 快 / 正常 / 慢 / 极限 */
  level: number;
  solid: boolean;
  splitMb: number;
  encryptHeader: boolean;
  excludeMac: boolean;
  /** 把 Finder 标签 / 扩展属性一起打进包（只有 zip、tar 家族有存放位置） */
  keepXattrs: boolean;
  verify: boolean;
  symlinks: "skip" | "store" | "follow" | string;
}
