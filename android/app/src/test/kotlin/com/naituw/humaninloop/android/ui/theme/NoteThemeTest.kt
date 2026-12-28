package com.naituw.humaninloop.android.ui.theme

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.compositeOver
import androidx.compose.ui.graphics.luminance
import com.naituw.humaninloop.android.ui.history.isNoteReceivedOnly
import com.naituw.humaninloop.protocol.AgentRef
import com.naituw.humaninloop.protocol.AnnotationItem
import com.naituw.humaninloop.protocol.AnswerItem
import com.naituw.humaninloop.protocol.AskView
import com.naituw.humaninloop.protocol.MessageView
import com.naituw.humaninloop.protocol.OptionView
import com.naituw.humaninloop.protocol.ProjectRef
import com.naituw.humaninloop.protocol.QuestionView
import com.naituw.humaninloop.protocol.RequestView
import com.naituw.humaninloop.store.HistoryEntry
import com.naituw.humaninloop.store.HistoryOutcome
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import kotlin.math.max
import kotlin.math.min

class NoteThemeTest {
    private val lightSurface = Color(0xFFFFFFFF)
    private val darkSurface = Color(0xFF16171C)
    private val lightSelectedSurface = Color(0xFFDCEAFF)
    private val darkSelectedSurface = Color(0xFF143566)

    private fun contrastRatio(foreground: Color, background: Color): Float {
        val l1 = foreground.luminance()
        val l2 = background.luminance()
        return (max(l1, l2) + 0.05f) / (min(l1, l2) + 0.05f)
    }

    @Test
    fun noteAndAwayPalettesMatchCrossPlatformTokensAndWcagContrast() {
        val cases = listOf(
            Triple(false, false, lightSurface),
            Triple(false, true, darkSurface),
            Triple(true, false, lightSurface),
            Triple(true, true, darkSurface),
        )
        for ((away, dark, base) in cases) {
            val palette = AskHumanColors.notePalette(awayReport = away, dark = dark)
            val selectedSurface = if (dark) darkSelectedSurface else lightSelectedSurface
            val cardBg = palette.cardBackground(base)
            val badgeOnCard = palette.badgeSurface(cardBg)
            val badgeOnBase = palette.badgeSurface(base)
            val badgeOnSelected = palette.badgeSurface(base).compositeOver(selectedSurface)
            val buttonBg = palette.buttonBackground(base)
            val swipeBg = palette.swipeBackground(base)

            assertTrue(
                "ink contrast on cardBg too low (away=$away, dark=$dark): ${contrastRatio(palette.ink, cardBg)}",
                contrastRatio(palette.ink, cardBg) >= 4.5f,
            )
            assertTrue(
                "ink contrast on nested badge too low (away=$away, dark=$dark): ${contrastRatio(palette.ink, badgeOnCard)}",
                contrastRatio(palette.ink, badgeOnCard) >= 4.5f,
            )
            assertTrue(
                "ink contrast on list badge too low (away=$away, dark=$dark): ${contrastRatio(palette.ink, badgeOnBase)}",
                contrastRatio(palette.ink, badgeOnBase) >= 4.5f,
            )
            assertTrue(
                "ink contrast on selected-row badge too low (away=$away, dark=$dark): ${contrastRatio(palette.ink, badgeOnSelected)}",
                contrastRatio(palette.ink, badgeOnSelected) >= 4.5f,
            )
            assertTrue(
                "ink contrast on received button too low (away=$away, dark=$dark): ${contrastRatio(palette.ink, buttonBg)}",
                contrastRatio(palette.ink, buttonBg) >= 4.5f,
            )
            assertTrue(
                "ink contrast on swipe action too low (away=$away, dark=$dark): ${contrastRatio(palette.ink, swipeBg)}",
                contrastRatio(palette.ink, swipeBg) >= 4.5f,
            )
            // Tinted card must visibly differ from the untinted base surface.
            assertTrue("cardBg must differ from base (away=$away, dark=$dark)", cardBg != base)
        }
    }

    @Test
    fun toCssRgbFormatsExactSrgbTriplets() {
        assertEquals("rgb(255, 255, 255)", lightSurface.toCssRgb())
        assertEquals("rgb(22, 23, 28)", darkSurface.toCssRgb())
        val darkNoteCard = AskHumanColors.notePalette(awayReport = false, dark = true).cardBackground(darkSurface)
        assertTrue(darkNoteCard.toCssRgb().matches(Regex("""^rgb\(\d{1,3}, \d{1,3}, \d{1,3}\)$""")))
    }

    @Test
    fun isNoteReceivedOnlyDistinguishesReceiptFromReplyAndQuestions() {
        fun entry(
            isNote: Boolean,
            outcome: HistoryOutcome = HistoryOutcome.ANSWERED,
            by: String? = null,
            answers: List<AnswerItem> = emptyList(),
            annotations: List<AnnotationItem> = emptyList(),
        ): HistoryEntry {
            val ask = AskView(
                isMarkdown = true,
                message = MessageView("Done", emptyList()),
                questions = listOf(QuestionView("Read", listOf(OptionView("Read", true)))),
                selectOnly = false,
                single = true,
                annotatable = true,
                isNote = isNote,
            )
            val request = RequestView(
                id = "req-1",
                kind = "ask",
                createdAt = 1_000L,
                agent = AgentRef("codex", "Codex"),
                project = ProjectRef("p", "SampleApp"),
                source = "cli",
                contentHash = "abc",
                ask = ask,
            )
            return HistoryEntry(
                "mac", "Studio", request, outcome, 2_000L,
                by = by, answers = answers, annotations = annotations,
            )
        }

        assertTrue(entry(isNote = true, answers = listOf(AnswerItem(0, sel = listOf(0)))).isNoteReceivedOnly)
        assertFalse(entry(isNote = true).isNoteReceivedOnly)
        assertFalse(entry(isNote = true, by = "Mac", answers = listOf(AnswerItem(0, sel = listOf(0)))).isNoteReceivedOnly)
        assertFalse(entry(isNote = true, answers = listOf(AnswerItem(0, text = "Thanks"))).isNoteReceivedOnly)
        assertFalse(entry(isNote = true, annotations = listOf(AnnotationItem("Done", "Check"))).isNoteReceivedOnly)
        assertFalse(entry(isNote = true, outcome = HistoryOutcome.CANCELLED, answers = listOf(AnswerItem(0, sel = listOf(0)))).isNoteReceivedOnly)
        assertFalse(entry(isNote = false, answers = listOf(AnswerItem(0, sel = listOf(0)))).isNoteReceivedOnly)
    }
}
