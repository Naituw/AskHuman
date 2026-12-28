package com.naituw.humaninloop.android

import android.Manifest
import android.app.NotificationManager
import android.content.res.Configuration
import android.os.Build
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.click
import androidx.compose.ui.test.doubleClick
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.compose.ui.test.onAllNodesWithContentDescription
import androidx.compose.ui.test.onAllNodesWithTag
import androidx.compose.ui.test.onAllNodesWithText
import androidx.compose.ui.test.onFirst
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollTo
import androidx.compose.ui.test.performTextInput
import androidx.compose.ui.test.performTouchInput
import androidx.compose.ui.test.swipeDown
import androidx.compose.ui.test.swipeLeft
import androidx.compose.ui.test.swipeRight
import androidx.compose.ui.test.swipeUp
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import androidx.test.rule.GrantPermissionRule
import androidx.test.uiautomator.By
import androidx.test.uiautomator.UiDevice
import androidx.test.uiautomator.Until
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
import java.util.Locale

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
        composeRule.waitUntil(timeoutMillis = 10_000L) {
            composeRule.onAllNodesWithText("Preview with sample data").fetchSemanticsNodes().isNotEmpty()
        }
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
        assertTrue(
            "Collapsed session history must not render an inline Earlier exchanges button",
            composeRule.onAllNodesWithText("Earlier exchanges").fetchSemanticsNodes().isEmpty(),
        )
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

        composeRule.onNodeWithText("Computers").performClick()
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

        // Navigate to the Computers tab in real mode.
        composeRule.waitUntil(timeoutMillis = 10_000L) {
            composeRule.onAllNodesWithText("Computers").fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onNodeWithText("Computers").performClick()
        composeRule.waitUntil(timeoutMillis = 5_000L) {
            composeRule.onAllNodesWithText("Push and background delivery").fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onNodeWithText("Push and background delivery").performClick()
        composeRule.waitUntil(timeoutMillis = 5_000L) {
            composeRule.onAllNodesWithText("Delivery method").fetchSemanticsNodes().isNotEmpty()
        }

        if (BuildConfig.SUPPORTS_PERSISTENT_MQTT) {
            assertTrue(controller.capabilities.supportsPersistentMqtt)
            composeRule.onNodeWithText("Background MQTT").assertIsDisplayed()

            // When no computers are paired, starting the foreground service must self-stop instead of lingering.
            controller.updatePreferences { it.copy(deliveryMode = DeliveryMode.BG_MQTT) }
            controller.capabilities.startPersistentMqtt(context)
            composeRule.waitUntil(timeoutMillis = 10_000L) {
                manager.activeNotifications.none {
                    it.notification.extras.getString("android.title")?.startsWith("AskHuman") == true
                }
            }
            controller.updatePreferences { it.copy(deliveryMode = DeliveryMode.FOREGROUND_ONLY) }
        } else {
            // Play flavor must hide persistent MQTT options and remain crash-free without GMS.
            assertFalse(controller.capabilities.supportsPersistentMqtt)
            assertTrue(composeRule.onAllNodesWithText("Background MQTT").fetchSemanticsNodes().isEmpty())
            composeRule.onNodeWithText("Google FCM").assertIsDisplayed()
        }
    }

    @Test
    fun demoModeConfirmationSafeDismissTodosReminderAndHistoryFormerTitleSearch() {
        val uiDevice = UiDevice.getInstance(InstrumentationRegistry.getInstrumentation())

        // 1. Enter Demo Mode.
        composeRule.waitUntil(timeoutMillis = 10_000L) {
            composeRule.onAllNodesWithText("Preview with sample data").fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onNodeWithText("Preview with sample data").assertIsDisplayed().performClick()
        composeRule.waitUntil(timeoutMillis = 10_000L) {
            composeRule.onAllNodesWithText("Allow the integration tests to run?", substring = true)
                .fetchSemanticsNodes().isNotEmpty()
        }

        // 2. Open Confirmation request and verify pinned Confirm/Dismiss action bar requires explicit dialog.
        composeRule.onNodeWithText("Allow the integration tests to run?", substring = true).performClick()
        composeRule.waitUntil(timeoutMillis = 10_000L) {
            composeRule.onAllNodesWithText("Allow once", substring = true).fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onNodeWithText("Confirm").assertIsDisplayed()
        composeRule.onNodeWithText("Dismiss").assertIsDisplayed().performClick()
        composeRule.waitUntil(timeoutMillis = 5_000L) {
            composeRule.onAllNodesWithText("Dismiss confirmation?").fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onNodeWithText("This will send \"Deny\" to the agent.").assertIsDisplayed()
        composeRule.onNodeWithText("Keep request").performClick()
        composeRule.waitUntil(timeoutMillis = 5_000L) {
            composeRule.onAllNodesWithText("Dismiss confirmation?").fetchSemanticsNodes().isEmpty()
        }
        uiDevice.pressBack()

        // 3. Open Todos tab -> SampleApp -> verify compact bottom bar hides on pushed sub-screens -> toggle Reminder-only switch.
        composeRule.onNodeWithText("Todos").performClick()
        composeRule.waitUntil(timeoutMillis = 5_000L) {
            composeRule.onAllNodesWithText("SampleApp").fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onNodeWithText("SampleApp").performClick()
        composeRule.waitUntil(timeoutMillis = 5_000L) {
            composeRule.onAllNodesWithText("Repeat the launch benchmark on a tablet").fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.waitUntil(timeoutMillis = 5_000L) {
            composeRule.onAllNodesWithText("History").fetchSemanticsNodes().isEmpty()
        }
        composeRule.onNodeWithText("Repeat the launch benchmark on a tablet").performClick()
        composeRule.waitUntil(timeoutMillis = 5_000L) {
            composeRule.onAllNodesWithText("Reminder only (do not auto-run)").fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onNodeWithText("Reminder only (do not auto-run)").performClick()
        uiDevice.pressBack()
        uiDevice.pressBack()
        composeRule.waitUntil(timeoutMillis = 5_000L) {
            composeRule.onAllNodesWithText("History").fetchSemanticsNodes().isNotEmpty()
        }

        // 4. Open History tab and search by former session title ("Benchmark launch").
        composeRule.onNodeWithText("History").performClick()
        composeRule.waitUntil(timeoutMillis = 5_000L) {
            composeRule.onAllNodesWithText("Messages, titles or former titles").fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onNodeWithText("Messages, titles or former titles").performTextInput("Benchmark launch")
        composeRule.waitUntil(timeoutMillis = 5_000L) {
            composeRule.onAllNodesWithText("Former title: Benchmark launch").fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onNodeWithText("Former title: Benchmark launch").assertIsDisplayed()
    }

    @Test
    fun mediaGallerySwipeZoomDismissPdfAndHistoryGallery() {
        val uiDevice = UiDevice.getInstance(InstrumentationRegistry.getInstrumentation())

        // 1. Enter Demo Mode and open request containing 3 raster PNGs + PDF.
        composeRule.waitUntil(timeoutMillis = 10_000L) {
            composeRule.onAllNodesWithText("Preview with sample data").fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onNodeWithText("Preview with sample data").performClick()
        composeRule.waitUntil(timeoutMillis = 10_000L) {
            composeRule.onAllNodesWithText("Reduce startup time").fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onNodeWithText("Reduce startup time").performClick()

        // 2. Verify thumbnail grid is shown and open the first image.
        composeRule.waitUntil(timeoutMillis = 10_000L) {
            composeRule.onAllNodesWithTag("asset_thumb_shot-launch").fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onNodeWithTag("asset_thumb_shot-launch").performScrollTo().performClick()
        composeRule.waitUntil(timeoutMillis = 10_000L) {
            composeRule.onAllNodesWithTag("image_gallery_pager").fetchSemanticsNodes().isNotEmpty() &&
                composeRule.onAllNodesWithText("1 / 3").fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onNodeWithTag("gallery_original_button").assertIsDisplayed()

        // 3. Swipe left twice (1/3 -> 2/3 -> 3/3) and swipe right once (3/3 -> 2/3).
        composeRule.onNodeWithTag("image_gallery_pager").performTouchInput { swipeLeft() }
        composeRule.waitUntil(timeoutMillis = 5_000L) {
            composeRule.onAllNodesWithText("2 / 3").fetchSemanticsNodes().isNotEmpty() &&
                composeRule.onAllNodesWithText("flamegraph.png").fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onNodeWithTag("image_gallery_pager").performTouchInput { swipeLeft() }
        composeRule.waitUntil(timeoutMillis = 5_000L) {
            composeRule.onAllNodesWithText("3 / 3").fetchSemanticsNodes().isNotEmpty() &&
                composeRule.onAllNodesWithText("memory-trace.png").fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onNodeWithTag("image_gallery_pager").performTouchInput { swipeRight() }
        composeRule.waitUntil(timeoutMillis = 5_000L) {
            composeRule.onAllNodesWithText("2 / 3").fetchSemanticsNodes().isNotEmpty()
        }

        // 4. Double-tap to zoom in (blocking a centered horizontal swipe), double-tap to reset, then swipe down to dismiss.
        composeRule.onNodeWithTag("image_gallery_pager").performTouchInput { doubleClick() }
        composeRule.waitForIdle()
        composeRule.onNodeWithTag("image_gallery_pager").performTouchInput {
            swipeLeft(startX = centerX + 120f, endX = centerX - 120f, durationMillis = 160)
        }
        composeRule.waitForIdle()
        composeRule.onNodeWithText("2 / 3").assertIsDisplayed()
        composeRule.onNodeWithTag("image_gallery_pager").performTouchInput { doubleClick() }
        composeRule.waitForIdle()
        composeRule.onNodeWithTag("image_gallery_pager").performTouchInput {
            swipeDown(startY = height * 0.25f, endY = height * 0.85f, durationMillis = 250)
        }
        composeRule.waitUntil(timeoutMillis = 5_000L) {
            composeRule.onAllNodesWithTag("image_gallery_pager").fetchSemanticsNodes().isEmpty()
        }

        // 5. Open multi-page PDF attachment, verify page 1 bitmap, double-tap zoom + reset, and multi-page scroll.
        composeRule.onNodeWithText("summary.pdf").performScrollTo().performClick()
        composeRule.waitUntil(timeoutMillis = 10_000L) {
            composeRule.onAllNodesWithTag("pdf_page_image_0").fetchSemanticsNodes().isNotEmpty() &&
                composeRule.onAllNodesWithText("Page 1 of 3").fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onNodeWithTag("pdf_page_image_0").assertIsDisplayed()
        composeRule.onNodeWithTag("pdf_page_image_0").performTouchInput { doubleClick() }
        composeRule.waitUntil(timeoutMillis = 5_000L) {
            composeRule.onAllNodesWithText("Reset zoom").fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onNodeWithText("Reset zoom").performClick()
        composeRule.waitUntil(timeoutMillis = 5_000L) {
            composeRule.onAllNodesWithText("Reset zoom").fetchSemanticsNodes().isEmpty()
        }
        composeRule.onNodeWithTag("pdf_page_image_0").performTouchInput { swipeUp() }
        composeRule.waitUntil(timeoutMillis = 5_000L) {
            composeRule.onAllNodesWithText("Page 2 of 3").fetchSemanticsNodes().isNotEmpty() ||
                composeRule.onAllNodesWithText("Page 3 of 3").fetchSemanticsNodes().isNotEmpty()
        }
        uiDevice.pressBack()
        composeRule.waitUntil(timeoutMillis = 5_000L) {
            composeRule.onAllNodesWithTag("pdf_page_image_0").fetchSemanticsNodes().isEmpty()
        }
        uiDevice.pressBack()

        // 6. Verify History detail fetches direct exchange (hist:baseline:0/1), avoids duplicates, hides bottom bar, and swipes images.
        composeRule.waitUntil(timeoutMillis = 5_000L) {
            composeRule.onAllNodesWithText("History").fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onNodeWithText("History").performClick()
        composeRule.waitUntil(timeoutMillis = 5_000L) {
            composeRule.onAllNodesWithText("Reduce startup time").fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onAllNodesWithText("Reduce startup time").onFirst().performClick()
        composeRule.waitUntil(timeoutMillis = 10_000L) {
            composeRule.onAllNodesWithTag("asset_thumb_hist:baseline:0").fetchSemanticsNodes().isNotEmpty() &&
                composeRule.onAllNodesWithText("Todos").fetchSemanticsNodes().isEmpty()
        }
        assertTrue(
            "History detail must replace live shot-launch with exchange picture hist:baseline:0 without duplicating",
            composeRule.onAllNodesWithTag("asset_thumb_shot-launch").fetchSemanticsNodes().isEmpty(),
        )
        composeRule.onNodeWithTag("asset_thumb_hist:baseline:0").performScrollTo().performClick()
        composeRule.waitUntil(timeoutMillis = 5_000L) {
            composeRule.onAllNodesWithText("1 / 2").fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onNodeWithTag("image_gallery_pager").performTouchInput { swipeLeft() }
        composeRule.waitUntil(timeoutMillis = 5_000L) {
            composeRule.onAllNodesWithText("2 / 2").fetchSemanticsNodes().isNotEmpty()
        }
        uiDevice.pressBack()
    }

    @Test
    fun peerSwitchImageAnnotationAndLiveWatchDedupeWorkEndToEnd() {
        val uiDevice = UiDevice.getInstance(InstrumentationRegistry.getInstrumentation())

        // 1. Enter Demo Mode and open first request.
        composeRule.waitUntil(timeoutMillis = 10_000L) {
            composeRule.onAllNodesWithText("Preview with sample data").fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onNodeWithText("Preview with sample data").performClick()
        composeRule.waitUntil(timeoutMillis = 10_000L) {
            composeRule.onAllNodesWithText("Reduce startup time").fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onNodeWithText("Reduce startup time").performClick()
        composeRule.waitUntil(timeoutMillis = 10_000L) {
            composeRule.onAllNodesWithTag("asset_thumb_shot-launch").fetchSemanticsNodes().isNotEmpty()
        }

        // 2. Open results.md attachment, wait for inline image to expand inside WebView, and tap it (image=true -> gallery).
        composeRule.onNodeWithText("results.md").performScrollTo().performClick()
        composeRule.waitUntil(timeoutMillis = 10_000L) {
            composeRule.onAllNodesWithText("Rendered").fetchSemanticsNodes().isNotEmpty()
        }
        val webView = uiDevice.wait(Until.findObject(By.clazz("android.webkit.WebView")), 10_000L)
        assertTrue("Markdown attachment must mount a WebView", webView != null)
        // Wait for documentThumbnail(image=true) to load cold-launch.png and expand the WebView height past 160 dp.
        val minExpandedHeightPx = (160f * InstrumentationRegistry.getInstrumentation().targetContext.resources.displayMetrics.density).toInt()
        composeRule.waitUntil(timeoutMillis = 10_000L) {
            val view = uiDevice.findObject(By.clazz("android.webkit.WebView"))
            view != null && view.visibleBounds.height() > minExpandedHeightPx
        }
        val bounds = uiDevice.findObject(By.clazz("android.webkit.WebView"))!!.visibleBounds
        uiDevice.click(bounds.left + bounds.width() / 4, bounds.top + (bounds.height() * 0.55f).toInt())
        composeRule.waitUntil(timeoutMillis = 10_000L) {
            composeRule.onAllNodesWithTag("image_gallery_pager").fetchSemanticsNodes().isNotEmpty() &&
                composeRule.onAllNodesWithText("cold-launch.png").fetchSemanticsNodes().isNotEmpty()
        }
        uiDevice.pressBack()
        composeRule.waitUntil(timeoutMillis = 5_000L) {
            composeRule.onAllNodesWithTag("image_gallery_pager").fetchSemanticsNodes().isEmpty()
        }
        uiDevice.pressBack()
        composeRule.waitUntil(timeoutMillis = 5_000L) {
            composeRule.onAllNodesWithTag("asset_thumb_shot-launch").fetchSemanticsNodes().isNotEmpty()
        }

        // 3. Open image gallery, place a Pin annotation, save note, and verify annotation persists cleanly.
        composeRule.onNodeWithTag("asset_thumb_shot-launch").performScrollTo().performClick()
        composeRule.waitUntil(timeoutMillis = 10_000L) {
            composeRule.onAllNodesWithText("Pin").fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onNodeWithText("Pin").performClick()
        composeRule.onNodeWithTag("image_gallery_pager").performTouchInput { click(center) }
        composeRule.waitUntil(timeoutMillis = 5_000L) {
            composeRule.onAllNodesWithText("Save").fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onNodeWithText("Note (optional)").performTextInput("Check startup spike")
        composeRule.onNodeWithText("Save").performClick()
        composeRule.waitUntil(timeoutMillis = 5_000L) {
            composeRule.onAllNodesWithText("#1").fetchSemanticsNodes().isNotEmpty()
        }
        uiDevice.pressBack()
        composeRule.waitUntil(timeoutMillis = 5_000L) {
            composeRule.onAllNodesWithContentDescription("Annotations (1)").fetchSemanticsNodes().isNotEmpty()
        }

        // 4. Switch to Next request via top bar chevron and switch back without draft bleed.
        composeRule.onNodeWithContentDescription("Next request").performClick()
        composeRule.waitUntil(timeoutMillis = 10_000L) {
            composeRule.onAllNodesWithText("Allow the integration tests to run?", substring = true)
                .fetchSemanticsNodes().isNotEmpty()
        }
        assertTrue(
            "Annotations from previous request must not bleed into next peer request",
            composeRule.onAllNodesWithContentDescription("Annotations (1)").fetchSemanticsNodes().isEmpty(),
        )
        composeRule.onNodeWithContentDescription("Previous request").performClick()
        composeRule.waitUntil(timeoutMillis = 10_000L) {
            composeRule.onAllNodesWithTag("asset_thumb_shot-launch").fetchSemanticsNodes().isNotEmpty() &&
                composeRule.onAllNodesWithContentDescription("Annotations (1)").fetchSemanticsNodes().isNotEmpty()
        }
        uiDevice.pressBack()

        // 4. Open Agents tab -> "Verify offline cache" and verify Live Watch deduplicates "Running unit tests".
        composeRule.waitUntil(timeoutMillis = 5_000L) {
            composeRule.onAllNodesWithText("Agents").fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onNodeWithText("Agents").performClick()
        composeRule.waitUntil(timeoutMillis = 5_000L) {
            composeRule.onAllNodesWithText("Verify offline cache").fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onNodeWithText("Verify offline cache").performClick()
        composeRule.waitUntil(timeoutMillis = 10_000L) {
            composeRule.onAllNodesWithText("Live Watch").fetchSemanticsNodes().isNotEmpty() &&
                composeRule.onAllNodesWithText("Running unit tests").fetchSemanticsNodes().isNotEmpty()
        }
        assertEquals(
            "Live Watch must not duplicate identical tool text and currentTool pill",
            1,
            composeRule.onAllNodesWithText("Running unit tests").fetchSemanticsNodes().size,
        )
        uiDevice.pressBack()
    }

    @Test
    fun noteAndAwayReportFlowAndSessionHistoryReceiptDedup() {
        val uiDevice = UiDevice.getInstance(InstrumentationRegistry.getInstrumentation())

        // 1. Enter Demo Mode and verify Inbox displays both Note and Away report tags on the grouped session.
        composeRule.waitUntil(timeoutMillis = 10_000L) {
            composeRule.onAllNodesWithText("Preview with sample data").fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onNodeWithText("Preview with sample data").performClick()
        composeRule.waitUntil(timeoutMillis = 10_000L) {
            composeRule.onAllNodesWithText("Verify offline cache").fetchSemanticsNodes().isNotEmpty() &&
                composeRule.onAllNodesWithText("Away report").fetchSemanticsNodes().isNotEmpty() &&
                composeRule.onAllNodesWithText("Note").fetchSemanticsNodes().isNotEmpty()
        }

        // 2. Open the regular note, verify badge + sibling away report, then switch to the away report.
        composeRule.onNodeWithText("Verify offline cache").performClick()
        composeRule.waitUntil(timeoutMillis = 10_000L) {
            composeRule.onAllNodesWithText("Note").fetchSemanticsNodes().isNotEmpty() &&
                composeRule.onAllNodesWithText("Received").fetchSemanticsNodes().isNotEmpty() &&
                composeRule.onAllNodesWithText("All received").fetchSemanticsNodes().isNotEmpty() &&
                composeRule.onAllNodesWithText("Finished the overnight offline smoke test", substring = true)
                    .fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onNodeWithText("Finished the overnight offline smoke test", substring = true)
            .performScrollTo()
            .performClick()
        composeRule.waitUntil(timeoutMillis = 10_000L) {
            composeRule.onAllNodesWithText("Away report").fetchSemanticsNodes().isNotEmpty()
        }

        // 3. Acknowledge the away report; verify auto-advance / return and inspect History detail.
        composeRule.onNodeWithText("Received").performClick()
        composeRule.waitUntil(timeoutMillis = 10_000L) {
            composeRule.onAllNodesWithText("Away report").fetchSemanticsNodes().isEmpty()
        }
        // Navigate back to Inbox if auto-advanced into another request.
        repeat(2) {
            if (composeRule.onAllNodesWithText("History").fetchSemanticsNodes().isEmpty()) {
                uiDevice.pressBack()
                composeRule.waitForIdle()
            }
        }
        composeRule.waitUntil(timeoutMillis = 5_000L) {
            composeRule.onAllNodesWithText("History").fetchSemanticsNodes().isNotEmpty()
        }

        // 4. Open remaining note and pull Session history to verify note receipt is never duplicated.
        composeRule.onNodeWithText("Verify offline cache").performClick()
        composeRule.waitUntil(timeoutMillis = 10_000L) {
            composeRule.onAllNodesWithContentDescription("More actions").fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onNodeWithContentDescription("More actions").performClick()
        composeRule.waitUntil(timeoutMillis = 5_000L) {
            composeRule.onAllNodesWithText("Session history").fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onNodeWithText("Session history").performClick()
        composeRule.waitUntil(timeoutMillis = 10_000L) {
            composeRule.onAllNodesWithText("Away report", useUnmergedTree = true).fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onNodeWithText("Away report", useUnmergedTree = true).performClick()
        composeRule.waitUntil(timeoutMillis = 5_000L) {
            composeRule.onAllNodesWithContentDescription("Collapse", useUnmergedTree = true)
                .fetchSemanticsNodes().isNotEmpty()
        }
        // One "Received" in the bottom action bar + one in NoteReceivedChip (no duplicate synthetic question receipt).
        assertEquals(
            "Expanded note exchange must not duplicate synthetic Received question alongside NoteReceivedChip",
            2,
            composeRule.onAllNodesWithText("Received", useUnmergedTree = true).fetchSemanticsNodes().size,
        )
        uiDevice.pressBack()

        // 5. Verify History row and detail show Away report badge and Received chip.
        composeRule.waitUntil(timeoutMillis = 5_000L) {
            composeRule.onAllNodesWithText("History").fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onNodeWithText("History").performClick()
        composeRule.waitUntil(timeoutMillis = 5_000L) {
            composeRule.onAllNodesWithText("Verify offline cache").fetchSemanticsNodes().isNotEmpty() &&
                composeRule.onAllNodesWithText("Away report", useUnmergedTree = true).fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onNodeWithText("Verify offline cache").performClick()
        composeRule.waitUntil(timeoutMillis = 10_000L) {
            composeRule.onAllNodesWithText("Away report", useUnmergedTree = true).fetchSemanticsNodes().isNotEmpty() &&
                composeRule.onAllNodesWithText("Received", useUnmergedTree = true).fetchSemanticsNodes().size >= 2
        }
        uiDevice.pressBack()
    }

    @Test
    fun simplifiedChineseResourcesResolveOnDevice() {
        val base = InstrumentationRegistry.getInstrumentation().targetContext
        val zhConfig = Configuration(base.resources.configuration).apply {
            setLocale(Locale.SIMPLIFIED_CHINESE)
        }
        val zhContext = base.createConfigurationContext(zhConfig)

        assertEquals("收件箱", zhContext.getString(R.string.tab_inbox))
        assertEquals("待办", zhContext.getString(R.string.tab_todos))
        assertEquals("历史", zhContext.getString(R.string.tab_history))
        assertEquals("下一个问题", zhContext.getString(R.string.action_next_question))
        assertEquals("全部已收到", zhContext.getString(R.string.action_all_received))
        assertEquals("电脑", zhContext.getString(R.string.tab_macs))
        assertEquals("添加电脑", zhContext.getString(R.string.action_pair_mac))
        assertEquals("来源电脑", zhContext.getString(R.string.session_info_mac))
        assertEquals("目标电脑", zhContext.getString(R.string.new_task_mac))
        assertEquals("本设备", zhContext.getString(R.string.macs_this_device))
        assertEquals("后台 MQTT", zhContext.getString(R.string.delivery_bg_mqtt))
        assertEquals("后台 MQTT 长连接", zhContext.getString(R.string.fgs_text_default))
        assertEquals("忽略此确认？", zhContext.getString(R.string.confirm_dismiss_title))
        assertEquals("仅作提醒（不自动执行）", zhContext.getString(R.string.todos_remind_only))
        assertEquals("曾用名：Benchmark launch", zhContext.getString(R.string.history_former_title, "Benchmark launch"))
        assertEquals("60 秒后仍未验证 FCM。当前网络可能阻止 Google 推送。", zhContext.getString(R.string.delivery_probe_timeout))
    }
}
