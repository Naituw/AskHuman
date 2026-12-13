import { defineComponent, h, ref, onBeforeUnmount, onMounted, type PropType } from "vue";
import type { PopupScope } from "./usePopupCore";

type FakeEntry = { id: string; scope: PopupScope; contexts: { ctx: { updatePending: { value: boolean } } } };

export function fakePopupMember(setup: (scope: PopupScope) => void) {
  return defineComponent({
    props: {
      scope: { type: Object as PropType<PopupScope>, required: true },
      register: { type: Function as PropType<(member: FakeEntry) => () => void>, required: true },
    },
    setup({ scope, register }) {
      setup(scope);
      onBeforeUnmount(register({ id: scope.requestId, scope, contexts: { ctx: { updatePending: ref(false) } } }));
      return () => null;
    },
  });
}

export function trackFakeMember(scope: PopupScope, scopes: Map<string, PopupScope>, heldReady?: Set<string>) {
  const id = scope.requestId;
  scopes.set(id, scope);
  onMounted(() => { if (!heldReady?.has(id)) scope.ready(id); });
  onBeforeUnmount(() => scopes.delete(id));
}

function form(scope: PopupScope) {
  return h("div", [h("div", { class: "content" }, h("textarea", { "data-form-id": scope.requestId })), h("div", { class: "footer" }, "Send")]);
}

export function fakePopupRegions(render = form) {
  return defineComponent({
    props: {
      members: { type: Array as PropType<readonly FakeEntry[]>, required: true },
      representativeId: { type: String, required: true },
    },
    setup(props) {
      return () => render(props.members.find(member => member.id === props.representativeId)!.scope);
    },
  });
}
