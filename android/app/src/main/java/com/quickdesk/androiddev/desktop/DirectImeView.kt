package com.quickdesk.androiddev.desktop

import android.content.Context
import android.text.Editable
import android.text.InputType
import android.text.Selection
import android.view.KeyCharacterMap
import android.view.KeyEvent
import android.view.View
import android.view.inputmethod.BaseInputConnection
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.ExtractedText
import android.view.inputmethod.ExtractedTextRequest
import android.view.inputmethod.InputConnection
import android.view.inputmethod.InputMethodManager
import com.quickdesk.androiddev.RdpBridge

/**
 * Hidden zero-size text editor view allowing Android IME to compose Chinese/English
 * candidates and voice recognition text natively before committing to Windows.
 */
internal class DirectImeView(context: Context) : View(context) {
    init {
        isFocusable = true
        isFocusableInTouchMode = true
    }

    override fun onCheckIsTextEditor(): Boolean = true

    override fun onCreateInputConnection(outAttrs: EditorInfo): InputConnection {
        outAttrs.inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_FLAG_MULTI_LINE
        outAttrs.imeOptions = EditorInfo.IME_FLAG_NO_EXTRACT_UI or
            EditorInfo.IME_FLAG_NO_FULLSCREEN or
            EditorInfo.IME_ACTION_NONE
        outAttrs.initialSelStart = 0
        outAttrs.initialSelEnd = 0

        return object : BaseInputConnection(this, true) {
            private val buffer: Editable = Editable.Factory.getInstance().newEditable("").also {
                Selection.setSelection(it, 0)
            }
            private val imm: InputMethodManager? =
                context.getSystemService(InputMethodManager::class.java)
            private var batchEditDepth = 0
            private var lastSelStart = 0
            private var lastSelEnd = 0
            private var lastCompStart = -1
            private var lastCompEnd = -1

            override fun getEditable(): Editable = buffer

            private fun notifySelectionIfChanged() {
                val selStart = Selection.getSelectionStart(buffer).coerceAtLeast(0)
                val selEnd = Selection.getSelectionEnd(buffer).coerceAtLeast(0)
                val compStart = getComposingSpanStart(buffer)
                val compEnd = getComposingSpanEnd(buffer)
                if (selStart != lastSelStart ||
                    selEnd != lastSelEnd ||
                    compStart != lastCompStart ||
                    compEnd != lastCompEnd
                ) {
                    lastSelStart = selStart
                    lastSelEnd = selEnd
                    lastCompStart = compStart
                    lastCompEnd = compEnd
                    imm?.updateSelection(this@DirectImeView, selStart, selEnd, compStart, compEnd)
                }
            }

            private fun flushCommittedIfReady() {
                if (batchEditDepth != 0) return
                val compStart = getComposingSpanStart(buffer)
                val compEnd = getComposingSpanEnd(buffer)
                val hasComposing = compStart >= 0 && compEnd > compStart
                if (!hasComposing) {
                    if (buffer.isNotEmpty()) {
                        val committed = buffer.toString()
                        buffer.clear()
                        Selection.setSelection(buffer, 0)
                        sendText(committed)
                    }
                } else if (compStart > 0) {
                    val committedPrefix = buffer.subSequence(0, compStart).toString()
                    buffer.delete(0, compStart)
                    sendText(committedPrefix)
                }
                notifySelectionIfChanged()
            }

            override fun beginBatchEdit(): Boolean {
                batchEditDepth++
                return super.beginBatchEdit()
            }

            override fun endBatchEdit(): Boolean {
                val res = super.endBatchEdit()
                batchEditDepth = (batchEditDepth - 1).coerceAtLeast(0)
                if (batchEditDepth == 0) {
                    flushCommittedIfReady()
                }
                return res
            }

            override fun finishComposingText(): Boolean {
                val res = super.finishComposingText()
                if (batchEditDepth == 0) {
                    flushCommittedIfReady()
                }
                return res
            }

            override fun commitText(text: CharSequence?, newCursorPosition: Int): Boolean {
                val res = super.commitText(text, newCursorPosition)
                if (batchEditDepth == 0) {
                    flushCommittedIfReady()
                }
                return res
            }

            override fun setComposingText(text: CharSequence?, newCursorPosition: Int): Boolean {
                val res = super.setComposingText(text, newCursorPosition)
                if (batchEditDepth == 0) {
                    flushCommittedIfReady()
                }
                return res
            }

            override fun setComposingRegion(start: Int, end: Int): Boolean {
                val res = super.setComposingRegion(start, end)
                if (batchEditDepth == 0) {
                    notifySelectionIfChanged()
                }
                return res
            }

            override fun setSelection(start: Int, end: Int): Boolean {
                val res = super.setSelection(start, end)
                if (batchEditDepth == 0) {
                    notifySelectionIfChanged()
                }
                return res
            }

            override fun getExtractedText(request: ExtractedTextRequest?, flags: Int): ExtractedText {
                return ExtractedText().apply {
                    text = buffer.toString()
                    startOffset = 0
                    partialStartOffset = -1
                    partialEndOffset = -1
                    selectionStart = Selection.getSelectionStart(buffer).coerceAtLeast(0)
                    selectionEnd = Selection.getSelectionEnd(buffer).coerceAtLeast(0)
                }
            }

            override fun deleteSurroundingText(beforeLength: Int, afterLength: Int): Boolean {
                val cursorStart = minOf(
                    Selection.getSelectionStart(buffer).coerceAtLeast(0),
                    Selection.getSelectionEnd(buffer).coerceAtLeast(0)
                )
                val reqBefore = beforeLength.coerceAtLeast(0)
                val overflowBefore = (reqBefore - minOf(reqBefore, cursorStart)).coerceIn(0, 64)
                val res = super.deleteSurroundingText(beforeLength, afterLength)
                repeat(overflowBefore) {
                    RdpBridge.shortcut(0x0e, 0)
                }
                if (batchEditDepth == 0) {
                    flushCommittedIfReady()
                }
                return res || overflowBefore > 0
            }

            override fun deleteSurroundingTextInCodePoints(beforeLength: Int, afterLength: Int): Boolean {
                val cursorStart = minOf(
                    Selection.getSelectionStart(buffer).coerceAtLeast(0),
                    Selection.getSelectionEnd(buffer).coerceAtLeast(0)
                )
                val localCp = Character.codePointCount(buffer, 0, cursorStart)
                val reqBefore = beforeLength.coerceAtLeast(0)
                val overflowCp = (reqBefore - minOf(reqBefore, localCp)).coerceIn(0, 64)
                val res = super.deleteSurroundingTextInCodePoints(beforeLength, afterLength)
                repeat(overflowCp) {
                    RdpBridge.shortcut(0x0e, 0)
                }
                if (batchEditDepth == 0) {
                    flushCommittedIfReady()
                }
                return res || overflowCp > 0
            }

            override fun sendKeyEvent(event: KeyEvent): Boolean {
                @Suppress("DEPRECATION")
                if (event.action == KeyEvent.ACTION_MULTIPLE && !event.characters.isNullOrEmpty()) {
                    sendText(event.characters)
                    return true
                }
                if (event.action == KeyEvent.ACTION_DOWN) {
                    when (event.keyCode) {
                        KeyEvent.KEYCODE_DEL -> {
                            val rawStart = Selection.getSelectionStart(buffer).coerceAtLeast(0)
                            val rawEnd = Selection.getSelectionEnd(buffer).coerceAtLeast(0)
                            val cursorStart = minOf(rawStart, rawEnd)
                            val cursorEnd = maxOf(rawStart, rawEnd)
                            if (cursorEnd > cursorStart) {
                                buffer.delete(cursorStart, cursorEnd)
                                notifySelectionIfChanged()
                                return true
                            } else if (cursorStart > 0) {
                                val prevStart = Character.offsetByCodePoints(buffer, cursorStart, -1)
                                buffer.delete(prevStart, cursorStart)
                                notifySelectionIfChanged()
                                return true
                            } else {
                                RdpBridge.shortcut(0x0e, 0)
                                return true
                            }
                        }
                        KeyEvent.KEYCODE_FORWARD_DEL -> {
                            RdpBridge.shortcut(0xe053, 0)
                            return true
                        }
                        KeyEvent.KEYCODE_ENTER, KeyEvent.KEYCODE_NUMPAD_ENTER -> {
                            super.finishComposingText()
                            batchEditDepth = 0
                            flushCommittedIfReady()
                            RdpBridge.shortcut(0x1c, 0)
                            return true
                        }
                        KeyEvent.KEYCODE_TAB -> {
                            super.finishComposingText()
                            batchEditDepth = 0
                            flushCommittedIfReady()
                            RdpBridge.shortcut(0x0f, 0)
                            return true
                        }
                        else -> {
                            if (!event.isCtrlPressed && !event.isAltPressed && !event.isMetaPressed) {
                                val unicode = event.unicodeChar
                                if (unicode >= 0x20 && (unicode and KeyCharacterMap.COMBINING_ACCENT) == 0) {
                                    sendText(String(Character.toChars(unicode)))
                                    return true
                                }
                            }
                        }
                    }
                }
                return super.sendKeyEvent(event)
            }

            override fun closeConnection() {
                batchEditDepth = 0
                flushCommittedIfReady()
                buffer.clear()
                Selection.setSelection(buffer, 0)
                super.closeConnection()
            }
        }
    }

    private fun sendText(text: String) {
        val normalized = text.replace("\r\n", "\n").replace('\r', '\n')
        val parts = normalized.split('\n')
        parts.forEachIndexed { index, part ->
            if (part.isNotEmpty()) {
                RdpBridge.text(part)
            }
            if (index < parts.lastIndex) {
                RdpBridge.shortcut(0x1c, 0)
            }
        }
    }
}
