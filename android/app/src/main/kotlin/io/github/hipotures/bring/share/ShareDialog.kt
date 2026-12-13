package io.github.hipotures.bring.share

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Intent
import android.net.Uri
import android.content.Context
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.RadioButton
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.unit.dp
import io.github.hipotures.bring.bring
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONObject

@Composable
fun ShareDialog(ringId: String, path: String? = null, fileId: Long? = null, onDismiss: () -> Unit) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var current by remember(ringId) { mutableStateOf<JSONObject?>(null) }
    var publicUrl by remember(ringId) { mutableStateOf("") }
    var privateUrl by remember(ringId) { mutableStateOf("") }
    var key by remember(ringId) { mutableStateOf("") }
    var expiry by remember { mutableStateOf<Long?>(604800L) }
    var readyUrl by remember { mutableStateOf<String?>(null) }
    var readyOnline by remember { mutableStateOf(true) }
    var busy by remember { mutableStateOf(true) }
    var error by remember { mutableStateOf<String?>(null) }

    suspend fun request(method: String, suffix: String = "", payload: JSONObject? = null): String =
        withContext(Dispatchers.IO) {
            context.bring.moon.ringJobsApi(ringId, method, "/shares$suffix", payload?.toString())
        }

    suspend fun reload() {
        val data = JSONObject(request("GET"))
        current = data
        publicUrl = if (data.isNull("public_url")) "" else data.getString("public_url")
        privateUrl = if (data.isNull("private_url")) "" else data.getString("private_url")
    }

    fun run(action: suspend () -> Unit) {
        busy = true
        error = null
        scope.launch {
            try { action() }
            catch (e: Exception) { error = e.message ?: "Sharing is unavailable." }
            finally { busy = false }
        }
    }

    fun copy(url: String) {
        context.getSystemService(ClipboardManager::class.java)
            ?.setPrimaryClip(ClipData.newPlainText("B-Ring share", url))
    }

    LaunchedEffect(ringId) {
        try { reload() }
        catch (e: Exception) { error = e.message ?: "Sharing is unavailable." }
        finally { busy = false }
    }

    val configured = current?.isNull("public_url") == false
    val manage = path == null || !configured
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(if (manage) "Sharing" else "Share ${path.substringAfterLast('/')}") },
        text = {
            Column(
                Modifier.verticalScroll(rememberScrollState()),
                verticalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                error?.let { Text(it) }
                if (current == null && busy) Text("Checking sharing…")
                if (current != null && manage) {
                    if (configured) {
                        Text(if (current?.optBoolean("online") == true) "Share service connected" else "Share service unavailable")
                    }
                    OutlinedTextField(publicUrl, { publicUrl = it }, label = { Text("Public address") }, singleLine = true)
                    OutlinedTextField(privateUrl, { privateUrl = it }, label = { Text("Private registration address") }, singleLine = true)
                    OutlinedTextField(key, { key = it }, label = { Text("Registration key") }, singleLine = true,
                        visualTransformation = PasswordVisualTransformation())
                    TextButton(enabled = !busy && key.isNotBlank(), onClick = {
                        run {
                            request("PUT", "/config", JSONObject()
                                .put("public_url", publicUrl.trim()).put("private_url", privateUrl.trim()).put("key", key.trim()))
                            key = ""
                            reload()
                        }
                    }) { Text("Save settings") }
                    val entries = current?.optJSONArray("shares")
                    for (i in 0 until (entries?.length() ?: 0)) {
                        val item = entries!!.getJSONObject(i)
                        val until = item.optLong("expires_at", Long.MAX_VALUE / 1000)
                        val revoked = item.optBoolean("revoked")
                        val expired = until <= System.currentTimeMillis() / 1000
                        Text("${item.getString("path")} · ${item.optInt("file_count")} files")
                        if (revoked || expired) {
                            Text(if (revoked) "Revoked" else "Expired")
                        } else {
                            Row {
                                TextButton(onClick = { copy(item.getString("url")) }) { Text("Copy link") }
                                TextButton(onClick = {
                                    try {
                                        context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(item.getString("url"))))
                                    } catch (_: android.content.ActivityNotFoundException) {
                                        error = "No browser is available."
                                    }
                                }) { Text("Open") }
                                TextButton(enabled = !busy, onClick = {
                                    run { request("DELETE", "/${item.getLong("id")}"); reload() }
                                }) { Text("Revoke") }
                            }
                        }
                    }
                } else if (!manage && readyUrl == null) {
                    for ((label, seconds) in listOf("1 day" to 86400L, "7 days" to 604800L,
                        "30 days" to 2592000L, "Never expires" to null)) {
                        Row(verticalAlignment = Alignment.CenterVertically) {
                            RadioButton(selected = expiry == seconds, onClick = { expiry = seconds })
                            Text(label)
                        }
                    }
                }
                readyUrl?.let { link ->
                    if (!readyOnline) Text("Link saved. It will work once the Ring reconnects to the share service.")
                    OutlinedTextField(link, {}, modifier = Modifier.fillMaxWidth(), readOnly = true,
                        label = { Text("Share link") })
                }
            }
        },
        confirmButton = {
            val url = readyUrl
            if (url != null) {
                TextButton(onClick = { copy(url) }) { Text("Copy link") }
            } else if (!manage) {
                TextButton(enabled = !busy, onClick = {
                    run {
                        val response = JSONObject(request("POST", "", JSONObject()
                            .put("path", path).put("file_id", fileId ?: JSONObject.NULL)
                            .put("valid_for_seconds", expiry ?: JSONObject.NULL)))
                        readyOnline = response.optBoolean("online")
                        readyUrl = response.getString("url")
                    }
                }) { Text("Create link") }
            }
        },
        dismissButton = { TextButton(onClick = onDismiss) { Text("Close") } },
    )
}
