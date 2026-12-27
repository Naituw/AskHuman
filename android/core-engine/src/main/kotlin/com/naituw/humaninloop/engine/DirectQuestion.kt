package com.naituw.humaninloop.engine

import com.naituw.humaninloop.protocol.AskView
import com.naituw.humaninloop.protocol.OptionView

/**
 * Matches iOS `AskView.isDirectAsk`: a single-question request with no separate message text
 * (and not a What's Next prompt) renders its question in the main message area so Markdown
 * rendering and text annotations work identically to a message body.
 */
val AskView.isDirectAsk: Boolean
    get() = !whatsNext && questions.size == 1 && message.text.isBlank()

/** Trimmed body to show in the message area: `message.text`, or `questions[0].text` for direct asks. */
val AskView.messageAreaText: String
    get() = (if (isDirectAsk) questions[0].text else message.text).trim()

val AskView.hasMarkdownBody: Boolean
    get() = isMarkdown && messageAreaText.isNotEmpty()

/** Strips legacy Mac todo prefixes on queue rows while keeping raw `text` intact for submission. */
fun OptionView.displayText(listsTodoQueue: Boolean): String {
    if (!listsTodoQueue || !todo) return text
    for (prefix in listOf("Run todo: ", "执行待办：")) {
        if (text.startsWith(prefix)) return text.removePrefix(prefix)
    }
    return text
}
