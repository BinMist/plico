/**
 * 预览用的轻量语法高亮。
 *
 * 不引第三方高亮库：一是包体积（预览只是附带功能），二是归档里的文件内容不可信，
 * 越少依赖越安全。做法是每种语言拼一个带分支的正则，单遍扫过去，命中之外的部分
 * 一律转义成纯文本——所以即使文件里有 `<script>`，也只会被当成字符显示。
 *
 * 只处理「看得出版式」的常见语言；认不出的扩展名交给 <pre> 原样显示。
 */

export type Lang =
  | "js"
  | "json"
  | "css"
  | "html"
  | "rust"
  | "python"
  | "shell"
  | "sql"
  | "markdown"
  | "yaml"
  | "plain";

/** 超过这个长度就不再高亮：正则在几十万字符上跑会把预览拖到卡顿。 */
export const HIGHLIGHT_LIMIT = 200_000;

const LANG_BY_EXT: Record<string, Lang> = {
  js: "js",
  mjs: "js",
  cjs: "js",
  jsx: "js",
  ts: "js",
  tsx: "js",
  vue: "js",
  go: "js",
  java: "js",
  kt: "js",
  c: "js",
  h: "js",
  cpp: "js",
  hpp: "js",
  php: "js",
  rb: "js",
  json: "json",
  jsonc: "json",
  css: "css",
  scss: "css",
  less: "css",
  html: "html",
  htm: "html",
  xml: "html",
  svg: "html",
  rs: "rust",
  py: "python",
  sh: "shell",
  zsh: "shell",
  bash: "shell",
  sql: "sql",
  md: "markdown",
  markdown: "markdown",
  yml: "yaml",
  yaml: "yaml",
  toml: "yaml",
  ini: "yaml",
  conf: "yaml",
  cfg: "yaml",
  properties: "yaml",
  env: "yaml",
};

export function langOf(path: string): Lang {
  const name = path.split("/").pop() ?? path;
  const dot = name.lastIndexOf(".");
  if (dot < 0) return "plain";
  return LANG_BY_EXT[name.slice(dot + 1).toLowerCase()] ?? "plain";
}

function escapeHtml(text: string): string {
  return text
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;");
}

const NUM = String.raw`\b(?:0[xX][\da-fA-F]+|0[bB][01]+|\d+(?:\.\d+)?(?:[eE][+-]?\d+)?)\b`;

const JS_KEYWORDS =
  "const|let|var|function|return|if|else|for|while|do|switch|case|default|break|continue|new|class|extends|super|this|import|export|from|as|async|await|try|catch|finally|throw|typeof|instanceof|in|of|null|undefined|true|false|void|delete|yield|static|interface|type|enum|implements|readonly|public|private|protected|package|namespace|declare";

const RUST_KEYWORDS =
  "fn|let|mut|pub|use|mod|struct|enum|trait|impl|for|while|loop|if|else|match|return|self|Self|crate|super|where|as|ref|move|async|await|dyn|const|static|type|unsafe|extern|in|break|continue|true|false|Some|None|Ok|Err";

const PY_KEYWORDS =
  "def|class|return|if|elif|else|for|while|import|from|as|with|try|except|finally|raise|pass|lambda|and|or|not|in|is|None|True|False|global|nonlocal|yield|async|await|assert|del";

const SHELL_KEYWORDS =
  "if|then|else|elif|fi|for|in|do|done|while|case|esac|function|return|local|export|echo|cd|set|source|exit|read|shift";

const SQL_KEYWORDS =
  "SELECT|FROM|WHERE|INSERT|INTO|VALUES|UPDATE|SET|DELETE|CREATE|TABLE|INDEX|VIEW|DROP|ALTER|ADD|JOIN|LEFT|RIGHT|INNER|OUTER|ON|GROUP|BY|ORDER|HAVING|LIMIT|OFFSET|AS|AND|OR|NOT|NULL|IS|IN|LIKE|DISTINCT|UNION|ALL|CASE|WHEN|THEN|ELSE|END|PRIMARY|KEY|FOREIGN|REFERENCES|DEFAULT|BEGIN|COMMIT|ROLLBACK";

/** 一个分支一个命名组；命中哪一组就套哪个 class。 */
function tokenizer(body: string): RegExp {
  return new RegExp(body, "g");
}

const COMMENTS_C = String.raw`\/\*[\s\S]*?\*\/|\/\/[^\n]*`;
const STRINGS_C = String.raw`"(?:[^"\\\n]|\\.)*"|'(?:[^'\\\n]|\\.)*'|\`(?:[^\`\\]|\\.)*\``;

/** Markdown 不在这里：它的结构基于行首，单独处理。 */
const LANG_RULES: Partial<Record<Exclude<Lang, "plain">, RegExp>> = {
  js: tokenizer(
    [
      `(?<comment>${COMMENTS_C})`,
      `(?<string>${STRINGS_C})`,
      `(?<number>${NUM})`,
      `(?<keyword>\\b(?:${JS_KEYWORDS})\\b)`,
    ].join("|"),
  ),
  json: tokenizer(
    [
      `(?<comment>\\/\\/[^\\n]*|\\/\\*[\\s\\S]*?\\*\\/)`,
      `(?<string>"(?:[^"\\\\]|\\\\.)*")`,
      `(?<number>-?${NUM})`,
      `(?<keyword>\\b(?:true|false|null)\\b)`,
    ].join("|"),
  ),
  css: tokenizer(
    [
      `(?<comment>\\/\\*[\\s\\S]*?\\*\\/)`,
      `(?<string>"(?:[^"\\\\]|\\\\.)*"|'(?:[^'\\\\]|\\\\.)*')`,
      `(?<number>#[\\da-fA-F]{3,8}\\b|\\b\\d+(?:\\.\\d+)?(?:px|em|rem|%|vh|vw|s|ms)?\\b)`,
      `(?<tag>^[^{}@\\/][^{}]*?(?=\\{))`,
      `(?<keyword>@[\\w-]+|:[\\w-]+(?=\\s*[;{]))`,
    ].join("|"),
  ),
  // HTML 的标签名、属性名和属性值分开上色，读起来最像编辑器
  html: tokenizer(
    [
      `(?<comment><!--[\\s\\S]*?-->)`,
      `(?<keyword></?[\\w:-]+|/>|>)`,
      `(?<tag>[\\w:-]+(?==))`,
      `(?<string>"[^"]*"|'[^']*')`,
      `(?<number>&[\\w#]+;)`,
    ].join("|"),
  ),
  rust: tokenizer(
    [
      `(?<comment>${COMMENTS_C})`,
      `(?<string>${STRINGS_C}|r#*"[\\s\\S]*?"#*)`,
      `(?<number>${NUM})`,
      `(?<keyword>\\b(?:${RUST_KEYWORDS})\\b)`,
    ].join("|"),
  ),
  python: tokenizer(
    [
      `(?<comment>#[^\\n]*)`,
      `(?<string>"""\\s*.*?\\s*"""|'''\\s*.*?\\s*'''|"(?:[^"\\\\\\n]|\\\\.)*"|'(?:[^'\\\\\\n]|\\\\.)*')`,
      `(?<number>${NUM})`,
      `(?<keyword>\\b(?:${PY_KEYWORDS})\\b)`,
    ].join("|"),
  ),
  shell: tokenizer(
    [
      `(?<comment>#[^\\n]*)`,
      `(?<string>"(?:[^"\\\\]|\\\\.)*"|'[^']*')`,
      `(?<number>\\$\\{[^}]*\\}|\\$[\\w@#?$!*-]+|${NUM})`,
      `(?<keyword>\\b(?:${SHELL_KEYWORDS})\\b)`,
    ].join("|"),
  ),
  sql: tokenizer(
    [
      `(?<comment>--[^\\n]*|\\/\\*[\\s\\S]*?\\*\\/)`,
      `(?<string>'(?:[^']|'')*')`,
      `(?<number>${NUM})`,
      `(?<keyword>\\b(?:${SQL_KEYWORDS})\\b)`,
    ].join("|"),
  ),
  yaml: tokenizer(
    [
      `(?<comment>#[^\\n]*)`,
      `(?<string>"(?:[^"\\\\]|\\\\.)*"|'[^']*')`,
      `(?<number>\\b(?:true|false|null|~)\\b|${NUM})`,
      `(?<tag>^[\\w.-]+(?=[ \\t]*[:=]))`,
    ].join("|"),
  ),
};

const CLASS_BY_GROUP: Record<string, string> = {
  comment: "tok-c",
  string: "tok-s",
  number: "tok-n",
  keyword: "tok-k",
  tag: "tok-t",
};

/** Markdown 单独走：它的结构是行首的 `#`，放进上面的多行正则里会打架。 */
function highlightMarkdown(text: string): string {
  return text
    .split("\n")
    .map((line) => {
      if (/^```/.test(line)) return `<span class="tok-c">${escapeHtml(line)}</span>`;
      const heading = /^(#{1,6}\s.*)$/.exec(line);
      if (heading) return `<span class="tok-k">${escapeHtml(heading[1])}</span>`;
      // 行内的 `代码` 与 **强调** 只做最小处理，其余原样
      const parts: string[] = [];
      let rest = line;
      const inline = /`[^`]+`|\*\*[^*]+\*\*/;
      for (;;) {
        const match = inline.exec(rest);
        if (!match) break;
        parts.push(escapeHtml(rest.slice(0, match.index)));
        const token = match[0];
        const cls = token.startsWith("`") ? "tok-s" : "tok-b";
        parts.push(`<span class="${cls}">${escapeHtml(token)}</span>`);
        rest = rest.slice(match.index + token.length);
      }
      parts.push(escapeHtml(rest));
      return parts.join("");
    })
    .join("\n");
}

/** 把纯文本转成已转义的 HTML；语言不支持或超长时返回 `null`，调用方退回纯文本。 */
export function highlight(text: string, lang: Lang): string | null {
  if (lang === "plain" || text.length > HIGHLIGHT_LIMIT) return null;
  if (lang === "markdown") return highlightMarkdown(text);

  const rule = LANG_RULES[lang];
  if (!rule) return null;
  const out: string[] = [];
  let cursor = 0;
  for (const match of text.matchAll(rule)) {
    const start = match.index ?? 0;
    if (start > cursor) out.push(escapeHtml(text.slice(cursor, start)));
    const groups = match.groups ?? {};
    const name = Object.keys(groups).find((key) => groups[key] !== undefined);
    const body = escapeHtml(match[0]);
    const cls = name ? CLASS_BY_GROUP[name] : undefined;
    out.push(cls ? `<span class="${cls}">${body}</span>` : body);
    cursor = start + match[0].length;
  }
  if (cursor < text.length) out.push(escapeHtml(text.slice(cursor)));
  return out.join("");
}