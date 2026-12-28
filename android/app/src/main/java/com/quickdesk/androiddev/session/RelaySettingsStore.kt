package com.quickdesk.androiddev.session

import android.content.Context
import android.content.SharedPreferences
import android.os.Build
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.Base64
import com.quickdesk.androiddev.RdpBridge
import org.json.JSONObject
import java.nio.charset.StandardCharsets
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

internal data class RelaySettings(
    val idServer: String = "",
    val relayServer: String = "",
    val serverKey: String = "",
    val clientId: String = "",
    val clientName: String = "",
    val clientKey: String = ""
) {
    fun isServerConfigured(): Boolean =
        idServer.trim().isNotEmpty() && serverKey.trim().isNotEmpty()

    fun effectiveRelayServer(): String =
        relayServer.trim().ifEmpty { idServer.trim() }

    fun serverJson(): String = JSONObject().apply {
        put("id_server", idServer.trim())
        put("relay_server", effectiveRelayServer())
        put("key", serverKey.trim())
    }.toString()

    fun toJson(): JSONObject = JSONObject().apply {
        put("idServer", idServer)
        put("relayServer", relayServer)
        put("serverKey", serverKey)
        put("clientId", clientId)
        put("clientName", clientName)
        put("clientKey", clientKey)
    }

    companion object {
        fun fromJson(obj: JSONObject): RelaySettings = RelaySettings(
            idServer = obj.optString("idServer", ""),
            relayServer = obj.optString("relayServer", ""),
            serverKey = obj.optString("serverKey", ""),
            clientId = obj.optString("clientId", ""),
            clientName = obj.optString("clientName", ""),
            clientKey = obj.optString("clientKey", "")
        )
    }
}

/**
 * Android Keystore (AES-256-GCM) encrypted store for QuickDesk relay server settings
 * and this Android device's Ed25519 client identity.
 */
internal object RelaySettingsStore {
    private const val PREFS_NAME = "quickdesk-relay-settings"
    private const val KEY_DATA = "settings"
    private const val ALIAS = "quickdesk-relay-settings-v1"
    private const val IV_BYTES = 12

    private fun storage(context: Context): SharedPreferences =
        context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)

    private fun key(create: Boolean): SecretKey {
        val store = KeyStore.getInstance("AndroidKeyStore")
        store.load(null)
        if (store.containsAlias(ALIAS)) {
            return store.getKey(ALIAS, null) as SecretKey
        }
        check(create) { "中继设置密钥不存在" }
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

    fun load(context: Context): RelaySettings {
        val raw = storage(context).getString(KEY_DATA, null)
        var settings = if (raw != null) {
            runCatching {
                val sealed = Base64.decode(raw, Base64.NO_WRAP)
                require(sealed.size > IV_BYTES)
                val cipher = Cipher.getInstance("AES/GCM/NoPadding")
                cipher.init(Cipher.DECRYPT_MODE, key(false), GCMParameterSpec(128, sealed, 0, IV_BYTES))
                val decoded = cipher.doFinal(sealed, IV_BYTES, sealed.size - IV_BYTES)
                try {
                    RelaySettings.fromJson(JSONObject(String(decoded, StandardCharsets.UTF_8)))
                } finally {
                    decoded.fill(0)
                }
            }.getOrDefault(RelaySettings())
        } else {
            RelaySettings()
        }

        var dirty = false
        if (settings.clientId.isBlank() || settings.clientKey.isBlank()) {
            val idObj = JSONObject(RdpBridge.generateClientIdentity())
            settings = settings.copy(
                clientId = idObj.getString("client_id"),
                clientKey = idObj.getString("client_key")
            )
            dirty = true
        }
        if (settings.clientName.isBlank()) {
            val model = Build.MODEL?.trim().orEmpty().ifEmpty { "QuickDesk Android" }
            settings = settings.copy(clientName = model)
            dirty = true
        }
        if (!settings.isServerConfigured()) {
            val seeded = seedServerFromDevices(context)
            if (seeded != null) {
                settings = settings.copy(
                    idServer = seeded.first,
                    relayServer = seeded.second,
                    serverKey = seeded.third
                )
                dirty = true
            }
        }
        if (dirty) {
            save(context, settings)
        }
        return settings
    }

    fun save(context: Context, settings: RelaySettings) {
        val plain = settings.toJson().toString().toByteArray(StandardCharsets.UTF_8)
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
                .putString(KEY_DATA, Base64.encodeToString(sealed, Base64.NO_WRAP))
                .commit()
        ) { "保存中继设置失败" }
    }

    fun parseRustDeskConfigString(encoded: String): Triple<String, String, String> {
        val trimmed = encoded.trim()
        require(trimmed.isNotEmpty()) { "配置串不能为空" }
        var reversed = trimmed.reversed()
        val rem = reversed.length % 4
        if (rem != 0) {
            reversed += "=".repeat(4 - rem)
        }
        val bytes = Base64.decode(reversed, Base64.DEFAULT)
        val obj = JSONObject(String(bytes, StandardCharsets.UTF_8))
        val host = obj.optString("host", "").trim()
        val relay = obj.optString("relay", "").trim().ifEmpty { host }
        val serverKey = obj.optString("key", "").trim()
        require(host.isNotEmpty() && serverKey.isNotEmpty()) { "配置串缺少服务器地址或 Key" }
        return Triple(host, relay, serverKey)
    }

    private fun seedServerFromDevices(context: Context): Triple<String, String, String>? {
        val devices = runCatching { DeviceStore.loadAll(context) }.getOrDefault(emptyList())
        for (dev in devices) {
            if (dev.mode != DeviceEntry.MODE_RELAY || dev.relayJson.isBlank()) continue
            val server = runCatching { JSONObject(dev.relayJson).optJSONObject("server") }.getOrNull()
                ?: continue
            val id = server.optString("id_server", "").trim()
            val relay = server.optString("relay_server", "").trim().ifEmpty { id }
            val k = server.optString("key", "").trim()
            if (id.isNotEmpty() && k.isNotEmpty()) {
                return Triple(id, relay, k)
            }
        }
        return null
    }
}
