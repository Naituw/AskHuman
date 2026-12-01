<script setup lang="ts">
import { onBeforeUnmount } from "vue";
import { createPopupContexts, type PopupMemberEntry } from "./context";
import type { PopupScope } from "./usePopupCore";

defineOptions({ render: () => null });

const { scope, register } = defineProps<{
  scope: PopupScope;
  register: (member: PopupMemberEntry) => () => void;
}>();

const contexts = createPopupContexts(scope);
const unregister = register({ id: scope.requestId, contexts, scope });
onBeforeUnmount(unregister);
</script>
