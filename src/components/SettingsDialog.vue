<script setup lang="ts">
/**
 * 设置面板（⌘,）。做成 sheet 而不是单独窗口：
 * 设置项不多，单独一个窗口反而多一层窗口管理；Keka 也是同窗口弹面板。
 *
 * 每改一项就立刻落盘，没有「保存」按钮——macOS 上大部分偏好面板都这样。
 */
import { computed, onMounted, onUnmounted, ref } from "vue";
import { FORMATS } from "../formats";
import { rarAvailable } from "../api";
import { t } from "../i18n";
import { notificationPermission, openNotificationSettings, passwordClear, passwordSave } from "../api";
import { usePrefsStore } from "../stores/prefs";
import type { ConflictPolicy, SymlinkPolicy } from "../stores/prefs";

const props = defineProps<{ embedded?: boolean }>();
const emit = defineEmits<{ (e: "close"): void }>();
const prefs = usePrefsStore();

/**
 * 通知授权：macOS 拒过一次之后就不会再弹，只能跳到系统设置里改。
 * 状态是从 UNUserNotificationCenter 现问的，不是猜的。
 */
const notif = ref<"granted" | "denied" | "undetermined" | "other" | "">("");

async function refreshNotif() {
  try {
    notif.value = (await notificationPermission()) as typeof notif.value;
  } catch {
    notif.value = "other";
  }
}

async function fixNotif() {
  if (notif.value === "denied") {
    await openNotificationSettings();
    return;
  }
  try {
    notif.value = (await notificationPermission(true)) as typeof notif.value;
  } catch {
    notif.value = "other";
  }
}

onMounted(() => void refreshNotif());

// rar 只有装了 RARLAB 的 `rar` 才写得出来，没装就不列出来
const rarReady = ref(false);
onMounted(() => {
  void rarAvailable()
    .then((ready) => (rarReady.value = ready))
    .catch(() => (rarReady.value = false));
});
const formats = computed(() =>
  FORMATS.filter((item) => item.value !== "rar" || rarReady.value),
);

const TEMP_OPTIONS = [
  { value: 0, label: () => t("settings.tempKeep.never") },
  { value: 1, label: () => t("settings.tempKeep.day") },
  { value: 3, label: () => t("settings.tempKeep.days", { n: 3 }) },
  { value: 7, label: () => t("settings.tempKeep.days", { n: 7 }) },
  { value: 30, label: () => t("settings.tempKeep.days", { n: 30 }) },
];

const notifLabel = computed(() => {
  switch (notif.value) {
    case "granted":
      return t("settings.notify.granted");
    case "denied":
      return t("settings.notify.denied");
    case "undetermined":
      return t("settings.notify.ask");
    default:
      return notif.value ? t("settings.notify.unknown") : "";
  }
});

function setLocale(value: string) {
  void prefs.patch({ locale: value as "system" | "zh" | "en" });
}

function setConflict(value: string) {
  void prefs.patch({ conflict: value as ConflictPolicy });
}

function setFormat(value: string) {
  void prefs.patch({ defaultFormat: value });
}

function setTempKeep(value: string) {
  void prefs.patch({ tempKeepDays: Number(value) });
}

function setLevel(value: string) {
  void prefs.patch({ level: Number(value) });
}

/**
 * 扩展属性只有 zip 与 tar 家族有地方放（`__MACOSX/._*` 与 pax 头）。
 * 7z / RAR / 单流压缩都没有，开关在这里照样能改（改的是全局偏好），
 * 但要如实说明「当前默认格式下不会写入」，免得以为开关失效。
 */
const XATTR_FORMATS = ["zip", "tar", "tar.gz", "tar.bz2", "tar.xz", "tar.zst"];
const xattrSupported = computed(() => XATTR_FORMATS.includes(prefs.defaultFormat));

function setSplit(value: string) {
  const mb = Number(value);
  void prefs.patch({ splitMb: Number.isFinite(mb) ? Math.max(0, Math.min(10240, Math.round(mb))) : 0 });
}

function setConcurrency(value: string) {
  const n = Number(value);
  void prefs.patch({ concurrency: Number.isFinite(n) ? Math.max(1, Math.min(4, Math.round(n))) : 1 });
}

/** 线程数：0 = 自动（7z 会吃满核数），上限 64 */
function setThreads(value: string) {
  const n = Number.parseInt(value, 10);
  void prefs.patch({ threads: Number.isFinite(n) ? Math.max(0, Math.min(64, n)) : 0 });
}

/** 排除规则：逗号、分号、换行都算分隔符，顺手去空 */
function setExclude(value: string) {
  const list = value
    .split(/[,;\n]/)
    .map((item) => item.trim())
    .filter(Boolean);
  void prefs.patch({ excludePatterns: list });
}

function setSymlinks(value: string) {
  void prefs.patch({ symlinks: value as SymlinkPolicy });
}

/**
 * 密码不在 prefs 里：输入框只是「写入通道」，实际值存 macOS 钥匙串。
 * 保存成功后 `prefs.rememberPassword` 变成 true，压缩时后端自己去钥匙串取。
 */
const passwordInput = ref("");
const passwordBusy = ref(false);
const passwordError = ref("");

async function savePassword() {
  const value = passwordInput.value.trim();
  if (!value || passwordBusy.value) return;
  passwordBusy.value = true;
  passwordError.value = "";
  try {
    await passwordSave(value);
    await prefs.patch({ rememberPassword: true });
    passwordInput.value = "";
  } catch (err) {
    passwordError.value = err instanceof Error ? err.message : String(err);
  } finally {
    passwordBusy.value = false;
  }
}

async function clearPassword() {
  passwordBusy.value = true;
  passwordError.value = "";
  try {
    await passwordClear();
    await prefs.patch({ rememberPassword: false });
    passwordInput.value = "";
  } catch (err) {
    passwordError.value = err instanceof Error ? err.message : String(err);
  } finally {
    passwordBusy.value = false;
  }
}

/** 五档对应 Keka 的压缩方法：存储 / 快 / 正常 / 慢 / 极限 */
const LEVEL_LABELS = [
  "settings.level.store",
  "settings.level.fast",
  "settings.level.normal",
  "settings.level.slow",
  "settings.level.max",
] as const;

function levelLabel(level: number): string {
  return t(LEVEL_LABELS[Math.max(0, Math.min(4, level))]);
}

function toggle(
  key:
    | "autoCheckUpdate"
    | "showPathHint"
    | "revealAfterExtract"
    | "extractIntoFolder"
    | "excludeMac"
    | "keepXattrs"
    | "eachSource"
    | "encryptHeader"
    | "verify"
    | "solid",
  value: boolean,
) {
  void prefs.patch({ [key]: value } as never);
}

function onKeydown(event: KeyboardEvent) {
  if (event.key === "Escape") {
    event.preventDefault();
    emit("close");
  }
}

onMounted(() => window.addEventListener("keydown", onKeydown));
onUnmounted(() => window.removeEventListener("keydown", onKeydown));
</script>

<template>
  <div :class="props.embedded ? 'embed' : 'sheet-backdrop'" @click.self="emit('close')">
    <section class="sheet" role="dialog" :aria-label="t('settings.aria')">
      <header class="sheet-head">
        <h2 class="sheet-title">{{ t("settings.title") }}</h2>
      </header>

      <div class="sheet-body">
        <p class="pref-section">{{ t("settings.section.general") }}</p>

        <div class="pref-row">
          <span class="pref-label">{{ t("settings.locale") }}</span>
          <select
            class="popup"
            :value="prefs.locale"
            @change="setLocale(($event.target as HTMLSelectElement).value)"
          >
            <option value="system">{{ t("settings.locale.system") }}</option>
            <option value="zh">{{ t("settings.locale.zh") }}</option>
            <option value="en">{{ t("settings.locale.en") }}</option>
          </select>
        </div>

        <label class="pref-row">
          <span class="pref-label">{{ t("settings.autoUpdate") }}</span>
          <input
            class="check"
            type="checkbox"
            :checked="prefs.autoCheckUpdate"
            @change="toggle('autoCheckUpdate', ($event.target as HTMLInputElement).checked)"
          />
        </label>

        <p class="pref-section">{{ t("settings.section.extract") }}</p>

        <div class="pref-row">
          <span class="pref-label">{{ t("settings.conflict") }}</span>
          <select
            class="popup is-wide"
            :value="prefs.conflict"
            @change="setConflict(($event.target as HTMLSelectElement).value)"
          >
            <option value="rename">{{ t("settings.conflict.rename") }}</option>
            <option value="skip">{{ t("settings.conflict.skip") }}</option>
            <option value="overwrite">{{ t("settings.conflict.overwrite") }}</option>
            <option value="ask">{{ t("settings.conflict.ask") }}</option>
          </select>
        </div>

        <label class="pref-row">
          <span class="pref-label">{{ t("settings.intoFolder") }}</span>
          <input
            class="check"
            type="checkbox"
            :checked="prefs.extractIntoFolder"
            @change="toggle('extractIntoFolder', ($event.target as HTMLInputElement).checked)"
          />
        </label>

        <label class="pref-row">
          <span class="pref-label">{{ t("settings.reveal") }}</span>
          <input
            class="check"
            type="checkbox"
            :checked="prefs.revealAfterExtract"
            @change="toggle('revealAfterExtract', ($event.target as HTMLInputElement).checked)"
          />
        </label>

        <p class="pref-section">{{ t("settings.section.compress") }}</p>

        <div class="pref-row">
          <span class="pref-label">{{ t("settings.defaultFormat") }}</span>
          <select
            class="popup"
            :value="prefs.defaultFormat"
            @change="setFormat(($event.target as HTMLSelectElement).value)"
          >
            <option v-for="item in formats" :key="item.value" :value="item.value">
              {{ item.value.toUpperCase() }}
            </option>
          </select>
        </div>

        <div class="pref-col">
          <div class="col-head">
            <span class="pref-label">{{ t("settings.level") }}</span>
            <span class="col-value">{{ levelLabel(prefs.level) }}</span>
          </div>
          <input
            class="slider"
            type="range"
            min="0"
            max="4"
            step="1"
            :value="prefs.level"
            @input="setLevel(($event.target as HTMLInputElement).value)"
          />
          <div class="ticks">
            <span>{{ t("settings.level.store") }}</span>
            <span>{{ t("settings.level.fast") }}</span>
            <span>{{ t("settings.level.normal") }}</span>
            <span>{{ t("settings.level.slow") }}</span>
            <span>{{ t("settings.level.max") }}</span>
          </div>
        </div>

        <div class="pref-row">
          <span class="pref-label">{{ t("settings.split") }}</span>
          <span class="num-wrap">
            <input
              class="num"
              type="number"
              min="0"
              max="10240"
              step="1"
              :value="prefs.splitMb"
              @change="setSplit(($event.target as HTMLInputElement).value)"
            />
            <span class="unit">MB</span>
          </span>
        </div>

        <div class="pref-row">
          <span class="pref-label">{{ t("settings.concurrency") }}</span>
          <select
            class="popup"
            :value="prefs.concurrency"
            @change="setConcurrency(($event.target as HTMLSelectElement).value)"
          >
            <option v-for="n in 4" :key="n" :value="n">{{ t("settings.concurrency.n", { n }) }}</option>
          </select>
        </div>
        <p class="col-tip pref-hint">{{ t("settings.concurrency.tip") }}</p>

        <div class="pref-row">
          <span class="pref-label">{{ t("settings.threads") }}</span>
          <span class="num-wrap">
            <input
              class="num"
              type="number"
              min="0"
              max="64"
              step="1"
              :value="prefs.threads"
              @change="setThreads(($event.target as HTMLInputElement).value)"
            />
            <span class="unit">{{ prefs.threads === 0 ? t("settings.threads.auto") : "" }}</span>
          </span>
        </div>
        <p class="col-tip pref-hint">{{ t("settings.threads.tip") }}</p>

        <div class="pref-row">
          <span class="pref-label">{{ t("settings.exclude") }}</span>
          <input
            class="text"
            type="text"
            :value="prefs.excludePatterns.join(', ')"
            :placeholder="t('settings.exclude.ph')"
            @change="setExclude(($event.target as HTMLInputElement).value)"
          />
        </div>
        <p class="col-tip pref-hint">{{ t("settings.exclude.tip") }}</p>

        <label class="pref-row">
          <span class="pref-label">{{ t("settings.solid") }}</span>
          <input
            class="check"
            type="checkbox"
            :checked="prefs.solid"
            @change="toggle('solid', ($event.target as HTMLInputElement).checked)"
          />
        </label>
        <p class="col-tip pref-hint">{{ t("settings.solid.tip") }}</p>

        <label class="pref-row">
          <span class="pref-label">{{ t("settings.encryptHeader") }}</span>
          <input
            class="check"
            type="checkbox"
            :checked="prefs.encryptHeader"
            @change="toggle('encryptHeader', ($event.target as HTMLInputElement).checked)"
          />
        </label>
        <p class="col-tip pref-hint">{{ t("settings.encryptHeader.tip") }}</p>

        <div class="pref-row">
          <span class="pref-label">{{ t("settings.symlinks") }}</span>
          <select
            class="popup"
            :value="prefs.symlinks"
            @change="setSymlinks(($event.target as HTMLSelectElement).value)"
          >
            <option value="skip">{{ t("settings.symlinks.skip") }}</option>
            <option value="store">{{ t("settings.symlinks.store") }}</option>
            <option value="follow">{{ t("settings.symlinks.follow") }}</option>
          </select>
        </div>

        <div class="pref-col">
          <div class="col-head">
            <span class="pref-label">{{ t("settings.password") }}</span>
            <button
              v-if="prefs.rememberPassword"
              class="link"
              type="button"
              :disabled="passwordBusy"
              @click="clearPassword"
            >
              {{ t("settings.password.clear") }}
            </button>
          </div>
          <input
            class="text"
            type="password"
            autocomplete="off"
            spellcheck="false"
            :value="passwordInput"
            :placeholder="prefs.rememberPassword ? t('settings.password.saved') : ''"
            @input="passwordInput = ($event.target as HTMLInputElement).value"
            @change="savePassword"
            @keyup.enter="savePassword"
          />
          <p v-if="passwordError" class="col-tip error">{{ passwordError }}</p>
          <p v-else class="col-tip">{{ t("settings.password.tip") }}</p>
        </div>

        <label class="pref-row">
          <span class="pref-label">{{ t("settings.eachSource") }}</span>
          <input
            class="check"
            type="checkbox"
            :checked="prefs.eachSource"
            @change="toggle('eachSource', ($event.target as HTMLInputElement).checked)"
          />
        </label>
        <p class="col-tip pref-hint">{{ t("settings.eachSource.tip") }}</p>

        <label class="pref-row">
          <span class="pref-label">{{ t("settings.excludeMac") }}</span>
          <input
            class="check"
            type="checkbox"
            :checked="prefs.excludeMac"
            @change="toggle('excludeMac', ($event.target as HTMLInputElement).checked)"
          />
        </label>

        <label class="pref-row" :class="{ 'pref-row-muted': !xattrSupported }">
          <span class="pref-label">{{ t("settings.keepXattrs") }}</span>
          <input
            class="check"
            type="checkbox"
            :checked="prefs.keepXattrs"
            @change="toggle('keepXattrs', ($event.target as HTMLInputElement).checked)"
          />
        </label>
        <p class="col-tip pref-hint">{{ t("settings.keepXattrs.tip") }}</p>
        <p v-if="!xattrSupported" class="col-tip pref-hint pref-warn">{{ t("settings.keepXattrs.off") }}</p>

        <label class="pref-row">
          <span class="pref-label">{{ t("settings.verify") }}</span>
          <input
            class="check"
            type="checkbox"
            :checked="prefs.verify"
            @change="toggle('verify', ($event.target as HTMLInputElement).checked)"
          />
        </label>

        <div class="pref-row">
          <span class="pref-label">{{ t("settings.notify") }}</span>
          <div class="pref-inline">
            <span class="notif-state" :data-state="notif">{{ notifLabel }}</span>
            <button
              v-if="notif && notif !== 'granted'"
              class="link-button"
              type="button"
              @click="fixNotif"
            >
              {{ notif === "denied" ? t("settings.notify.open") : t("settings.notify.allow") }}
            </button>
          </div>
        </div>

        <p class="pref-section">{{ t("settings.section.maintenance") }}</p>

        <div class="pref-row">
          <span class="pref-label">{{ t("settings.tempKeep") }}</span>
          <select
            class="popup"
            :value="String(prefs.tempKeepDays)"
            @change="setTempKeep(($event.target as HTMLSelectElement).value)"
          >
            <option v-for="item in TEMP_OPTIONS" :key="item.value" :value="String(item.value)">
              {{ item.label() }}
            </option>
          </select>
        </div>
      </div>

      <footer class="sheet-foot">
        <p class="foot-note">{{ t("settings.foot.hint") }}</p>
        <button class="primary-button" type="button" @click="emit('close')">
          {{ t("settings.done") }}
        </button>
      </footer>
    </section>
  </div>
</template>

<style scoped>
/* Keka 的偏好面板是深色的，跟着主窗口走，不再跟系统明暗切换 */
.sheet-backdrop {
  position: fixed;
  inset: 0;
  padding: 12px;
  display: flex;
  align-items: center;
  justify-content: center;
  background: var(--scrim);
  z-index: 45;
}

/* 独立窗口形态：铺满整个窗口，不要圆角和阴影 */
.embed {
  position: fixed;
  inset: 0;
  display: flex;
}

.embed .sheet {
  width: 100%;
  max-height: none;
  border: 0;
  border-radius: 0;
  box-shadow: none;
}

.sheet {
  /* 主窗口最窄 340：面板不能比窗口还宽，窄窗下贴着边站 */
  width: min(380px, calc(100vw - 24px));
  max-height: calc(100vh - 24px);
  display: flex;
  flex-direction: column;
  border-radius: 10px;
  background: var(--bg-elevated);
  color: rgb(var(--ink-rgb) / 0.92);
  border: 1px solid rgb(var(--ink-rgb) / 0.1);
  box-shadow: var(--shadow-pop);
  overflow: hidden;
}

.sheet-head {
  flex: none;
  padding: 13px 14px 4px;
}

.sheet-title {
  margin: 0;
  font-size: 13px;
  font-weight: 600;
}

.sheet-body {
  flex: 1;
  min-height: 0;
  overflow: auto;
  padding: 0 14px 10px;
}

.pref-section {
  margin: 12px 0 5px;
  font-size: 10.5px;
  font-weight: 600;
  letter-spacing: 0.02em;
  text-transform: none;
  color: rgb(var(--ink-rgb) / 0.42);
}

.pref-inline {
  display: flex;
  align-items: center;
  gap: 8px;
}

.notif-state {
  color: rgb(var(--ink-rgb) / 0.55);
  font-size: 11.5px;
}

.notif-state[data-state="denied"] { color: #ff9f0a; }

.link-button {
  padding: 0;
  border: 0;
  background: transparent;
  color: #0a84ff;
  font-family: inherit;
  font-size: 11.5px;
  cursor: default;
}

.link-button:hover { text-decoration: underline; }

.pref-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  min-height: 26px;
  padding: 2px 0;
}

.pref-col {
  padding: 2px 0 4px;
}

.col-head {
  display: flex;
  align-items: baseline;
  justify-content: space-between;
  gap: 12px;
}

.col-value {
  font-size: 11px;
  color: rgb(var(--ink-rgb) / 0.5);
}

.pref-label {
  font-size: 12px;
  color: rgb(var(--ink-rgb) / 0.88);
}

/*
 * 下拉框交给 AppKit 自己画：圆角、箭头、按下高亮、焦点环都是系统给的，
 * 系统换强调色/换深色外观时不用跟着改。
 *
 * 面板底色随系统明暗，这里声明 `color-scheme: light dark`，
 * 免得浅色外观下原生控件被画成白底，跟旁边的行对不上。
 */
.popup {
  appearance: auto;
  color-scheme: light dark;
  min-width: 108px;
  max-width: 190px;
  font-family: inherit;
  font-size: 12px;
  cursor: default;
}

.popup.is-wide { max-width: 200px; }

.check {
  width: 14px;
  height: 14px;
  margin: 0;
  accent-color: #0a84ff;
  cursor: default;
}

/* 压缩方法：Keka 那条带刻度的滑杆（原生控件在深色下太肥，自己画） */
.slider {
  -webkit-appearance: none;
  appearance: none;
  width: 100%;
  height: 14px;
  margin: 4px 0 0;
  background: transparent;
  cursor: default;
}

.slider::-webkit-slider-runnable-track {
  height: 3px;
  border-radius: 2px;
  background: rgb(var(--ink-rgb) / 0.26);
}

.slider::-webkit-slider-thumb {
  -webkit-appearance: none;
  width: 12px;
  height: 12px;
  margin-top: -4.5px;
  border-radius: 50%;
  background: #f2f2f4;
  box-shadow: 0 1px 2px rgb(0 0 0 / 0.22);
}

.ticks {
  display: flex;
  justify-content: space-between;
  font-size: 10px;
  color: rgb(var(--ink-rgb) / 0.36);
}

.num-wrap { display: inline-flex; align-items: center; gap: 5px; }

/* 单行输入/数字框跟下拉框一样交给系统画，面板里三种控件才是一套 */
.num,
.text {
  appearance: auto;
  color-scheme: light dark;
  height: 24px;
  padding: 0 6px;
  font-family: inherit;
  font-size: 12px;
  color: #fff;
}

.num { width: 64px; text-align: right; }
.text { width: 100%; }

.unit { font-size: 11px; color: rgb(var(--ink-rgb) / 0.42); }

.col-tip {
  margin: 5px 0 0;
  &.pref-hint { margin: 0 0 8px; }
  font-size: 10px;
  color: rgb(var(--ink-rgb) / 0.34);

  &.error { color: #e07b6a; }
  /* 当前格式用不上这一项：比普通提示亮一点，但不抢眼 */
  &.pref-warn { margin-top: -4px; color: #d09246; }
}

/* 当前格式不放 xattr 时，整行的字压暗一档，和上面那条黄字一起说明情况 */
.pref-row-muted .pref-label { color: rgb(var(--ink-rgb) / 0.5); }

.link {
  padding: 0;
  border: 0;
  background: none;
  font-size: 10px;
  color: rgba(120, 170, 255, 0.85);
  cursor: pointer;

  &:hover { text-decoration: underline; }
  &:disabled { opacity: 0.5; cursor: default; }
}

.sheet-foot {
  flex: none;
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  padding: 9px 14px 11px;
  border-top: 1px solid rgb(var(--ink-rgb) / 0.07);
}

.foot-note {
  margin: 0;
  font-size: 10px;
  color: rgb(var(--ink-rgb) / 0.34);
}

.sheet-foot .primary-button {
  height: 24px;
  padding: 0 12px;
  border: 1px solid rgb(var(--ink-rgb) / 0.12);
  border-radius: 6px;
  background: rgb(var(--ink-rgb) / 0.1);
  color: rgb(var(--ink-rgb) / 0.9);
  font-family: inherit;
  font-size: 11.5px;
  cursor: default;
}

.sheet-foot .primary-button:hover { background: rgb(var(--ink-rgb) / 0.16); }
</style>
