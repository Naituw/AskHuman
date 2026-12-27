package com.naituw.humaninloop.android.ui.common

import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Computer
import androidx.compose.material.icons.rounded.DesktopMac
import androidx.compose.material.icons.rounded.LaptopMac
import com.naituw.humaninloop.protocol.DeviceIcon
import org.junit.Assert.assertEquals
import org.junit.Test

class DeviceIconVectorTest {
    @Test
    fun unknownComputersUseThePcIcon() {
        for (id in listOf(null, "", "unknown-model", "pc")) {
            assertEquals(Icons.Rounded.Computer, deviceIconVector(id))
        }
    }

    @Test
    fun reportedAndSelectedAppleIconsArePreserved() {
        assertEquals(Icons.Rounded.LaptopMac, deviceIconVector("macbook"))
        assertEquals(Icons.Rounded.DesktopMac, deviceIconVector(DeviceIcon.IMAC))
    }
}
