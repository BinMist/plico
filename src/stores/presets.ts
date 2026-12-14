/**
 * 压缩预设：后端存 `presets.json`，这里只镜像列表 + 应用时把参数灌回偏好。
 *
 * 「应用预设」不写后端预设文件，只改当前偏好——用户在设置里再手动微调也成立，
 * 下次压缩就按微调后的参数走。
 */
import { defineStore } from "pinia";
import { presetDelete, presetSave, presetsList } from "../api";
import type { Preset } from "../types";
import { usePrefsStore, type SymlinkPolicy } from "./prefs";

export const usePresetsStore = defineStore("presets", {
  state: () => ({
    list: [] as Preset[],
    loaded: false,
  }),

  getters: {
    /** 当前偏好与某条预设是否完全一致（差异只看压缩相关的那几项） */
    active(): (preset: Preset) => boolean {
      return (preset) => {
        const prefs = usePrefsStore();
        return (
          preset.format === prefs.defaultFormat &&
          preset.level === prefs.level &&
          preset.solid === prefs.solid &&
          preset.splitMb === prefs.splitMb &&
          preset.encryptHeader === prefs.encryptHeader &&
          preset.excludeMac === prefs.excludeMac &&
          preset.keepXattrs === prefs.keepXattrs &&
          preset.verify === prefs.verify &&
          preset.symlinks === prefs.symlinks
        );
      };
    },
  },

  actions: {
    async load() {
      try {
        this.list = await presetsList();
        this.loaded = true;
      } catch {
        this.list = [];
      }
    },

    /** 把预设灌进偏好，之后每次压缩都按它走 */
    async apply(preset: Preset) {
      const prefs = usePrefsStore();
      await prefs.patch({
        defaultFormat: preset.format,
        level: preset.level,
        solid: preset.solid,
        splitMb: preset.splitMb,
        encryptHeader: preset.encryptHeader,
        excludeMac: preset.excludeMac,
        keepXattrs: preset.keepXattrs,
        verify: preset.verify,
        symlinks: preset.symlinks as SymlinkPolicy,
      });
    },

    /** 攒一条「当前设置」的预设 */
    currentAs(name: string, id = ""): Preset {
      const prefs = usePrefsStore();
      return {
        id,
        name,
        format: prefs.defaultFormat,
        level: prefs.level,
        solid: prefs.solid,
        splitMb: prefs.splitMb,
        encryptHeader: prefs.encryptHeader,
        excludeMac: prefs.excludeMac,
        keepXattrs: prefs.keepXattrs,
        verify: prefs.verify,
        symlinks: prefs.symlinks,
      };
    },

    async save(preset: Preset) {
      this.list = await presetSave(preset);
    },

    async remove(id: string) {
      this.list = await presetDelete(id);
    },
  },
});
