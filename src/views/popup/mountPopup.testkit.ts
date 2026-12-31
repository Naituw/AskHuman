import { VueWrapper } from "@vue/test-utils";
import { createApp, transformVNodeArgs, type Component } from "vue";
import { createI18n } from "vue-i18n";
import en from "../../i18n/en";

export function mountPopup(view: Component) {
  // These full views need no VTU stubs: real Vue <Transition>/<TransitionGroup> run directly
  // and `config.global.stubs` is not consulted. Clear any previous mount's global transformer
  // so rendering each child doesn't scan the parent's setup bindings for stub names.
  transformVNodeArgs();
  const app = createApp(view).use(createI18n({ legacy: false, locale: "en", messages: { en } }));
  const host = document.body.appendChild(document.createElement("div"));
  app.onUnmount(() => host.remove());

  const errors: unknown[] = [];
  app.config.errorHandler = error => { errors.push(error); };
  const vm = app.mount(host);
  app.config.errorHandler = undefined;
  if (errors.length) {
    app.unmount();
    throw errors[0];
  }
  return new VueWrapper(app, vm);
}
