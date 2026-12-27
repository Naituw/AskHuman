/** Canonical hardware device icon identifiers synced across desktop, mobile and the daemon. */
export const DEVICE_ICONS = [
  "macbook",
  "mac-mini",
  "mac-studio",
  "imac",
  "mac-pro",
  "pc",
  "server",
  "cloud",
  "iphone",
  "ipad",
  "android-phone",
  "android-tablet",
] as const;

export type DeviceIconId = (typeof DEVICE_ICONS)[number];

export const DEFAULT_COMPUTER_ICON: DeviceIconId = "pc";

const DEVICE_ICON_SET: ReadonlySet<string> = new Set(DEVICE_ICONS);

export function isDeviceIcon(value: string): value is DeviceIconId {
  return DEVICE_ICON_SET.has(value);
}

/** Normalize an untrusted/wire icon value to a known canonical icon ID, or `null` when unknown/empty. */
export function normalizeDeviceIcon(value?: string | null): DeviceIconId | null {
  if (!value) return null;
  const trimmed = value.trim().toLowerCase();
  return isDeviceIcon(trimmed) ? trimmed : null;
}

/** Resolve the displayed icon: local override > peer/detected icon > fallback. */
export function effectiveDeviceIcon(
  override?: string | null,
  reported?: string | null,
  fallback: DeviceIconId = DEFAULT_COMPUTER_ICON,
): DeviceIconId {
  return normalizeDeviceIcon(override) ?? normalizeDeviceIcon(reported) ?? fallback;
}
