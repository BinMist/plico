/** 压缩格式表：面板与主窗顶部选择器共用。 */
export interface FormatMeta {
  value: CreateFormatValue;
  /** 扩展名（tar.gz 这种是两段） */
  ext: string;
  /** 加密是否可用（zip / 7z / rar） */
  secret: boolean;
  /** 图标底色，沿用 Keka 那种“一种格式一个色”的观感 */
  color: string;
  /** 图标里的短名 */
  short: string;
}

export type CreateFormatValue =
  | "zip"
  | "7z"
  | "rar"
  | "tar"
  | "tar.gz"
  | "tar.bz2"
  | "tar.xz"
  | "tar.zst"
  // 单文件流：只压一个文件，不装目录（要装目录得先 tar）
  | "lzma"
  | "lz"
  | "br"
  | "lz4";

export const FORMATS: FormatMeta[] = [
  { value: "zip", ext: "zip", secret: true, color: "#3b82f6", short: "ZIP" },
  // 7z 加密写入走随包的 7zz 二进制（sevenz-rust 自己写不了加密包）
  { value: "7z", ext: "7z", secret: true, color: "#8b6f47", short: "7Z" },
  // rar 写入只能调 RARLAB 的 `rar` 命令行，系统里没装时这一项会被过滤掉
  { value: "rar", ext: "rar", secret: true, color: "#7c5cbf", short: "RAR" },
  { value: "tar", ext: "tar", secret: false, color: "#5cb85c", short: "TAR" },
  { value: "tar.gz", ext: "tar.gz", secret: false, color: "#d9534f", short: "GZ" },
  { value: "tar.bz2", ext: "tar.bz2", secret: false, color: "#8e6bbf", short: "BZ2" },
  { value: "tar.xz", ext: "tar.xz", secret: false, color: "#2fa8a0", short: "XZ" },
  { value: "tar.zst", ext: "tar.zst", secret: false, color: "#c9a227", short: "ZST" },
  { value: "lzma", ext: "lzma", secret: false, color: "#6f8ba8", short: "LZMA" },
  { value: "lz", ext: "lz", secret: false, color: "#7d9a72", short: "LZ" },
  { value: "br", ext: "br", secret: false, color: "#b06a4a", short: "BR" },
  { value: "lz4", ext: "lz4", secret: false, color: "#a06fa8", short: "LZ4" },
];

/** 单文件流：只容得下一个文件，面板里据此提示「先打 tar」。 */
export function isSingleStream(value: CreateFormatValue): boolean {
  return value === "lzma" || value === "lz" || value === "br" || value === "lz4";
}

/** 系统里装了 `rar` 才能写的格式；界面上据此隐藏对应选项。 */
export function needsRarCli(value: CreateFormatValue): boolean {
  return value === "rar";
}

/** 剥掉格式后缀，`p3src.tar.gz` → `p3src` */
export function stemOf(path: string): string {
  const name = path.split("/").pop() ?? path;
  for (const item of FORMATS) {
    const suffix = `.${item.ext}`;
    if (name.toLowerCase().endsWith(suffix)) return name.slice(0, -suffix.length);
  }
  const dot = name.lastIndexOf(".");
  return dot > 0 ? name.slice(0, dot) : name;
}
