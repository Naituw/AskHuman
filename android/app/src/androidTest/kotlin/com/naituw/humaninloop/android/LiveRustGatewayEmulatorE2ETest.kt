package com.naituw.humaninloop.android

import android.Manifest
import android.app.NotificationManager
import android.os.Build
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.test.SemanticsMatcher
import androidx.compose.ui.test.hasText
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.compose.ui.test.onAllNodesWithText
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollTo
import androidx.compose.ui.test.performTextInput
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import androidx.test.rule.GrantPermissionRule
import androidx.test.uiautomator.UiDevice
import com.naituw.humaninloop.android.platform.BackgroundMqttHost
import com.naituw.humaninloop.engine.ConnectionState
import com.naituw.humaninloop.store.DeliveryMode
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import java.io.BufferedReader
import java.io.InputStreamReader
import java.io.OutputStreamWriter
import java.net.Socket

/**
 * Full live cross-process E2E test connecting the real Android app running on the emulator
 * over `adb reverse` to the real compiled AskHuman daemon and local-broker.
 *
 * Opt-in via instrumentation args `-e pair_code <code...> -e control_port <port>` so standalone
 * `./gradlew connectedDirectDebugAndroidTest` skips cleanly when no host gateway is attached.
 */
@RunWith(AndroidJUnit4::class)
class LiveRustGatewayEmulatorE2ETest {
    @get:Rule(order = 0)
    val permissionRule: GrantPermissionRule = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
        GrantPermissionRule.grant(Manifest.permission.POST_NOTIFICATIONS)
    } else {
        GrantPermissionRule.grant()
    }

    @get:Rule(order = 1)
    val composeRule = createAndroidComposeRule<MainActivity>()

    @After
    fun tearDown() {
        val context = InstrumentationRegistry.getInstrumentation().targetContext
        val controller = AppController.get(context)
        BackgroundMqttHost.loopbackPlaintextForTest = false
        if (controller.capabilities.supportsPersistentMqtt) {
            controller.capabilities.stopPersistentMqtt(context)
        }
        controller.notificationPresenter.cancelAll()
    }

    @Test
    fun pairAnswerForegroundAndVerifyBackgroundMqttPushAndWithdrawal() {
        val args = InstrumentationRegistry.getArguments()
        val pairCode = args.getString("pair_code").orEmpty().trim()
        val controlPort = args.getString("control_port")?.toIntOrNull() ?: 0
        assumeTrue("Skipping live Rust gateway E2E (no pair_code/control_port provided)", pairCode.isNotEmpty() && controlPort > 0)

        val context = InstrumentationRegistry.getInstrumentation().targetContext
        val controller = AppController.get(context)
        val manager = context.getSystemService(NotificationManager::class.java)!!
        val uiDevice = UiDevice.getInstance(InstrumentationRegistry.getInstrumentation())

        // Permit loopback-only plaintext MQTT for local-broker over `adb reverse`.
        BackgroundMqttHost.loopbackPlaintextForTest = true
        runBlocking {
            controller.backend.forgetAll()
        }

        // 1. Open Pairing Sheet from Inbox onboarding and submit the real Rust pairing code.
        composeRule.waitUntil(timeoutMillis = 10_000L) {
            composeRule.onAllNodesWithText("Add a device").fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onNodeWithText("Add a device").performClick()
        composeRule.waitUntil(timeoutMillis = 5_000L) {
            composeRule.onAllNodesWithText("Paste pairing code").fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onNodeWithText("Paste pairing code").performTextInput(pairCode)
        val button = SemanticsMatcher.expectValue(SemanticsProperties.Role, Role.Button)
        composeRule.onNode(hasText("Connect") and button).performClick()

        // 2. Wait for the 6-digit SAS code rendered on screen and verify and approve it on the computer.
        var sasDigits = ""
        composeRule.waitUntil(timeoutMillis = 20_000L) {
            val stateSas = controller.state.value.pairing?.sasCode.orEmpty()
            val formatted = stateSas.chunked(3).joinToString(" ")
            val visibleOnScreen = formatted.isNotEmpty() &&
                composeRule.onAllNodesWithText(formatted).fetchSemanticsNodes().isNotEmpty()
            if (visibleOnScreen) {
                sasDigits = stateSas
                true
            } else {
                false
            }
        }
        val allowReply = rpc(controlPort, "APPROVE_SAS $sasDigits")
        assertTrue("Computer SAS verification failed: $allowReply", allowReply == "OK")

        // 3. Wait for PairingStage.DONE on UI and dismiss sheet.
        composeRule.waitUntil(timeoutMillis = 15_000L) {
            composeRule.onAllNodesWithText("Done").fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onNodeWithText("Done").performClick()
        composeRule.waitUntil(timeoutMillis = 15_000L) {
            controller.state.value.connection is ConnectionState.Connected &&
                controller.state.value.macs.values.any { it.online && it.fullSynced }
        }

        // 4. Ask the computer to run a real AskHuman CLI question with Markdown table + options.
        assertEqualsOk(rpc(controlPort, "START_FOREGROUND_ASK"))
        composeRule.onNodeWithText("Inbox").performClick()
        composeRule.waitUntil(timeoutMillis = 20_000L) {
            composeRule.onAllNodesWithText("Deploy Check", substring = true).fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onNodeWithText("Deploy Check", substring = true).performClick()
        composeRule.waitUntil(timeoutMillis = 15_000L) {
            composeRule.onAllNodesWithText("Staging").fetchSemanticsNodes().isNotEmpty()
        }

        // Wait briefly for Chromium WebView WebMarkdown layout to settle before capturing screenshot.
        Thread.sleep(1_500)
        assertEqualsOk(rpc(controlPort, "SHOT live-e2e-foreground-question"))

        composeRule.onNodeWithText("Staging").performScrollTo().performClick()
        composeRule.onNodeWithText("Send").performClick()

        // Confirm the AskHuman CLI received `[selected_options]\nStaging`.
        assertEqualsOk(rpc(controlPort, "WAIT_FOREGROUND_ANSWER"))

        // 5. Enable Background MQTT (starts real Android 15 specialUse FGS) and background the app.
        if (BuildConfig.SUPPORTS_PERSISTENT_MQTT) {
            controller.updatePreferences { it.copy(deliveryMode = DeliveryMode.BG_MQTT) }
            controller.capabilities.startPersistentMqtt(context)
            composeRule.waitUntil(timeoutMillis = 10_000L) {
                controller.state.value.deliveryMode == DeliveryMode.BG_MQTT &&
                    manager.activeNotifications.any {
                        it.notification.extras.getString("android.title")?.startsWith("AskHuman") == true
                    }
            }

            // Send the app to the background so the computer sees o=1, fg=0 and routes alerts via push.deliver.
            uiDevice.pressHome()
            assertEqualsOk(rpc(controlPort, "WAIT_BACKGROUND_PRESENCE"))

            // Trigger a real background AskHuman question from the AskHuman CLI.
            assertEqualsOk(rpc(controlPort, "START_BACKGROUND_ASK"))

            // Wait for real E2EE Android notification in system NotificationManager.
            val deadline = System.currentTimeMillis() + 20_000L
            var foundBgNotification = false
            while (System.currentTimeMillis() < deadline) {
                foundBgNotification = manager.activeNotifications.any { entry ->
                    val text = entry.notification.extras.getCharSequence("android.text")?.toString().orEmpty()
                    text.contains("Background E2EE Alert")
                }
                if (foundBgNotification) break
                Thread.sleep(250)
            }
            assertTrue("Expected real E2EE background notification in system tray", foundBgNotification)

            // Expand notification shade on host so the screenshot captures the real E2EE alert!
            uiDevice.openNotification()
            Thread.sleep(1_000)
            assertEqualsOk(rpc(controlPort, "SHOT live-e2e-bg-notification-shade"))

            // Cancel the background AskHuman CLI on the computer and verify instant notification withdrawal.
            assertEqualsOk(rpc(controlPort, "CANCEL_BACKGROUND_ASK"))
            val withdrawDeadline = System.currentTimeMillis() + 15_000L
            var withdrawn = false
            while (System.currentTimeMillis() < withdrawDeadline) {
                withdrawn = manager.activeNotifications.none { entry ->
                    val text = entry.notification.extras.getCharSequence("android.text")?.toString().orEmpty()
                    text.contains("Background E2EE Alert")
                }
                if (withdrawn) break
                Thread.sleep(250)
            }
            assertTrue("Expected instant withdrawal of background notification after cancellation", withdrawn)
            assertFalse(
                manager.activeNotifications.any { entry ->
                    entry.notification.extras.getCharSequence("android.text")?.toString().orEmpty()
                        .contains("Background E2EE Alert")
                },
            )
            uiDevice.pressHome()
        }
    }

    private fun assertEqualsOk(reply: String) {
        assertTrue("Host coordinator returned failure: $reply", reply == "OK")
    }

    private fun rpc(port: Int, command: String): String {
        Socket("127.0.0.1", port).use { socket ->
            socket.soTimeout = 30_000
            val out = OutputStreamWriter(socket.getOutputStream(), Charsets.UTF_8)
            val input = BufferedReader(InputStreamReader(socket.getInputStream(), Charsets.UTF_8))
            out.write("$command\n")
            out.flush()
            return input.readLine()?.trim() ?: "ERR_EOF"
        }
    }
}
