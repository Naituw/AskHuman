// Whether the element with this address is the one a jump (deep link, search hit, "fix it" shortcut)
// is lighting up. The window offers the address being lit (`provideTargetHighlight`); a primitive shown
// on its own, outside the settings window (a test, a prototype), simply never lights up.
import { computed, inject, provide, type ComputedRef, type InjectionKey, type Ref } from "vue";

const TargetHighlightKey: InjectionKey<Readonly<Ref<string>>> = Symbol("settings-target-highlight");

/** Called by whatever owns the jump: `target` holds the address being lit, or "" when none is. */
export function provideTargetHighlight(target: Readonly<Ref<string>>): void {
  provide(TargetHighlightKey, target);
}

export function useTargetHighlight(id: () => string | undefined): ComputedRef<boolean> {
  const target = inject(TargetHighlightKey, null);
  return computed(() => {
    const own = id();
    return !!own && target?.value === own;
  });
}
