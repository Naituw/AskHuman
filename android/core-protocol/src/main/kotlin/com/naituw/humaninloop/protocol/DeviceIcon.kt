package com.naituw.humaninloop.protocol

enum class DeviceIcon(val id: String) {
    MACBOOK("macbook"),
    MAC_MINI("mac-mini"),
    MAC_STUDIO("mac-studio"),
    IMAC("imac"),
    MAC_PRO("mac-pro"),
    PC("pc"),
    SERVER("server"),
    CLOUD("cloud"),
    IPHONE("iphone"),
    IPAD("ipad"),
    ANDROID_PHONE("android-phone"),
    ANDROID_TABLET("android-tablet");

    companion object {
        fun normalize(raw: String?): DeviceIcon? {
            val id = raw?.trim()?.lowercase() ?: return null
            return entries.firstOrNull { it.id == id }
        }
    }
}
