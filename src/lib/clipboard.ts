// Shared plain-text clipboard writer with a textarea fallback for WebViews where
// `navigator.clipboard.writeText` is unavailable or rejected outside a fresh gesture.
export async function copyToClipboard(text: string): Promise<boolean> {
  if (!text) return false;
  try {
    if (navigator.clipboard?.writeText) {
      await navigator.clipboard.writeText(text);
      return true;
    }
  } catch {
    // Fall through to execCommand fallback below.
  }
  try {
    const previous = document.activeElement as HTMLElement | null;
    const textarea = document.createElement("textarea");
    textarea.value = text;
    textarea.style.cssText = "position:fixed;left:-10000px;top:0";
    document.body.append(textarea);
    textarea.select();
    const ok = document.execCommand("copy");
    textarea.remove();
    previous?.focus?.();
    return ok;
  } catch {
    return false;
  }
}
