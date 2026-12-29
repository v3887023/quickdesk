package com.quickdesk.androiddev.session

import android.content.Context
import android.content.SharedPreferences
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.Base64
import com.quickdesk.androiddev.TestProfile
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.nio.charset.StandardCharsets
import java.security.KeyStore
import java.util.UUID
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

internal data class DeviceEntry(
    val id: String,
    val name: String,
    val mode: String,
    val host: String,
    val port: Int,
    val username: String,
    val password: String,
    val fingerprint: String,
    val relayJson: String,
    val peerSummary: String,
    val lastConnectedAt: Long = 0L,
    val customResolution: String = "",
    val customDpiScale: Int = -1,
    val customOrientation: String = "",
    val protocol: String = PROTO_RDP,
    val os: String = OS_WINDOWS
) {
    fun isQuickView(): Boolean = protocol == PROTO_QUICKVIEW

    fun hasCustomDisplayPrefs(): Boolean =
        customResolution.isNotBlank() || customDpiScale >= 0 || customOrientation.isNotBlank()

    fun resolveDisplayPrefs(defaults: DisplayPreferences): DisplayPreferences = defaults.copy(
        resolutionPreset = customResolution.ifBlank { defaults.resolutionPreset },
        dpiScale = if (customDpiScale >= 0) customDpiScale else defaults.dpiScale,
        orientationMode = customOrientation.ifBlank { defaults.orientationMode }
    )

    fun subtitle(): String = when {
        isQuickView() -> {
            val osLabel = when (os) {
                OS_MACOS -> "Mac"
                OS_LINUX -> "Linux"
                else -> "Windows"
            }
            val tail = peerSummary.ifEmpty { "中继" }
            "QuickView · $osLabel · $tail"
        }
        mode == MODE_RELAY -> {
            val tail = peerSummary.ifEmpty { "中继" }
            "$username · $tail"
        }
        else -> "$username · $host:$port"
    }

    fun endpointKey(): String = if (mode == MODE_RELAY) {
        "relay|${peerSummary.trim()}"
    } else {
        "direct|${host.lowercase()}|$port|$username"
    }

    fun toJson(): JSONObject = JSONObject().apply {
        put("id", id)
        put("name", name)
        put("mode", mode)
        put("host", host)
        put("port", port)
        put("username", username)
        put("password", password)
        put("fingerprint", fingerprint)
        put("relayJson", relayJson)
        put("peerSummary", peerSummary)
        put("lastConnectedAt", lastConnectedAt)
        put("customResolution", customResolution)
        put("customDpiScale", customDpiScale)
        put("customOrientation", customOrientation)
        put("protocol", protocol)
        put("os", os)
    }

    companion object {
        const val MODE_RELAY = "relay"
        const val MODE_DIRECT = "direct"
        const val PROTO_RDP = "rdp"
        const val PROTO_QUICKVIEW = "quickview"
        const val OS_WINDOWS = "windows"
        const val OS_MACOS = "macos"
        const val OS_LINUX = "linux"

        fun fromJson(obj: JSONObject): DeviceEntry = DeviceEntry(
            id = obj.getString("id"),
            name = obj.getString("name"),
            mode = obj.getString("mode"),
            host = obj.optString("host", "127.0.0.1"),
            port = obj.optInt("port", 3389),
            username = obj.optString("username", ""),
            password = obj.optString("password", ""),
            fingerprint = obj.optString("fingerprint", ""),
            relayJson = obj.optString("relayJson", ""),
            peerSummary = obj.optString("peerSummary", ""),
            lastConnectedAt = obj.optLong("lastConnectedAt", 0L),
            customResolution = obj.optString("customResolution", ""),
            customDpiScale = obj.optInt("customDpiScale", -1),
            customOrientation = obj.optString("customOrientation", ""),
            protocol = obj.optString("protocol", PROTO_RDP),
            os = obj.optString("os", OS_WINDOWS)
        )
    }
}

/**
 * Android Keystore (AES-256-GCM) encrypted store for saved relay and direct Windows devices,
 * with automatic one-time migration from legacy TestProfile.
 */
internal object DeviceStore {
    private const val PREFS_NAME = "quickdesk-devices"
    private const val KEY_ENTRIES = "entries"
    private const val ALIAS = "quickdesk-device-store-v1"
    private const val IV_BYTES = 12

    private fun storage(context: Context): SharedPreferences =
        context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)

    private fun key(create: Boolean): SecretKey {
        val store = KeyStore.getInstance("AndroidKeyStore")
        store.load(null)
        if (store.containsAlias(ALIAS)) {
            return store.getKey(ALIAS, null) as SecretKey
        }
        check(create) { "设备存储密钥不存在" }
        val generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore")
        generator.init(
            KeyGenParameterSpec.Builder(
                ALIAS,
                KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT
            )
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                .setKeySize(256)
                .build()
        )
        return generator.generateKey()
    }

    fun loadAll(context: Context): List<DeviceEntry> {
        val prefs = storage(context)
        val raw = prefs.getString(KEY_ENTRIES, null)
        if (raw == null) {
            if (TestProfile.exists(context)) {
                val legacy = runCatching { TestProfile.load(context) }.getOrNull()
                if (legacy != null) {
                    val peerSummary = extractPeerSummary(legacy.relay)
                    val migrated = DeviceEntry(
                        id = "migrated-test",
                        name = "测试机 (中继)",
                        mode = DeviceEntry.MODE_RELAY,
                        host = "127.0.0.1",
                        port = 3389,
                        username = legacy.username,
                        password = legacy.password,
                        fingerprint = normalizeFingerprint(legacy.fingerprint),
                        relayJson = legacy.relay,
                        peerSummary = peerSummary,
                        lastConnectedAt = 0L
                    )
                    saveAll(context, listOf(migrated))
                    return listOf(migrated)
                }
            }
            return emptyList()
        }

        val sealed = Base64.decode(raw, Base64.NO_WRAP)
        require(sealed.size > IV_BYTES) { "无效的设备配置存储" }
        val cipher = Cipher.getInstance("AES/GCM/NoPadding")
        cipher.init(Cipher.DECRYPT_MODE, key(false), GCMParameterSpec(128, sealed, 0, IV_BYTES))
        val decoded = cipher.doFinal(sealed, IV_BYTES, sealed.size - IV_BYTES)
        return try {
            val array = JSONArray(String(decoded, StandardCharsets.UTF_8))
            val list = ArrayList<DeviceEntry>(array.length())
            for (i in 0 until array.length()) {
                list.add(DeviceEntry.fromJson(array.getJSONObject(i)))
            }
            list.sortedByDescending { it.lastConnectedAt }
        } finally {
            decoded.fill(0)
        }
    }

    private fun saveAll(context: Context, entries: List<DeviceEntry>) {
        val array = JSONArray()
        entries.forEach { array.put(it.toJson()) }
        val plain = array.toString().toByteArray(StandardCharsets.UTF_8)
        val cipher = Cipher.getInstance("AES/GCM/NoPadding")
        cipher.init(Cipher.ENCRYPT_MODE, key(true))
        val iv = cipher.iv
        check(iv.size == IV_BYTES) { "无效的配置加密参数" }
        val encrypted = try {
            cipher.doFinal(plain)
        } finally {
            plain.fill(0)
        }
        val sealed = ByteArray(iv.size + encrypted.size)
        System.arraycopy(iv, 0, sealed, 0, iv.size)
        System.arraycopy(encrypted, 0, sealed, iv.size, encrypted.size)
        check(
            storage(context).edit()
                .putString(KEY_ENTRIES, Base64.encodeToString(sealed, Base64.NO_WRAP))
                .commit()
        ) { "保存设备配置失败" }
    }

    fun upsert(context: Context, entry: DeviceEntry): List<DeviceEntry> {
        val current = loadAll(context).toMutableList()
        val key = entry.endpointKey()
        val idx = current.indexOfFirst { it.id == entry.id || it.endpointKey() == key }
        if (idx >= 0) {
            val old = current[idx]
            current[idx] = entry.copy(
                id = old.id,
                name = entry.name.ifBlank { old.name },
                username = entry.username.ifBlank { old.username },
                password = entry.password.ifEmpty { old.password },
                fingerprint = entry.fingerprint.ifBlank { old.fingerprint },
                lastConnectedAt = maxOf(old.lastConnectedAt, entry.lastConnectedAt),
                customResolution = entry.customResolution.ifBlank { old.customResolution },
                customDpiScale = if (entry.customDpiScale >= 0) entry.customDpiScale else old.customDpiScale,
                customOrientation = entry.customOrientation.ifBlank { old.customOrientation },
                protocol = entry.protocol,
                os = entry.os
            )
        } else {
            current.add(0, entry)
        }
        val sorted = current.sortedByDescending { it.lastConnectedAt }
        saveAll(context, sorted)
        return sorted
    }

    fun rename(context: Context, id: String, newName: String): List<DeviceEntry> {
        val clean = newName.trim()
        require(clean.isNotEmpty()) { "设备名称不能为空" }
        val updated = loadAll(context).map {
            if (it.id == id) it.copy(name = clean) else it
        }
        saveAll(context, updated)
        return updated
    }

    fun markConnected(context: Context, id: String): List<DeviceEntry> {
        val now = System.currentTimeMillis()
        val updated = loadAll(context)
            .map { if (it.id == id) it.copy(lastConnectedAt = now) else it }
            .sortedByDescending { it.lastConnectedAt }
        saveAll(context, updated)
        return updated
    }

    fun delete(context: Context, id: String): List<DeviceEntry> {
        val updated = loadAll(context).filterNot { it.id == id }
        saveAll(context, updated)
        runCatching { thumbnailFile(context, id).delete() }
        return updated
    }

    fun updateFingerprint(context: Context, id: String, fingerprint: String): List<DeviceEntry> {
        val fp = normalizeFingerprint(fingerprint)
        require(fp.matches(Regex("[0-9a-f]{64}"))) { "无效的 64 位 SHA-256 证书指纹" }
        val updated = loadAll(context).map {
            if (it.id == id) it.copy(fingerprint = fp) else it
        }
        saveAll(context, updated)
        return updated
    }

    fun clearFingerprint(context: Context, id: String): List<DeviceEntry> {
        val updated = loadAll(context).map {
            if (it.id == id) it.copy(fingerprint = "") else it
        }
        saveAll(context, updated)
        return updated
    }

    fun updateDisplayOverrides(
        context: Context,
        id: String,
        resolutionPreset: String,
        dpiScale: Int,
        orientationMode: String
    ): List<DeviceEntry> {
        val updated = loadAll(context).map {
            if (it.id == id) {
                it.copy(
                    customResolution = resolutionPreset,
                    customDpiScale = dpiScale,
                    customOrientation = orientationMode
                )
            } else {
                it
            }
        }
        saveAll(context, updated)
        return updated
    }

    fun resetDisplayOverrides(context: Context, id: String): List<DeviceEntry> {
        val updated = loadAll(context).map {
            if (it.id == id) {
                it.copy(
                    customResolution = "",
                    customDpiScale = -1,
                    customOrientation = ""
                )
            } else {
                it
            }
        }
        saveAll(context, updated)
        return updated
    }

    fun updateCredentials(
        context: Context,
        id: String,
        name: String,
        username: String,
        password: String
    ): List<DeviceEntry> {
        val cleanName = name.trim()
        val cleanUser = username.trim()
        require(cleanName.isNotEmpty()) { "设备名称不能为空" }
        val updated = loadAll(context).map {
            if (it.id == id) {
                require(it.isQuickView() || cleanUser.isNotEmpty()) { "Windows 用户名不能为空" }
                it.copy(name = cleanName, username = cleanUser, password = password)
            } else {
                it
            }
        }
        saveAll(context, updated)
        return updated
    }

    fun updateProtocol(
        context: Context,
        id: String,
        protocol: String
    ): List<DeviceEntry> {
        val updated = loadAll(context).map {
            if (it.id == id && it.os != DeviceEntry.OS_MACOS && it.os != DeviceEntry.OS_LINUX) {
                it.copy(protocol = protocol)
            } else {
                it
            }
        }
        saveAll(context, updated)
        return updated
    }

    fun thumbnailFile(context: Context, deviceId: String): File {
        val dir = File(context.filesDir, "device_thumbs")
        if (!dir.exists()) dir.mkdirs()
        val safeId = deviceId.replace(Regex("[^A-Za-z0-9_-]"), "_")
        return File(dir, "$safeId.jpg")
    }

    fun createPairedRelayEntry(
        name: String,
        peerId: String,
        peerKey: String,
        settings: RelaySettings,
        username: String,
        password: String,
        platform: String = DeviceEntry.OS_WINDOWS,
        protocol: String = DeviceEntry.PROTO_QUICKVIEW
    ): DeviceEntry {
        val cleanPeerId = peerId.trim()
        val cleanName = name.trim().ifEmpty { cleanPeerId }
        val lowerPlat = platform.lowercase()
        val os = when {
            lowerPlat.contains("mac") -> DeviceEntry.OS_MACOS
            lowerPlat.contains("linux") -> DeviceEntry.OS_LINUX
            else -> DeviceEntry.OS_WINDOWS
        }
        val resolvedProto =
            if (os == DeviceEntry.OS_MACOS || os == DeviceEntry.OS_LINUX) {
                DeviceEntry.PROTO_QUICKVIEW
            } else {
                protocol
            }
        val relayJson = JSONObject().apply {
            put("server", JSONObject(settings.serverJson()))
            put("client_id", settings.clientId)
            put("client_key", settings.clientKey)
            put("peer_id", cleanPeerId)
            put("peer_key", peerKey.trim())
        }.toString()
        return DeviceEntry(
            id = UUID.randomUUID().toString(),
            name = cleanName,
            mode = DeviceEntry.MODE_RELAY,
            host = "127.0.0.1",
            port = 3389,
            username = username.trim(),
            password = password,
            fingerprint = "",
            relayJson = relayJson,
            peerSummary = cleanPeerId,
            protocol = resolvedProto,
            os = os
        )
    }

    fun parsePairInput(tokenOrId: String, codeInput: String): Pair<String, String> {
        val codeTrim = codeInput.trim()
        if (codeTrim.isNotEmpty()) {
            val pid = tokenOrId.trim()
            require(pid.length >= 5 && codeTrim.length == 6 && codeTrim.all { it.isDigit() }) {
                "请填写完整的设备 ID 与 6 位数字配对码"
            }
            return pid to codeTrim
        }
        val trimmed = tokenOrId.trim()
        val sepIdx = trimmed.indexOfLast { it == '-' || it == ':' || it.isWhitespace() }
        require(sepIdx > 0) {
            "配对口令格式应为 QD-<设备ID>-<6位配对码>（或分栏填写）"
        }
        val code = trimmed.substring(sepIdx + 1).trim()
        val leftRaw = trimmed.substring(0, sepIdx).trim().trimEnd('-', ':', ' ', '\t')
        val pid = when {
            leftRaw.startsWith("QD-") -> leftRaw.removePrefix("QD-")
            leftRaw.length >= 3 &&
                leftRaw.substring(0, 3).equals("qd-", ignoreCase = true) &&
                !leftRaw.lowercase().startsWith("qd-mac-") &&
                !leftRaw.lowercase().startsWith("qd-linux-") -> leftRaw.substring(3)
            else -> leftRaw
        }.trim()
        require(pid.length >= 5 && pid.none { it.isWhitespace() } && code.length == 6 && code.all { it.isDigit() }) {
            "设备 ID 或 6 位数字配对码格式不正确"
        }
        return pid to code
    }

    fun parseRelayProfileJson(json: String, customName: String? = null): DeviceEntry {
        val value = JSONObject(json)
        val username = value.getString("username").trim()
        val password = value.optString("password", "")
        val fingerprint = normalizeFingerprint(value.getString("fingerprint"))
        val tunnel = value.getJSONObject("relay")
        val server = tunnel.getJSONObject("server")
        val idServer = server.getString("id_server").trim()
        val relayServer = server.getString("relay_server").trim()
        require(
            username.isNotEmpty() &&
                fingerprint.matches(Regex("[0-9a-f]{64}")) &&
                idServer.isNotEmpty() &&
                relayServer.isNotEmpty()
        ) { "无效的中继设备配置" }
        for (field in arrayOf("client_key", "peer_key")) {
            require(Base64.decode(tunnel.getString(field), Base64.DEFAULT).size == 32) {
                "无效的设备密钥"
            }
        }
        val relayJson = tunnel.toString()
        val peerSummary = extractPeerSummary(relayJson)
        val resolvedName = customName?.trim()?.takeIf { it.isNotEmpty() }
            ?: value.optString("name", "").trim().takeIf { it.isNotEmpty() }
            ?: "中继电脑 ($username)"
        return DeviceEntry(
            id = UUID.randomUUID().toString(),
            name = resolvedName,
            mode = DeviceEntry.MODE_RELAY,
            host = "127.0.0.1",
            port = 3389,
            username = username,
            password = password,
            fingerprint = fingerprint,
            relayJson = relayJson,
            peerSummary = peerSummary
        )
    }

    fun createDirectEntry(
        name: String,
        hostInput: String,
        username: String,
        password: String,
        fingerprintInput: String
    ): DeviceEntry {
        var host = hostInput.trim()
        var port = 3389
        val colon = host.lastIndexOf(':')
        val closingBracket = host.lastIndexOf(']')
        if (colon > closingBracket) {
            val parsedPort = host.substring(colon + 1).toIntOrNull()
                ?: throw IllegalArgumentException("请填写有效端口")
            require(parsedPort in 1..65535) { "端口范围需在 1~65535" }
            port = parsedPort
            host = host.substring(0, colon)
        }
        if (host.startsWith("[") && host.endsWith("]") && host.length > 2) {
            host = host.substring(1, host.length - 1)
        }
        val cleanUser = username.trim()
        val fp = normalizeFingerprint(fingerprintInput)
        require(host.isNotEmpty()) { "请填写 Windows 地址" }
        require(cleanUser.isNotEmpty()) { "请填写 Windows 用户名" }
        require(fp.isEmpty() || fp.matches(Regex("[0-9a-f]{64}"))) { "证书指纹需留空或填写 64 位十六进制" }
        val resolvedName = name.trim().ifEmpty { "$host ($cleanUser)" }
        return DeviceEntry(
            id = UUID.randomUUID().toString(),
            name = resolvedName,
            mode = DeviceEntry.MODE_DIRECT,
            host = host,
            port = port,
            username = cleanUser,
            password = password,
            fingerprint = fp,
            relayJson = "",
            peerSummary = "$host:$port"
        )
    }

    fun extractInviteToken(raw: String): String? {
        val trimmed = raw.trim()
        if (trimmed.isEmpty()) return null
        val candidate = if (trimmed.startsWith("quickdesk-invite://", ignoreCase = true)) {
            trimmed.substringAfterLast('/')
        } else {
            trimmed
        }
        return candidate.takeIf { it.matches(Regex("[A-Za-z0-9_-]{80,4096}")) }
    }

    private fun normalizeFingerprint(raw: String): String =
        raw.filter { !it.isWhitespace() && it != ':' }.lowercase()

    private fun extractPeerSummary(relayJson: String): String = runCatching {
        val obj = JSONObject(relayJson)
        val peerId = obj.optString("peer_id", "").trim()
        if (peerId.isNotEmpty()) return@runCatching peerId
        val server = obj.optJSONObject("server")
        val relayHost = server?.optString("relay_server", "")?.trim().orEmpty()
        relayHost.substringBefore(':')
    }.getOrDefault("")
}
