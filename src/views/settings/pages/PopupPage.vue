<script setup lang="ts">
// The question window: whether this Mac pops one up, how it behaves and looks, how big it opens,
// the voice input in it, and the quick replies it offers. Everything about the window itself is
// here, so changing how questions appear is one page.
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import { openInbox, openTestPopup } from "../../../lib/ipc";
import { primaryModifierLabel, primaryShortcutLabel } from "../../../lib/platform";
import { formatShortcut } from "../../../lib/shortcut";
import type { PopupAnimation, PopupSubmitKey, WindowEffect } from "../../../lib/types";
import { useSettingsContext } from "../context";
import { MIN_POPUP_HEIGHT, MIN_POPUP_WIDTH } from "../useChannels";
import InboxOptions from "../InboxOptions.vue";
import QuickRepliesCard from "../QuickRepliesCard.vue";
import SCallout from "../shell/SCallout.vue";
import SGroup from "../shell/SGroup.vue";
import SPageHead from "../shell/SPageHead.vue";
import SRow from "../shell/SRow.vue";
import SSeg from "../shell/SSeg.vue";
import SSwitch from "../shell/SSwitch.vue";

const { t } = useI18n();
const ctx = useSettingsContext();
const {
  isMac,
  persist,
  stepWidth,
  stepHeight,
  changeSubmitKey,
  glassSupported,
  effectiveWindowEffect,
  changeWindowEffect,
  changeAnimation,
  soundSupport,
  changePopupSound,
  previewSound,
  SPEECH_LANGUAGES,
  changeSpeechLanguage,
  recordingShortcut,
  shortcutPreview,
  shortcutError,
  startRecordShortcut,
  clearShortcut,
} = ctx;
// The window renders its pages once the config has loaded.
const config = computed(() => ctx.config.value!);
const popup = computed(() => config.value.channels.popup);

const submitKey = computed<PopupSubmitKey>(() => config.value.general.popupSubmitKey ?? "cmdEnter");
const submitKeys = computed<{ value: PopupSubmitKey; label: string }[]>(() => [
  {
    value: "cmdEnter",
    label: t("settings.popupBehavior.submitKeyCmdEnter", { shortcut: primaryShortcutLabel("enter") }),
  },
  { value: "enter", label: t("settings.popupBehavior.submitKeyEnter") },
]);
const submitKeyHint = computed(() =>
  submitKey.value === "enter"
    ? t("settings.popupBehavior.submitKeyEnterHint")
    : t("settings.popupBehavior.submitKeyCmdEnterHint", { shortcut: primaryShortcutLabel("enter") }),
);

const effects = computed<{ value: WindowEffect; label: string }[]>(() => [
  { value: "solid", label: t("settings.popupBehavior.effectSolid") },
  { value: "blur", label: t("settings.popupBehavior.effectBlur") },
  ...(glassSupported.value ? [{ value: "glass" as const, label: t("settings.popupBehavior.effectGlass") }] : []),
]);
// The values are the macOS window animation behaviours (none / document window / alert panel);
// the labels describe how noticeable the animation is rather than naming the system API.
const animations = computed<{ value: PopupAnimation; label: string }[]>(() => [
  { value: "none", label: t("settings.popupBehavior.animNone") },
  { value: "document", label: t("settings.popupBehavior.animDocument") },
  { value: "alert", label: t("settings.popupBehavior.animAlert") },
]);

async function openAfterSave(open: () => Promise<void>) {
  if (await ctx.flushSettings()) await open();
}

function dismissWindowModeNotice() {
  config.value.channels.popup.windowMode = "merged";
  void ctx.unsetPath("channels.popup.windowMode");
}
</script>

<template>
  <SPageHead :title="t('settings.ui.nav.popup')">
    <template #action>
      <button class="btn" type="button" data-testid="popup-test"
        :disabled="!popup.enabled"
        :title="!popup.enabled ? t('settings.popupBehavior.testPopupDisabled') : undefined"
        @click="openAfterSave(openTestPopup)">
        {{ t("settings.ui.popup.testAction") }}
      </button>
    </template>
  </SPageHead>

  <!-- The "independent windows" mode is gone; a config that still has it is told once and can dismiss. -->
  <SCallout v-if="popup.windowMode === 'independent'" tone="info" data-testid="window-mode-retired-notice">
    {{ t("settings.channels.windowModeRetiredNotice") }}
    <template #action>
      <button type="button" class="btn" data-testid="window-mode-retired-dismiss" @click="dismissWindowModeNotice">
        {{ t("settings.channels.windowModeRetiredDismiss") }}
      </button>
    </template>
  </SCallout>

  <SGroup id="popup-enable" :footer="popup.enabled ? undefined : t('settings.ui.popup.offFooter')">
    <SRow :title="t('settings.ui.popup.enable')">
      <SSwitch
        v-model="popup.enabled"
        :label="t('settings.ui.popup.enable')"
        testid="popup-enabled"
        @change="persist"
      />
    </SRow>
  </SGroup>

  <SGroup id="popup-design" :title="t('settings.ui.popup.design')">
    <SRow
      id="persistent-inbox"
      :title="t('settings.popupBehavior.newWindowDesign')"
      :tip="t('settings.popupBehavior.newWindowDesignTip')"
    >
      <button v-if="config.general.newWindowDesign && !ctx.embedded" class="btn" type="button" @click="openAfterSave(openInbox)">
        {{ t("settings.popupBehavior.openInbox") }}
      </button>
      <SSwitch
        v-model="config.general.newWindowDesign"
        :label="t('settings.popupBehavior.newWindowDesign')"
        testid="persistent-inbox"
        @change="persist"
      />
    </SRow>
    <InboxOptions v-if="config.general.newWindowDesign" />
  </SGroup>

  <SGroup id="popup-behavior" :title="t('settings.popupBehavior.title')">
    <SRow v-if="!config.general.newWindowDesign" id="always-on-top" :title="t('settings.popupBehavior.alwaysOnTop')">
      <SSwitch v-model="config.general.alwaysOnTop" :label="t('settings.popupBehavior.alwaysOnTop')" @change="persist" />
    </SRow>
    <SRow id="submit-key" :title="t('settings.popupBehavior.submitKey')" :tip="submitKeyHint">
      <SSeg
        :model-value="submitKey"
        :options="submitKeys"
        :label="t('settings.popupBehavior.submitKey')"
        @change="changeSubmitKey"
      />
    </SRow>
    <SRow id="prewarm" :title="t('settings.popupBehavior.prewarm')" :tip="t('settings.popupBehavior.prewarmHint')">
      <SSwitch v-model="config.general.popupPrewarm" :label="t('settings.popupBehavior.prewarm')" @change="persist" />
    </SRow>
    <SRow
      id="vertical-questions"
      :title="t('settings.experimental.verticalQuestionsTitle')"
      :tip="t('settings.experimental.verticalQuestionsDesc')"
    >
      <SSwitch
        v-model="config.experimental.verticalQuestions"
        :label="t('settings.experimental.verticalQuestionsTitle')"
        @change="persist"
      />
    </SRow>
  </SGroup>

  <SGroup v-if="isMac || soundSupport.kind !== 'none'" id="popup-look" :title="t('settings.ui.popup.look')">
    <template v-if="isMac">
      <SRow id="window-effect" :title="t('settings.popupBehavior.windowEffect')">
        <SSeg
          :model-value="effectiveWindowEffect"
          :options="effects"
          :label="t('settings.popupBehavior.windowEffect')"
          @change="changeWindowEffect"
        />
      </SRow>
      <SRow v-if="!config.general.newWindowDesign" id="appear-animation" :title="t('settings.popupBehavior.appearAnimation')">
        <SSeg
          :model-value="config.general.appearAnimation"
          :options="animations"
          :label="t('settings.popupBehavior.appearAnimation')"
          @change="changeAnimation"
        />
      </SRow>
    </template>
    <SRow
      v-if="soundSupport.kind !== 'none'"
      id="sound"
      :title="t('settings.popupBehavior.sound')"
      :tip="isMac ? t('settings.popupBehavior.soundTipMac') : t('settings.popupBehavior.soundTip')"
    >
      <select
        class="select"
        :value="config.general.popupSound"
        :aria-label="t('settings.popupBehavior.sound')"
        @change="changePopupSound(($event.target as HTMLSelectElement).value)"
      >
        <option value="">{{ t("settings.popupBehavior.soundOff") }}</option>
        <template v-if="soundSupport.kind === 'named'">
          <option v-for="name in soundSupport.names" :key="name" :value="name">{{ name }}</option>
        </template>
        <option v-else value="default">{{ t("settings.popupBehavior.soundOn") }}</option>
      </select>
      <button class="btn" type="button" :disabled="!config.general.popupSound" @click="previewSound">
        {{ t("settings.popupBehavior.soundPreview") }}
      </button>
    </SRow>
  </SGroup>

  <SGroup v-if="popup.enabled || config.general.newWindowDesign" id="popup-size" :title="t('settings.ui.popup.size')">
    <SRow :title="t('settings.channels.rememberSize')">
      <SSwitch v-model="popup.rememberSize" :label="t('settings.channels.rememberSize')" @change="persist" />
    </SRow>
    <SRow
      :title="t('settings.channels.defaultWidth')"
      :tip="config.general.newWindowDesign ? t('settings.popupBehavior.answerWidthTip') : undefined"
    >
      <div class="stepper">
        <button type="button" :disabled="popup.width <= MIN_POPUP_WIDTH" :aria-label="t('settings.channels.defaultWidth') + ' −'" @click="stepWidth(-20)">
          −
        </button>
        <span class="val">{{ Math.max(MIN_POPUP_WIDTH, Math.round(popup.width)) }}</span>
        <button type="button" :disabled="popup.width >= 1200" :aria-label="t('settings.channels.defaultWidth') + ' +'" @click="stepWidth(20)">
          +
        </button>
      </div>
    </SRow>
    <SRow :title="t('settings.channels.defaultHeight')">
      <div class="stepper">
        <button type="button" :disabled="popup.height <= MIN_POPUP_HEIGHT" :aria-label="t('settings.channels.defaultHeight') + ' −'" @click="stepHeight(-20)">
          −
        </button>
        <span class="val">{{ Math.max(MIN_POPUP_HEIGHT, Math.round(popup.height)) }}</span>
        <button type="button" :disabled="popup.height >= 1400" :aria-label="t('settings.channels.defaultHeight') + ' +'" @click="stepHeight(20)">
          +
        </button>
      </div>
    </SRow>
  </SGroup>

  <SGroup v-if="isMac" id="speech" :title="t('settings.speech.title')">
    <SRow id="speech-language" :title="t('settings.speech.language')">
      <select
        class="select"
        :value="config.general.speechLanguage"
        :aria-label="t('settings.speech.language')"
        @change="changeSpeechLanguage(($event.target as HTMLSelectElement).value)"
      >
        <option v-for="lang in SPEECH_LANGUAGES" :key="lang.value" :value="lang.value">
          {{ lang.value === "auto" ? t("settings.speech.languageSystem") : lang.label }}
        </option>
      </select>
    </SRow>
    <SRow id="speech-shortcut" :title="t('settings.speech.shortcut')">
      <template v-if="shortcutError || recordingShortcut" #desc>
        <span v-if="shortcutError" class="sx-sub-err">{{
          t("shortcut.conflict." + shortcutError.key, shortcutError.params || {})
        }}</span>
        <template v-else-if="recordingShortcut">{{
          t("settings.speech.recordHint", { modifier: primaryModifierLabel() })
        }}</template>
      </template>
      <button class="btn shortcut-rec" :class="{ recording: recordingShortcut }" type="button" @click="startRecordShortcut">
        {{
          recordingShortcut
            ? shortcutPreview || t("settings.speech.recording")
            : config.general.speechShortcut
              ? formatShortcut(config.general.speechShortcut)
              : t("shortcut.none")
        }}
      </button>
      <button
        class="btn"
        type="button"
        :disabled="!config.general.speechShortcut && !recordingShortcut"
        @click="clearShortcut"
      >
        {{ t("settings.speech.clear") }}
      </button>
    </SRow>
  </SGroup>

  <QuickRepliesCard />
</template>
