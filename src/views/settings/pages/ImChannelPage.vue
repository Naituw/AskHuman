<script setup lang="ts">
// One IM channel's page (Feishu, Telegram, DingTalk, Slack): the switch, the credentials with the
// connection test and ID auto-detect, the options only some channels have, and the way to the Agent
// tasks switch they share. A channel's fault shows as a banner above, and goes away when it is fixed.
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import BrandBadge from "../../setup/BrandBadge.vue";
import { channelTone } from "../../setup/channelDefs";
import AgentTasksLinkGroup from "../AgentTasksLinkGroup.vue";
import { useSettingsContext } from "../context";
import ImFieldRow from "../ImFieldRow.vue";
import type { ImChannelId } from "../nav";
import { routeLabel } from "../navLabels";
import SCallout from "../shell/SCallout.vue";
import SGroup from "../shell/SGroup.vue";
import SPageHead from "../shell/SPageHead.vue";
import SPill from "../shell/SPill.vue";
import SRow from "../shell/SRow.vue";
import SSwitch from "../shell/SSwitch.vue";

const { t } = useI18n();
const ctx = useSettingsContext();
const {
  route,
  persist,
  secretsReady,
  secretsPresent,
  SECRET_PLACEHOLDER,
  clearSecret,
  channelIssueText,
  channelCardState,
  openChannelGuide,
  cancelDetect,
  telegramTesting,
  telegramMessage,
  telegramError,
  runTelegramTest,
  dingtalkTesting,
  dingtalkDetecting,
  dingtalkDetectCode,
  dingtalkMessage,
  dingtalkError,
  runDingtalkTest,
  runDingtalkDetect,
  feishuTesting,
  feishuDetecting,
  feishuDetectCode,
  feishuMessage,
  feishuError,
  runFeishuTest,
  runFeishuDetect,
  slackTesting,
  slackDetecting,
  slackDetectCode,
  slackMessage,
  slackError,
  runSlackTest,
  runSlackDetect,
} = ctx;
// The window renders its pages once the config has loaded.
const config = computed(() => ctx.config.value!);

const id = computed(() => route.value.child as ImChannelId);
const title = computed(() => routeLabel(route.value, t));
const state = computed(() => channelCardState(id.value));
const issue = computed(() => channelIssueText(id.value));
const channel = computed(() => config.value.channels[id.value]);

/** The switch: write through the shared config and save. */
function setEnabled(enabled: boolean) {
  channel.value.enabled = enabled;
  void persist();
}
</script>

<template>
  <SPageHead :title="title">
    <template #lead><BrandBadge :id="id" :label="title" size="detail" /></template>
    <template #status>
      <SPill v-if="state" :tone="channelTone(state)" dot flat :data-testid="`channel-state-${id}`">{{
        t(`settings.channels.state.${state}`)
      }}</SPill>
      <span v-else aria-busy="true">…</span>
    </template>
    <template #action>
      <button class="btn" type="button" data-testid="channel-guide" @click="openChannelGuide(id)">
        {{ t("settings.channels.setupGuide") }} ↗
      </button>
    </template>
  </SPageHead>

  <!-- The channel's last fault the daemon has not seen recover (it goes away once it does). -->
  <SCallout v-if="issue" tone="warn" data-testid="channel-issue">{{ issue }}</SCallout>

  <SGroup :id="`channel-${id}`">
    <SRow :title="t('settings.ui.im.enable', { name: title })">
      <SSwitch
        :model-value="channel.enabled"
        :label="title"
        :testid="`channel-toggle-${id}`"
        @change="setEnabled"
      />
    </SRow>
  </SGroup>

  <template v-if="channel.enabled">
    <!-- Telegram -->
    <template v-if="id === 'telegram'">
      <SGroup :title="t('settings.ui.im.credentials')">
        <ImFieldRow
          v-model="config.channels.telegram.botToken"
          :label="t('settings.channels.botToken')"
          type="password"
          :placeholder="secretsPresent.telegramToken ? SECRET_PLACEHOLDER : ''"
          @change="persist"
        >
          <button v-if="secretsReady && secretsPresent.telegramToken" class="btn" type="button" @click="clearSecret('telegram')">
            {{ t("settings.channels.clearSecret") }}
          </button>
        </ImFieldRow>
        <ImFieldRow v-model="config.channels.telegram.chatId" :label="t('settings.channels.chatId')" @change="persist" />
        <SRow :title="t('settings.channels.testConnection')">
          <template v-if="telegramMessage" #desc>
            <span :class="telegramError ? 'sx-sub-err' : 'sx-sub-ok'">{{ telegramMessage }}</span>
          </template>
          <button class="btn" type="button" :disabled="!secretsReady || telegramTesting" @click="runTelegramTest">
            {{ telegramTesting ? t("settings.channels.testing") : t("settings.channels.testConnection") }}
          </button>
        </SRow>
      </SGroup>
      <SGroup :title="t('settings.ui.im.options')">
        <ImFieldRow
          v-model="config.channels.telegram.apiBaseUrl"
          :label="t('settings.channels.apiBaseUrl')"
          @change="persist"
        />
      </SGroup>
    </template>

    <!-- DingTalk -->
    <template v-else-if="id === 'dingding'">
      <SGroup :title="t('settings.ui.im.credentials')">
        <ImFieldRow
          v-model="config.channels.dingding.clientId"
          :label="t('settings.channels.clientId')"
          @change="persist"
        />
        <ImFieldRow
          v-model="config.channels.dingding.clientSecret"
          :label="t('settings.channels.clientSecret')"
          type="password"
          :placeholder="secretsPresent.dingdingSecret ? SECRET_PLACEHOLDER : ''"
          @change="persist"
        >
          <button v-if="secretsReady && secretsPresent.dingdingSecret" class="btn" type="button" @click="clearSecret('dingding')">
            {{ t("settings.channels.clearSecret") }}
          </button>
        </ImFieldRow>
        <ImFieldRow v-model="config.channels.dingding.userId" :label="t('settings.channels.userId')" @change="persist">
          <button class="btn" type="button" :disabled="!secretsReady || dingtalkDetecting" @click="runDingtalkDetect">
            {{ dingtalkDetecting ? t("settings.channels.detecting") : t("settings.channels.autoDetect") }}
          </button>
          <button v-if="dingtalkDetecting" class="btn" type="button" @click="cancelDetect">
            {{ t("settings.channels.detectCancel") }}
          </button>
        </ImFieldRow>
        <SRow v-if="dingtalkDetectCode">
          <template #desc>
            <i18n-t keypath="settings.channels.detectHint" tag="span" class="sx-sub-ok">
              <template #code
                ><b>{{ dingtalkDetectCode }}</b></template
              >
            </i18n-t>
          </template>
        </SRow>
        <SRow :title="t('settings.channels.testConnection')">
          <template v-if="dingtalkMessage" #desc>
            <span :class="dingtalkError ? 'sx-sub-err' : 'sx-sub-ok'">{{ dingtalkMessage }}</span>
          </template>
          <button class="btn" type="button" :disabled="!secretsReady || dingtalkTesting" @click="runDingtalkTest">
            {{ dingtalkTesting ? t("settings.channels.testing") : t("settings.channels.testConnection") }}
          </button>
        </SRow>
      </SGroup>
      <SGroup :title="t('settings.ui.im.options')">
        <ImFieldRow
          v-model="config.channels.dingding.cardTemplateId"
          :label="t('settings.channels.cardTemplateId')"
          :placeholder="t('settings.channels.cardTemplateIdPlaceholder')"
          @change="persist"
        />
        <ImFieldRow
          v-model="config.channels.dingding.permissionConfirmCardTemplateId"
          :label="t('settings.channels.permissionCardTemplateId')"
          :placeholder="t('settings.channels.cardTemplateIdPlaceholder')"
          @change="persist"
        />
        <SRow :title="t('settings.channels.inlineSmallText')" :tip="t('settings.channels.inlineSmallTextHint')">
          <SSwitch
            v-model="config.channels.dingding.inlineSmallText"
            :label="t('settings.channels.inlineSmallText')"
            @change="persist"
          />
        </SRow>
        <SRow :title="t('settings.channels.convertTextToDocx')" :tip="t('settings.channels.convertTextToDocxHint')">
          <SSwitch
            v-model="config.channels.dingding.convertTextToDocx"
            :label="t('settings.channels.convertTextToDocx')"
            @change="persist"
          />
        </SRow>
      </SGroup>
    </template>

    <!-- Feishu -->
    <template v-else-if="id === 'feishu'">
      <SGroup :title="t('settings.ui.im.credentials')">
        <ImFieldRow v-model="config.channels.feishu.appId" :label="t('settings.channels.appId')" @change="persist" />
        <ImFieldRow
          v-model="config.channels.feishu.appSecret"
          :label="t('settings.channels.appSecret')"
          type="password"
          :placeholder="secretsPresent.feishuSecret ? SECRET_PLACEHOLDER : ''"
          @change="persist"
        >
          <button v-if="secretsReady && secretsPresent.feishuSecret" class="btn" type="button" @click="clearSecret('feishu')">
            {{ t("settings.channels.clearSecret") }}
          </button>
        </ImFieldRow>
        <ImFieldRow v-model="config.channels.feishu.openId" :label="t('settings.channels.openId')" @change="persist">
          <button class="btn" type="button" :disabled="!secretsReady || feishuDetecting" @click="runFeishuDetect">
            {{ feishuDetecting ? t("settings.channels.detecting") : t("settings.channels.autoDetect") }}
          </button>
          <button v-if="feishuDetecting" class="btn" type="button" @click="cancelDetect">
            {{ t("settings.channels.detectCancel") }}
          </button>
        </ImFieldRow>
        <SRow v-if="feishuDetectCode">
          <template #desc>
            <i18n-t keypath="settings.channels.feishuDetectHint" tag="span" class="sx-sub-ok">
              <template #code
                ><b>{{ feishuDetectCode }}</b></template
              >
            </i18n-t>
          </template>
        </SRow>
        <SRow :title="t('settings.channels.testConnection')">
          <template v-if="feishuMessage" #desc>
            <span :class="feishuError ? 'sx-sub-err' : 'sx-sub-ok'">{{ feishuMessage }}</span>
          </template>
          <button class="btn" type="button" :disabled="!secretsReady || feishuTesting" @click="runFeishuTest">
            {{ feishuTesting ? t("settings.channels.testing") : t("settings.channels.testConnection") }}
          </button>
        </SRow>
      </SGroup>
      <SGroup :title="t('settings.ui.im.options')">
        <ImFieldRow
          v-model="config.channels.feishu.baseUrl"
          :label="t('settings.channels.feishuBaseUrl')"
          :placeholder="t('settings.channels.feishuBaseUrlPlaceholder')"
          :tip="t('settings.channels.feishuBaseUrlHint')"
          @change="persist"
        />
      </SGroup>
    </template>

    <!-- Slack -->
    <template v-else-if="id === 'slack'">
      <SGroup :title="t('settings.ui.im.credentials')">
        <ImFieldRow
          v-model="config.channels.slack.botToken"
          :label="t('settings.channels.slackBotToken')"
          type="password"
          :placeholder="secretsPresent.slackBotToken ? SECRET_PLACEHOLDER : 'xoxb-…'"
          @change="persist"
        >
          <button v-if="secretsReady && secretsPresent.slackBotToken" class="btn" type="button" @click="clearSecret('slackBot')">
            {{ t("settings.channels.clearSecret") }}
          </button>
        </ImFieldRow>
        <ImFieldRow
          v-model="config.channels.slack.appToken"
          :label="t('settings.channels.slackAppToken')"
          type="password"
          :placeholder="secretsPresent.slackAppToken ? SECRET_PLACEHOLDER : 'xapp-…'"
          @change="persist"
        >
          <button v-if="secretsReady && secretsPresent.slackAppToken" class="btn" type="button" @click="clearSecret('slackApp')">
            {{ t("settings.channels.clearSecret") }}
          </button>
        </ImFieldRow>
        <ImFieldRow v-model="config.channels.slack.userId" :label="t('settings.channels.slackUserId')" @change="persist">
          <button class="btn" type="button" :disabled="!secretsReady || slackDetecting" @click="runSlackDetect">
            {{ slackDetecting ? t("settings.channels.detecting") : t("settings.channels.autoDetect") }}
          </button>
          <button v-if="slackDetecting" class="btn" type="button" @click="cancelDetect">
            {{ t("settings.channels.detectCancel") }}
          </button>
        </ImFieldRow>
        <SRow v-if="slackDetectCode">
          <template #desc>
            <i18n-t keypath="settings.channels.slackDetectHint" tag="span" class="sx-sub-ok">
              <template #code
                ><b>{{ slackDetectCode }}</b></template
              >
            </i18n-t>
          </template>
        </SRow>
        <SRow :title="t('settings.channels.testConnection')">
          <template v-if="slackMessage" #desc>
            <span :class="slackError ? 'sx-sub-err' : 'sx-sub-ok'">{{ slackMessage }}</span>
          </template>
          <button class="btn" type="button" :disabled="!secretsReady || slackTesting" @click="runSlackTest">
            {{ slackTesting ? t("settings.channels.testing") : t("settings.channels.testConnection") }}
          </button>
        </SRow>
      </SGroup>
    </template>
  </template>

  <AgentTasksLinkGroup />
</template>
