import { invoke } from "@tauri-apps/api/core";
import { check as updaterCheck } from "@tauri-apps/plugin-updater";
import { open, save } from "@tauri-apps/plugin-dialog";
import type {
  ArchiveInfo,
  DragItem,
  EntryPage,
  EntryPreview,
  Neighbor,
  Preset,
  SortField,
  UpdateInfo,
} from "./types";

export async function pickArchive(): Promise<string | null> {
  const selected = await open({
    multiple: false,
    directory: false,
    filters: [
      {
        name: "归档",
        extensions: [
      "zip", "7z", "rar", "tar", "gz", "tgz", "bz2", "xz", "zst",
      "lzma", "lz", "br", "lz4", "iso", "cdr", "udf",
    ],
      },
    ],
  });
  return typeof selected === "string" ? selected : null;
}

export function listArchive(
  path: string,
  offset = 0,
  limit = 500,
  query = "",
  sort: SortField = null,
  desc = false,
  collapsed: string[] = [],
  password: string | null = null,
): Promise<EntryPage> {
  return invoke<EntryPage>("archive_list", {
    path,
    offset,
    limit,
    query,
    sort,
    desc,
    collapsed,
    password,
  });
}

/** 当前视图里的所有文件路径，「全选」用 */
export function listAllPaths(
  path: string,
  query = "",
  sort: SortField = null,
  desc = false,
  collapsed: string[] = [],
  password: string | null = null,
): Promise<string[]> {
  return invoke<string[]>("archive_paths", {
    path,
    query,
    sort,
    desc,
    collapsed,
    password,
  });
}

/** 读单个条目内容（默认上限 8MB），供预览面板使用。 */
export function readEntry(
  path: string,
  entry: string,
  limit = 8 * 1024 * 1024,
  password?: string,
): Promise<EntryPreview> {
  return invoke<EntryPreview>("archive_entry", { path, entry, limit, password });
}

export function readArchiveInfo(
  path: string,
  password: string | null = null,
): Promise<ArchiveInfo> {
  return invoke<ArchiveInfo>("archive_info", { path, password });
}

/** 主窗现在是不是露着的（藏着=访达双击进来的，解压落到包旁边）。 */
export async function mainVisible(): Promise<boolean> {
  return invoke<boolean>("main_visible").catch(() => true);
}

/** 把主窗叫出来：隐藏启动时解到加密包，得让密码框有地方显示。 */
export async function showMain(): Promise<void> {
  await invoke("show_main");
}

export async function pickDirectory(title: string): Promise<string | null> {
  const selected = await open({ multiple: false, directory: true, title });
  return typeof selected === "string" ? selected : null;
}

export function extractArchive(
  path: string,
  dest: string,
  conflict: "overwrite" | "skip" | "rename" | "ask",
  only?: string[],
  password?: string,
): Promise<string> {
  return invoke<string>("extract_archive", {
    path,
    dest,
    conflict,
    only: only ?? null,
    password: password ?? null,
  });
}

/** 一条没跑完的解压记录（断点续传用） */
export interface PendingJob {
  id: string;
  source: string;
  dest: string;
  conflict: string;
  total: number;
  done: number;
  started: number;
}

/** 上次没跑完的解压任务，启动时列一次 */
export function jobsPending(): Promise<PendingJob[]> {
  return invoke<PendingJob[]>("jobs_pending");
}

/** 从断点接着解，返回新任务的后端 jobId */
export function jobsResume(id: string, password?: string): Promise<string> {
  return invoke<string>("jobs_resume", { id, password: password ?? null });
}

/** 忽略一条没跑完的记录 */
export function jobsDrop(id: string): Promise<void> {
  return invoke<void>("jobs_drop", { id });
}

/** 通知授权状态：granted / denied / undetermined / other */
export function notificationPermission(request = false): Promise<string> {
  return invoke<string>("notification_permission", { request });
}

/** 跳到系统设置的「通知」面板 */
export function openNotificationSettings(): Promise<void> {
  return invoke<void>("open_notification_settings");
}

/** 手动校验归档：把内容读一遍，返回解开的字节数，失败时抛错带原因 */
export function verifyArchive(path: string, password?: string): Promise<{ bytes: number }> {
  return invoke<{ bytes: number }>("verify_archive", { path, password: password ?? null });
}

/** 回答「同名文件」对话框：applyAll 之后同一个任务的后续撞名都按这个来 */
export function answerConflict(
  jobId: string,
  choice: "overwrite" | "skip" | "rename",
  applyAll: boolean,
): Promise<boolean> {
  return invoke<boolean>("answer_conflict", { jobId, choice, applyAll });
}

export function cancelJob(jobId: string): Promise<boolean> {
  return invoke<boolean>("cancel_job", { jobId });
}
/** 暂停 / 恢复一个任务 */
export function pauseJob(jobId: string, paused: boolean): Promise<boolean> {
  return invoke<boolean>("pause_job", { jobId, paused });
}

/** 多选文件，用于「压缩」面板添加源。 */
export async function pickFiles(title = "选择要压缩的文件"): Promise<string[]> {
  const selected = await open({ multiple: true, directory: false, title });
  if (!selected) return [];
  return Array.isArray(selected) ? selected : [selected];
}

/** 选保存位置，扩展名随格式变化。 */
export async function pickSavePath(
  defaultName: string,
  extensions: string[],
): Promise<string | null> {
  const path = await save({
    defaultPath: defaultName,
    filters: [{ name: "归档", extensions }],
  });
  return path ?? null;
}

/** 目标同名时后端会加序号，这里问一下最终路径。 */
/** 系统里有没有能写 RAR 的 `rar` 命令行（RARLAB 的，不能随包分发）。 */
export function rarAvailable(): Promise<boolean> {
  return invoke<boolean>("rar_available");
}

export function resolveArchivePath(dest: string): Promise<string> {
  return invoke<string>("resolve_archive_path", { dest });
}

export type CreateFormat =
  | "zip"
  | "7z"
  | "rar"
  | "tar"
  | "tar.gz"
  | "tar.bz2"
  | "tar.xz"
  | "tar.zst"
  | "lzma"
  | "lz"
  | "br"
  | "lz4";

export interface CreateOptions {
  password?: string;
  /** 分卷大小（字节），不传表示不分割 */
  split?: number;
  /** 跳过 .DS_Store / ._* 这类 Mac 元数据，默认 true */
  excludeMac?: boolean;
  /** 把 Finder 标签、资源叉等扩展属性一起打进包（zip / tar 有效），默认 true */
  keepXattrs?: boolean;
  /** 归档成功后删除源 */
  deleteSource?: boolean;
  /** 每个源单独打一个包 */
  each?: boolean;
  /** 写完回读校验产物 */
  verify?: boolean;
  /** 7z 固实压缩（-ms=on） */
  solid?: boolean;
  /** 7z 连文件名一起加密（-mhe=on），需要密码 */
  headerEncryption?: boolean;
  /** 符号链接：skip 跳过（默认）/ store 保留链接（仅 7z）/ follow 跟随目标 */
  symlinks?: "skip" | "store" | "follow";
  /** 线程数上限，不传或 0 交给引擎（7z 吃满核数） */
  threads?: number;
  /** 排除规则，`*` / `?` 通配；写目录名会按路径段匹配 */
  exclude?: string[];
}

export function createArchive(
  sources: string[],
  dest: string,
  format: CreateFormat,
  level: number,
  options: CreateOptions = {},
): Promise<string> {
  return invoke<string>("create_archive", {
    sources,
    dest,
    format,
    level,
    solid: options.solid,
    headerEncryption: options.headerEncryption,
    symlinks: options.symlinks,
    password: options.password,
    split: options.split,
    excludeMac: options.excludeMac,
    keepXattrs: options.keepXattrs,
    deleteSource: options.deleteSource,
    each: options.each,
    verify: options.verify,
    threads: options.threads,
    exclude: options.exclude,
  });
}

export interface HistoryItem {
  path: string;
  name: string;
  /** 归档条目数 / 打包的文件数 */
  count: number;
  bytes: number;
  /** Unix 秒 */
  at: number;
}

export interface History {
  opened: HistoryItem[];
  created: HistoryItem[];
}

/** 在当前视图里上下挪一行，用于 ↑/↓；到头返回 null。 */
export function archiveNeighbor(
  path: string,
  entry: string,
  delta: number,
  query = "",
  sort: SortField = null,
  desc = false,
  collapsed: string[] = [],
  password: string | null = null,
): Promise<Neighbor | null> {
  return invoke<Neighbor | null>("archive_neighbor", {
    path,
    entry,
    delta,
    query,
    sort,
    desc,
    collapsed,
    password,
  });
}

/** 属性面板的「技术细节」，按需探测（要起一次 7zz）。 */
export interface Technical {
  method: string | null;
  solid: boolean | null;
  blocks: number | null;
  headersSize: number | null;
  dictionary: number | null;
  blockSize: number | null;
  blockSizes: number[];
  crcEntries: number;
  entries: number;
  volumes: number;
  diskBytes: number;
  firstCrc: string | null;
  entryMethod: string | null;
}

export function archiveProperties(path: string, password: string | null = null): Promise<Technical> {
  return invoke<Technical>("archive_properties", { path, password });
}

export function historyList(): Promise<History> {
  return invoke<History>("history_list");
}

/** 把条目解到临时目录，供拖到访达时给文件 URL。 */
export function prepareDrag(
  path: string,
  entries: string[],
  password: string | null = null,
): Promise<DragItem[]> {
  return invoke<DragItem[]>("prepare_drag", { path, entries, password });
}

/** 写系统剪贴板（后端走 pbcopy）。 */
export function copyToClipboard(text: string): Promise<void> {
  return invoke<void>("copy_to_clipboard", { text });
}

/** 在访达中选中该文件。 */
export function revealInFinder(path: string): Promise<void> {
  return invoke<void>("reveal_in_finder", { path });
}

/** 解单条到临时目录并用系统默认应用打开（PDF 靠它翻页）。 */
export function openEntryExternally(
  path: string,
  entry: string,
  password: string | null = null,
): Promise<void> {
  return invoke<void>("open_entry_externally", { path, entry, password });
}

export function historyClear(kind: "opened" | "created"): Promise<void> {
  return invoke<void>("history_clear", { kind });
}

/**
 * 真正的更新下载：交给 tauri-plugin-updater。
 *
 * 和上面的 `checkUpdate` 分工：`checkUpdate` 走 Gitee Release API 取更新说明与下载页，
 * 用来显示卡片；这里走固定的 latest.json + minisign 签名，负责下载、替换、重启。
 */
export function checkUpdaterUpdate() {
  return updaterCheck();
}

export const updaterApi = { checkUpdaterUpdate };

/** 检查更新：先问 Gitee Release，拿不到再读仓库里的 version.json。 */
export function checkUpdate(): Promise<UpdateInfo> {
  return invoke<UpdateInfo>("check_update");
}

/** 读偏好设置（后端 JSON，缺失字段由后端补默认值）。 */
export function prefsGet(): Promise<import("./stores/prefs").Prefs> {
  return invoke("prefs_get");
}

/** 写偏好设置；返回回收过越界值的结果。 */
export function prefsSet(prefs: import("./stores/prefs").Prefs): Promise<import("./stores/prefs").Prefs> {
  return invoke("prefs_set", { prefs });
}

/** 压缩密码存钥匙串，不进 prefs.json */
export function passwordSaved(): Promise<boolean> {
  return invoke("password_saved");
}

export function passwordSave(value: string): Promise<void> {
  return invoke("password_save", { value });
}

export function passwordClear(): Promise<void> {
  return invoke("password_clear");
}

/** 新开一个窗口；带 `path` 时新窗口直接打开它。 */
export function newWindow(path?: string): Promise<void> {
  return invoke<void>("new_window", { path: path ?? null });
}

/** 用系统默认浏览器打开 http(s) 链接。 */
export function openExternalUrl(url: string): Promise<void> {
  return invoke<void>("open_external_url", { url });
}

/** 打开归档浏览窗口；已开着就换个包。 */
export function openBrowse(path?: string): Promise<void> {
  return invoke<void>("open_browse", { path: path ?? null });
}

/** 压缩预设列表。 */
export function presetsList(): Promise<Preset[]> {
  return invoke<Preset[]>("presets_list");
}

/** 新建（id 为空）或覆盖一条预设，返回整份列表。 */
export function presetSave(preset: Preset): Promise<Preset[]> {
  return invoke<Preset[]>("presets_save", { preset });
}

export function presetDelete(id: string): Promise<Preset[]> {
  return invoke<Preset[]>("presets_delete", { id });
}
