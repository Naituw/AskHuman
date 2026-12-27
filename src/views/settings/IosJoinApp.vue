<script setup lang="ts">
// The setup tile and the settings page use the same installation links and QR codes.
import { computed, onBeforeUnmount, ref, watch } from "vue";
import { useI18n } from "vue-i18n";
import { iosPairQr, openPath } from "../../lib/ipc";
import IosRich from "./IosRich.vue";
import { ANDROID_APK_URL, IOS_JOIN_URL } from "./iosLinks";

defineProps<{ preview?: boolean }>();
const emit = defineEmits<{ done: [] }>();
const { t } = useI18n();

const platforms = ["ios", "android"] as const;
const platform = ref<(typeof platforms)[number]>("ios");
const url = computed(() => platform.value === "android" ? ANDROID_APK_URL : IOS_JOIN_URL);
const codes = ref<Record<string, string>>({});
const copied = ref(false);
let timer: ReturnType<typeof setTimeout> | undefined;

watch(url, async (link) => {
  copied.value = false;
  if (codes.value[link]) return;
  try {
    codes.value[link] = await iosPairQr(link);
  } catch {
    /* The browser link is still available. */
  }
}, { immediate: true });

async function copyLink() {
  const link = url.value;
  try {
    await navigator.clipboard.writeText(link);
  } catch {
    return;
  }
  if (link !== url.value) return;
  copied.value = true;
  clearTimeout(timer);
  timer = setTimeout(() => (copied.value = false), 1500);
}
onBeforeUnmount(() => clearTimeout(timer));
</script>

<template>
  <div class="install-options" :class="{ preview }" data-testid="ios-join">
    <div class="install-platforms" role="group" :aria-label="t('settings.channels.ios.step.app')">
      <button
        v-for="id in platforms"
        :key="id"
        type="button"
        class="btn"
        :aria-pressed="platform === id"
        :data-testid="`ios-join-${id}`"
        @click="platform = id"
      >
        {{ id === "ios" ? "iOS · TestFlight" : "Android · APK" }}
      </button>
    </div>
    <div class="ios-join">
      <div v-if="codes[url]" class="ios-qr" data-testid="ios-join-qr" v-html="codes[url]"></div>
      <div class="ios-side">
        <ol class="ios-list">
          <template v-if="platform === 'ios'">
            <li><IosRich :text="t('settings.channels.ios.app.install')" /></li>
            <li>{{ t("settings.channels.ios.app.join") }}</li>
          </template>
          <template v-else>
            <li>{{ t("settings.channels.ios.app.androidDownload") }}</li>
            <li>{{ t("settings.channels.ios.app.androidInstall") }}</li>
          </template>
          <li>{{ t("settings.channels.ios.app.open") }}</li>
        </ol>
        <p class="ios-subdesc">
          {{ t(platform === "ios" ? "settings.channels.ios.app.requires" : "settings.channels.ios.app.direct") }}
        </p>
        <div class="ios-links">
          <button class="btn" type="button" data-testid="ios-join-copy" @click="copyLink">
            {{ copied ? t("settings.channels.ios.app.linkCopied") : t("settings.channels.ios.app.copyLink") }}
          </button>
          <button class="btn" type="button" data-testid="ios-join-open" @click="openPath(url)">
            {{ t(platform === "ios" ? "settings.channels.ios.app.openLink" : "settings.channels.ios.app.openReleases") }}
          </button>
          <span class="spacer"></span>
          <button v-if="!preview" class="btn btn-primary" type="button" data-testid="ios-join-done" @click="emit('done')">
            {{ t("settings.channels.ios.app.done") }}
          </button>
        </div>
      </div>
    </div>
  </div>
</template>

<style scoped>
.install-platforms {
  display: flex;
  gap: 6px;
  margin-bottom: var(--space-3);
}
.install-platforms [aria-pressed="true"] {
  color: var(--accent);
  border-color: currentColor;
  background: color-mix(in srgb, var(--accent) 10%, transparent);
}
.preview {
  border-top: var(--hairline) solid var(--border);
  padding-top: var(--space-3);
  font-size: 12.5px;
  line-height: 1.45;
}
.preview .ios-join, .preview .ios-links {
  display: flex;
  align-items: flex-start;
  gap: var(--space-3);
}
.preview .ios-qr {
  flex: 0 0 132px;
  background: #fff;
  border-radius: 8px;
}
.preview .ios-qr :deep(svg) {
  display: block;
  width: 132px;
  height: 132px;
}
.preview .ios-list {
  margin: 0;
  padding-inline-start: 18px;
}
.preview .ios-subdesc {
  margin-block: var(--space-2);
  color: var(--text-secondary);
}
</style>
