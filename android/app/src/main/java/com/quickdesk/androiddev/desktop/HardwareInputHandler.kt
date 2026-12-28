package com.quickdesk.androiddev.desktop

import android.view.InputDevice
import android.view.KeyCharacterMap
import android.view.KeyEvent
import android.view.MotionEvent
import com.quickdesk.androiddev.RdpBridge
import kotlin.math.roundToInt

/**
 * Translates physical keyboard KeyEvents and external mouse/trackpad MotionEvents
 * into RDP Set-1 scancodes, pointer moves, multi-button clicks, and 2D scroll wheels.
 */
internal class HardwareInputHandler {
    private var lastButtonMask = 0

    fun reset() {
        lastButtonMask = 0
    }

    fun isMouseEvent(event: MotionEvent): Boolean {
        return event.isFromSource(InputDevice.SOURCE_MOUSE) ||
            (event.pointerCount > 0 && event.getToolType(0) == MotionEvent.TOOL_TYPE_MOUSE)
    }

    fun handleKeyEvent(event: KeyEvent, readOnly: Boolean, imeHasFocus: Boolean): Boolean {
        val keyCode = event.keyCode
        // Prevent Bluetooth/USB mice that emit KEYCODE_BACK on right-click from exiting the session.
        if ((event.source and InputDevice.SOURCE_MOUSE) != 0 && keyCode == KeyEvent.KEYCODE_BACK) {
            return true
        }
        if (isSystemPassthroughKey(keyCode)) {
            return false
        }
        val isVirtual = event.deviceId == KeyCharacterMap.VIRTUAL_KEYBOARD ||
            event.device?.isVirtual == true
        if (isVirtual && imeHasFocus) {
            return false
        }
        if (readOnly) {
            return false
        }
        val action = event.action
        if (action != KeyEvent.ACTION_DOWN && action != KeyEvent.ACTION_UP) {
            return false
        }

        if (action == KeyEvent.ACTION_DOWN &&
            event.isCtrlPressed &&
            event.isAltPressed &&
            keyCode == KeyEvent.KEYCODE_MOVE_END
        ) {
            RdpBridge.key(0xE053, true)
            RdpBridge.key(0xE053, false)
            return true
        }

        val scancode = mapKeyCodeToSet1(keyCode) ?: return false
        RdpBridge.key(scancode, action == KeyEvent.ACTION_DOWN)
        return true
    }

    fun onGenericMotionEvent(desktop: DesktopView, event: MotionEvent): Boolean {
        if (!desktop.sessionActive || desktop.readOnly || !isMouseEvent(event)) {
            return false
        }
        when (event.actionMasked) {
            MotionEvent.ACTION_HOVER_MOVE, MotionEvent.ACTION_HOVER_ENTER -> {
                val pos = desktop.screenToRemote(event.x, event.y) ?: return true
                desktop.onExternalMouseMove(pos.first, pos.second)
                RdpBridge.pointer(pos.first, pos.second, 0)
                return true
            }
            MotionEvent.ACTION_SCROLL -> {
                val v = event.getAxisValue(MotionEvent.AXIS_VSCROLL)
                val h = event.getAxisValue(MotionEvent.AXIS_HSCROLL)
                if (v != 0f) {
                    RdpBridge.wheel((v * 120f).roundToInt())
                }
                if (h != 0f) {
                    RdpBridge.hwheel((h * 120f).roundToInt())
                }
                return true
            }
            MotionEvent.ACTION_BUTTON_PRESS, MotionEvent.ACTION_BUTTON_RELEASE -> {
                val pos = desktop.screenToRemote(event.x, event.y) ?: return true
                desktop.onExternalMouseMove(pos.first, pos.second)
                syncButtons(pos.first, pos.second, event.buttonState)
                return true
            }
        }
        return false
    }

    fun onMouseTouchEvent(desktop: DesktopView, event: MotionEvent): Boolean {
        if (!desktop.sessionActive || desktop.readOnly) {
            return true
        }
        val pos = desktop.screenToRemote(event.x, event.y) ?: return true
        desktop.onExternalMouseMove(pos.first, pos.second)
        val mask = when (event.actionMasked) {
            MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> 0
            else -> event.buttonState
        }
        val changed = syncButtons(pos.first, pos.second, mask)
        if (!changed && event.actionMasked == MotionEvent.ACTION_MOVE) {
            RdpBridge.pointer(pos.first, pos.second, 0)
        }
        return true
    }

    private fun syncButtons(rx: Int, ry: Int, newMask: Int): Boolean {
        if (newMask == lastButtonMask) {
            return false
        }
        val bits = arrayOf(
            Triple(MotionEvent.BUTTON_PRIMARY, 1, 2),
            Triple(MotionEvent.BUTTON_SECONDARY, 3, 4),
            Triple(MotionEvent.BUTTON_TERTIARY, 5, 6),
            Triple(MotionEvent.BUTTON_BACK, 7, 8),
            Triple(MotionEvent.BUTTON_FORWARD, 9, 10)
        )
        for ((bit, downAction, upAction) in bits) {
            val wasDown = (lastButtonMask and bit) != 0
            val isDown = (newMask and bit) != 0
            if (wasDown != isDown) {
                RdpBridge.pointer(rx, ry, if (isDown) downAction else upAction)
            }
        }
        lastButtonMask = newMask
        return true
    }

    private fun isSystemPassthroughKey(keyCode: Int): Boolean {
        return when (keyCode) {
            KeyEvent.KEYCODE_VOLUME_UP,
            KeyEvent.KEYCODE_VOLUME_DOWN,
            KeyEvent.KEYCODE_VOLUME_MUTE,
            KeyEvent.KEYCODE_POWER,
            KeyEvent.KEYCODE_HOME,
            KeyEvent.KEYCODE_APP_SWITCH,
            KeyEvent.KEYCODE_BACK -> true
            else -> false
        }
    }

    private fun mapKeyCodeToSet1(keyCode: Int): Int? {
        return when (keyCode) {
            KeyEvent.KEYCODE_ESCAPE -> 0x01
            KeyEvent.KEYCODE_1 -> 0x02
            KeyEvent.KEYCODE_2 -> 0x03
            KeyEvent.KEYCODE_3 -> 0x04
            KeyEvent.KEYCODE_4 -> 0x05
            KeyEvent.KEYCODE_5 -> 0x06
            KeyEvent.KEYCODE_6 -> 0x07
            KeyEvent.KEYCODE_7 -> 0x08
            KeyEvent.KEYCODE_8 -> 0x09
            KeyEvent.KEYCODE_9 -> 0x0A
            KeyEvent.KEYCODE_0 -> 0x0B
            KeyEvent.KEYCODE_MINUS -> 0x0C
            KeyEvent.KEYCODE_EQUALS -> 0x0D
            KeyEvent.KEYCODE_DEL -> 0x0E
            KeyEvent.KEYCODE_TAB -> 0x0F
            KeyEvent.KEYCODE_Q -> 0x10
            KeyEvent.KEYCODE_W -> 0x11
            KeyEvent.KEYCODE_E -> 0x12
            KeyEvent.KEYCODE_R -> 0x13
            KeyEvent.KEYCODE_T -> 0x14
            KeyEvent.KEYCODE_Y -> 0x15
            KeyEvent.KEYCODE_U -> 0x16
            KeyEvent.KEYCODE_I -> 0x17
            KeyEvent.KEYCODE_O -> 0x18
            KeyEvent.KEYCODE_P -> 0x19
            KeyEvent.KEYCODE_LEFT_BRACKET -> 0x1A
            KeyEvent.KEYCODE_RIGHT_BRACKET -> 0x1B
            KeyEvent.KEYCODE_ENTER -> 0x1C
            KeyEvent.KEYCODE_CTRL_LEFT -> 0x1D
            KeyEvent.KEYCODE_A -> 0x1E
            KeyEvent.KEYCODE_S -> 0x1F
            KeyEvent.KEYCODE_D -> 0x20
            KeyEvent.KEYCODE_F -> 0x21
            KeyEvent.KEYCODE_G -> 0x22
            KeyEvent.KEYCODE_H -> 0x23
            KeyEvent.KEYCODE_J -> 0x24
            KeyEvent.KEYCODE_K -> 0x25
            KeyEvent.KEYCODE_L -> 0x26
            KeyEvent.KEYCODE_SEMICOLON -> 0x27
            KeyEvent.KEYCODE_APOSTROPHE -> 0x28
            KeyEvent.KEYCODE_GRAVE -> 0x29
            KeyEvent.KEYCODE_SHIFT_LEFT -> 0x2A
            KeyEvent.KEYCODE_BACKSLASH -> 0x2B
            KeyEvent.KEYCODE_Z -> 0x2C
            KeyEvent.KEYCODE_X -> 0x2D
            KeyEvent.KEYCODE_C -> 0x2E
            KeyEvent.KEYCODE_V -> 0x2F
            KeyEvent.KEYCODE_B -> 0x30
            KeyEvent.KEYCODE_N -> 0x31
            KeyEvent.KEYCODE_M -> 0x32
            KeyEvent.KEYCODE_COMMA -> 0x33
            KeyEvent.KEYCODE_PERIOD -> 0x34
            KeyEvent.KEYCODE_SLASH -> 0x35
            KeyEvent.KEYCODE_SHIFT_RIGHT -> 0x36
            KeyEvent.KEYCODE_NUMPAD_MULTIPLY -> 0x37
            KeyEvent.KEYCODE_ALT_LEFT -> 0x38
            KeyEvent.KEYCODE_SPACE -> 0x39
            KeyEvent.KEYCODE_CAPS_LOCK -> 0x3A
            KeyEvent.KEYCODE_F1 -> 0x3B
            KeyEvent.KEYCODE_F2 -> 0x3C
            KeyEvent.KEYCODE_F3 -> 0x3D
            KeyEvent.KEYCODE_F4 -> 0x3E
            KeyEvent.KEYCODE_F5 -> 0x3F
            KeyEvent.KEYCODE_F6 -> 0x40
            KeyEvent.KEYCODE_F7 -> 0x41
            KeyEvent.KEYCODE_F8 -> 0x42
            KeyEvent.KEYCODE_F9 -> 0x43
            KeyEvent.KEYCODE_F10 -> 0x44
            KeyEvent.KEYCODE_NUM_LOCK -> 0x45
            KeyEvent.KEYCODE_SCROLL_LOCK -> 0x46
            KeyEvent.KEYCODE_NUMPAD_7 -> 0x47
            KeyEvent.KEYCODE_NUMPAD_8 -> 0x48
            KeyEvent.KEYCODE_NUMPAD_9 -> 0x49
            KeyEvent.KEYCODE_NUMPAD_SUBTRACT -> 0x4A
            KeyEvent.KEYCODE_NUMPAD_4 -> 0x4B
            KeyEvent.KEYCODE_NUMPAD_5 -> 0x4C
            KeyEvent.KEYCODE_NUMPAD_6 -> 0x4D
            KeyEvent.KEYCODE_NUMPAD_ADD -> 0x4E
            KeyEvent.KEYCODE_NUMPAD_1 -> 0x4F
            KeyEvent.KEYCODE_NUMPAD_2 -> 0x50
            KeyEvent.KEYCODE_NUMPAD_3 -> 0x51
            KeyEvent.KEYCODE_NUMPAD_0 -> 0x52
            KeyEvent.KEYCODE_NUMPAD_DOT -> 0x53
            KeyEvent.KEYCODE_F11 -> 0x57
            KeyEvent.KEYCODE_F12 -> 0x58
            KeyEvent.KEYCODE_NUMPAD_ENTER -> 0xE01C
            KeyEvent.KEYCODE_CTRL_RIGHT -> 0xE01D
            KeyEvent.KEYCODE_NUMPAD_DIVIDE -> 0xE035
            KeyEvent.KEYCODE_SYSRQ -> 0xE037
            KeyEvent.KEYCODE_ALT_RIGHT -> 0xE038
            KeyEvent.KEYCODE_MOVE_HOME -> 0xE047
            KeyEvent.KEYCODE_DPAD_UP -> 0xE048
            KeyEvent.KEYCODE_PAGE_UP -> 0xE049
            KeyEvent.KEYCODE_DPAD_LEFT -> 0xE04B
            KeyEvent.KEYCODE_DPAD_RIGHT -> 0xE04D
            KeyEvent.KEYCODE_MOVE_END -> 0xE04F
            KeyEvent.KEYCODE_DPAD_DOWN -> 0xE050
            KeyEvent.KEYCODE_PAGE_DOWN -> 0xE051
            KeyEvent.KEYCODE_INSERT -> 0xE052
            KeyEvent.KEYCODE_FORWARD_DEL -> 0xE053
            KeyEvent.KEYCODE_META_LEFT -> 0xE05B
            KeyEvent.KEYCODE_META_RIGHT -> 0xE05C
            KeyEvent.KEYCODE_MENU -> 0xE05D
            else -> null
        }
    }
}
