package com.naituw.humaninloop.engine

import com.naituw.humaninloop.protocol.AskView
import com.naituw.humaninloop.protocol.MessageView
import com.naituw.humaninloop.protocol.OptionView
import com.naituw.humaninloop.protocol.QuestionView
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test

class DirectQuestionTest {
    private fun ask(
        message: String = "",
        questions: List<QuestionView> = listOf(QuestionView("# Ship it?", listOf(OptionView("Yes", recommended = false)))),
        whatsNext: Boolean = false,
        markdown: Boolean = true,
    ) = AskView(
        isMarkdown = markdown,
        message = MessageView(text = message, files = emptyList()),
        questions = questions,
        selectOnly = false,
        single = false,
        whatsNext = whatsNext,
    )

    @Test
    fun singleQuestionWithoutMessageIsDirectAsk() {
        val v = ask()
        assertTrue(v.isDirectAsk)
        assertEquals("# Ship it?", v.messageAreaText)
        assertTrue(v.hasMarkdownBody)
    }

    @Test
    fun whatsNextOrMultiQuestionOrSeparateMessageIsNotDirectAsk() {
        assertFalse(ask(whatsNext = true).isDirectAsk)
        assertFalse(ask(message = "Context").isDirectAsk)
        assertEquals("Context", ask(message = "  Context \n").messageAreaText)
        val two = listOf(QuestionView("Q1", emptyList()), QuestionView("Q2", emptyList()))
        assertFalse(ask(questions = two).isDirectAsk)
        assertEquals("", ask(questions = two).messageAreaText)
    }

    @Test
    fun stripsLegacyTodoPrefixesOnlyOnTodoQueueRows() {
        val en = OptionView("Run todo: Fix dark mode", recommended = false, todo = true)
        val zh = OptionView("执行待办：修复深色模式", recommended = false, todo = true)
        val plain = OptionView("Run todo: Not a todo", recommended = false, todo = false)

        assertEquals("Fix dark mode", en.displayText(listsTodoQueue = true))
        assertEquals("修复深色模式", zh.displayText(listsTodoQueue = true))
        assertEquals("Run todo: Fix dark mode", en.displayText(listsTodoQueue = false))
        assertEquals("Run todo: Not a todo", plain.displayText(listsTodoQueue = true))
    }
}
