/** 压缩格式表：面板与主窗顶部选择器共用。 */
export interface FormatMeta {
  value: CreateFormatValue;
  /** 扩展名（tar.gz 这种是两段） */
  ext: string;
  /** 加密只对 zip 有效 */
  secret: boolean;
  /** 图标底色，沿用 Keka 那种“一种格式一个色”的观感 */
  color: string;
  /** 图标里的短名 */
  short: string;
}

export type CreateFormatValue =
  | "zip"
  | "7z"
  | "tar"
  | "tar.gz"
  | "tar.bz2"
  | "tar.xz"
  | "tar.zst";

export const FORMATS: FormatMeta[] = [
  { value: "zip", ext: "zip", secret: true, color: "#3b82f6", short: "ZIP" },
  // 7z 加密写入走随包的 7zz 二进制（sevenz-rust 自己写不了加密包）
  { value: "7z", ext: "7z", secret: true, color: "#8b6f47", short: "7Z" },
  { value: "tar", ext: "tar", secret: false, color: "#5cb85c", short: "TAR" },
  { value: "tar.gz", ext: "tar.gz", secret: false, color: "#d9534f", short: "GZ" },
  { value: "tar.bz2", ext: "tar.bz2", secret: false, color: "#8e6bbf", short: "BZ2" },
  { value: "tar.xz", ext: "tar.xz", secret: false, color: "#2fa8a0", short: "XZ" },
  { value: "tar.zst", ext: "tar.zst", secret: false, color: "#c9a227", short: "ZST" },
];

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
