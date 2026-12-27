package com.naituw.humaninloop.android.ui.common

import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.*
import androidx.compose.ui.graphics.vector.ImageVector
import com.naituw.humaninloop.protocol.DeviceIcon

fun deviceIconVector(icon: String?): ImageVector = deviceIconVector(DeviceIcon.normalize(icon) ?: DeviceIcon.MACBOOK)

fun deviceIconVector(icon: DeviceIcon): ImageVector = when (icon) {
    DeviceIcon.MACBOOK -> Icons.Rounded.LaptopMac
    DeviceIcon.MAC_MINI -> Icons.Rounded.Router
    DeviceIcon.MAC_STUDIO -> Icons.Rounded.Dns
    DeviceIcon.IMAC -> Icons.Rounded.DesktopMac
    DeviceIcon.MAC_PRO -> Icons.Rounded.DeveloperBoard
    DeviceIcon.PC -> Icons.Rounded.DesktopWindows
    DeviceIcon.SERVER -> Icons.Rounded.Storage
    DeviceIcon.CLOUD -> Icons.Rounded.Cloud
    DeviceIcon.IPHONE -> Icons.Rounded.PhoneIphone
    DeviceIcon.IPAD -> Icons.Rounded.TabletMac
    DeviceIcon.ANDROID_PHONE -> Icons.Rounded.PhoneAndroid
    DeviceIcon.ANDROID_TABLET -> Icons.Rounded.TabletAndroid
}
