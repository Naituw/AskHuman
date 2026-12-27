package com.naituw.humaninloop.android

import android.Manifest
import android.app.NotificationManager
import android.os.Build
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.compose.ui.test.onAllNodesWithText
import androidx.compose.ui.test.onFirst
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollTo
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import androidx.test.rule.GrantPermissionRule
import androidx.test.uiautomator.UiDevice
import com.naituw.humaninloop.android.push.AndroidNotificationPresenter
import com.naituw.humaninloop.android.push.NotificationOutcome
import com.naituw.humaninloop.engine.EngineEvent
import com.naituw.humaninloop.protocol.PushDeliver
import com.naituw.humaninloop.protocol.PushPlain
import com.naituw.humaninloop.store.DeliveryMode
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith

/**
 * End-to-end on-device UI, navigation, notification, and flavor-compliance tests
 * running inside the real Android emulator OS.
 */
@RunWith(AndroidJUnit4::class)
class AppFlowsE2EInstrumentedTest {
    @get:Rule(order = 0)
    val permissionRule: GrantPermissionRule = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
        GrantPermissionRule.grant(Manifest.permission.POST_NOTIFICATIONS)
    } else {
        GrantPermissionRule.grant()
    }

    @get:Rule(order = 1)
    val composeRule = createAndroidComposeRule<MainActivity>()

    @Before
    fun setUp() {
        val context = InstrumentationRegistry.getInstrumentation().targetContext
        val controller = AppController.get(context)
        controller.setDemoMode(false)
        controller.notificationPresenter.cancelAll()
        runBlocking { controller.backend.forgetAll() }
    }

    @After
    fun tearDown() {
        val context = InstrumentationRegistry.getInstrumentation().targetContext
        val controller = AppController.get(context)
        if (controller.capabilities.supportsPersistentMqtt) {
            controller.capabilities.stopPersistentMqtt(context)
        }
        controller.notificationPresenter.cancelAll()
        controller.setDemoMode(false)
    }

    @Test
    fun demoModeFullNavigationMultiQuestionAnswerAndBackHandler() {
        val uiDevice = UiDevice.getInstance(InstrumentationRegistry.getInstrumentation())

        // 1. Enter Demo Mode from empty Inbox onboarding.
        composeRule.onNodeWithText("Preview with sample data").assertIsDisplayed().performClick()
        composeRule.waitUntil(timeoutMillis = 10_000L) {
            composeRule.onAllNodesWithText("Reduce startup time").fetchSemanticsNodes().isNotEmpty()
        }

        // 2. Open multi-question request detail and verify BackHandler returns to Inbox without exiting app.
        composeRule.onNodeWithText("Reduce startup time").performClick()
        composeRule.waitUntil(timeoutMillis = 10_000L) {
            composeRule.onAllNodesWithText("Next question").fetchSemanticsNodes().isNotEmpty()
        }
        uiDevice.pressBack()
        composeRule.waitUntil(timeoutMillis = 5_000L) {
            composeRule.onAllNodesWithText("Verify offline cache").fetchSemanticsNodes().isNotEmpty()
        }

        // 3. Re-open multi-question request, select options for both questions, and submit.
        composeRule.onNodeWithText("Reduce startup time").performClick()
        composeRule.waitUntil(timeoutMillis = 10_000L) {
            composeRule.onAllNodesWithText("Canary").fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onNodeWithText("Canary").performScrollTo().performClick()
        composeRule.onNodeWithText("Phone").performScrollTo().performClick()
        composeRule.waitUntil(timeoutMillis = 5_000L) {
            composeRule.onAllNodesWithText("Send").fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onNodeWithText("Send").performClick()

        // 4. Verify auto-advance moves off "Reduce startup time", then Back returns to Inbox where it is gone.
        composeRule.waitUntil(timeoutMillis = 10_000L) {
            composeRule.onAllNodesWithText("Reduce startup time").fetchSemanticsNodes().isEmpty()
        }
        uiDevice.pressBack()
        composeRule.waitUntil(timeoutMillis = 5_000L) {
            composeRule.onAllNodesWithText("Verify offline cache").fetchSemanticsNodes().isNotEmpty()
        }
        assertTrue(
            "Answered request must be removed from Inbox",
            composeRule.onAllNodesWithText("Reduce startup time").fetchSemanticsNodes().isEmpty(),
        )
        composeRule.onNodeWithText("Agents").performClick()
        composeRule.waitUntil(timeoutMillis = 5_000L) {
            composeRule.onAllNodesWithText("Working", substring = true).fetchSemanticsNodes().isNotEmpty() &&
                composeRule.onAllNodesWithText("Idle", substring = true).fetchSemanticsNodes().isNotEmpty()
        }

        // Pressing Back from a non-Inbox tab returns to Inbox.
        uiDevice.pressBack()
        composeRule.waitUntil(timeoutMillis = 5_000L) {
            composeRule.onAllNodesWithText("Verify offline cache").fetchSemanticsNodes().isNotEmpty()
        }

        composeRule.onNodeWithText("Todos").performClick()
        composeRule.onNodeWithText("SampleApp").assertIsDisplayed()

        composeRule.onNodeWithText("History").performClick()
        composeRule.onAllNodesWithText("Reduce startup time").onFirst().assertIsDisplayed()

        composeRule.onNodeWithText("Macs").performClick()
        composeRule.onNodeWithText("Design Studio").assertIsDisplayed()
    }

    @Test
    fun notificationPostAndInstantWithdrawalWorkOnRealNotificationManager() {
        val context = InstrumentationRegistry.getInstrumentation().targetContext
        val manager = context.getSystemService(NotificationManager::class.java)!!
        val presenter = AndroidNotificationPresenter(context)
        val macId = "mac-notif-e2e"
        val rid = "req-notif-e2e-1"
        val expectedId = AndroidNotificationPresenter.notificationId(macId, rid)

        val payload = PushPlain(
            k = "ask",
            mac = "E2E Studio",
            agent = "Codex",
            project = "SampleApp",
            text = "Ship Android emulator verification?",
            ts = System.currentTimeMillis() / 1000L,
            eid = "eid-notif-e2e-1",
            rid = rid,
            session = "Verify notifications",
        )
        val deliver = PushDeliver(
            eventId = "eid-notif-e2e-1",
            kind = "ask",
            collapseId = "ask-$rid",
            payload = payload,
        )

        val posted = presenter.onNotificationEvent(EngineEvent.NotificationReceived(macId, deliver))
        assertEquals(NotificationOutcome.POSTED, posted)
        composeRule.waitUntil(timeoutMillis = 5_000L) {
            manager.activeNotifications.any { it.id == expectedId }
        }
        assertTrue(
            "Posted notification must appear in system NotificationManager",
            manager.activeNotifications.any { it.id == expectedId },
        )

        val cancelled = presenter.onNotificationEvent(EngineEvent.NotificationCancelled(macId, rid))
        assertEquals(NotificationOutcome.CANCELLED, cancelled)
        composeRule.waitUntil(timeoutMillis = 5_000L) {
            manager.activeNotifications.none { it.id == expectedId }
        }
        assertFalse(
            "Withdrawn notification must be removed immediately",
            manager.activeNotifications.any { it.id == expectedId },
        )
    }

    @Test
    fun flavorSpecificBackgroundDeliveryAndPersistentMqttService() {
        val context = InstrumentationRegistry.getInstrumentation().targetContext
        val controller = AppController.get(context)
        val manager = context.getSystemService(NotificationManager::class.java)!!

        // Navigate to Macs tab in real mode.
        composeRule.onNodeWithText("Macs").performClick()
        composeRule.waitUntil(timeoutMillis = 5_000L) {
            composeRule.onAllNodesWithText("Push and background delivery").fetchSemanticsNodes().isNotEmpty()
        }

        if (BuildConfig.SUPPORTS_PERSISTENT_MQTT) {
            assertTrue(controller.capabilities.supportsPersistentMqtt)
            composeRule.onNodeWithText("Background Direct MQTT").assertIsDisplayed()

            // Start real specialUse ForegroundService on Android 15 and verify its ongoing notification.
            controller.updatePreferences { it.copy(deliveryMode = DeliveryMode.BG_MQTT) }
            controller.capabilities.startPersistentMqtt(context)
            composeRule.waitUntil(timeoutMillis = 10_000L) {
                manager.activeNotifications.any {
                    it.notification.extras.getString("android.title")?.startsWith("AskHuman") == true
                }
            }

            // Stop service cleanly and verify ongoing notification disappears.
            controller.updatePreferences { it.copy(deliveryMode = DeliveryMode.FOREGROUND_ONLY) }
            controller.capabilities.stopPersistentMqtt(context)
            composeRule.waitUntil(timeoutMillis = 10_000L) {
                manager.activeNotifications.none {
                    it.notification.extras.getString("android.title")?.startsWith("AskHuman") == true
                }
            }
        } else {
            // Play flavor must hide persistent MQTT options and remain crash-free without GMS.
            assertFalse(controller.capabilities.supportsPersistentMqtt)
            assertTrue(composeRule.onAllNodesWithText("Background Direct MQTT").fetchSemanticsNodes().isEmpty())
            composeRule.onNodeWithText("Google FCM").assertIsDisplayed()
        }
    }
}
