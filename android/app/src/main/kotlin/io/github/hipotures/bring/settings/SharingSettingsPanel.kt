package io.github.hipotures.bring.settings

import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.input.KeyboardType
import io.github.hipotures.bring.bring
import io.github.hipotures.bring.ffi.SharingSetup
import io.github.hipotures.bring.ui.ErrorLine
import io.github.hipotures.bring.ui.Panel
import io.github.hipotures.bring.ui.SharpButton
import io.github.hipotures.bring.ui.tmFieldColors
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

@Composable
internal fun SharingSettingsPanel() {
    val moon = LocalContext.current.bring.moon
    val scope = rememberCoroutineScope()
    var config by remember { mutableStateOf<SharingSetup?>(null) }
    var address by remember { mutableStateOf("") }
    var busy by remember { mutableStateOf(true) }
    var error by remember { mutableStateOf<String?>(null) }

    LaunchedEffect(moon) {
        try {
            val saved = withContext(Dispatchers.IO) { moon.sharingSetup() }
            address = saved.address
            config = saved
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (failure: Exception) {
            error = failure.message
        } finally {
            busy = false
        }
    }

    Panel(title = "Sharing") {
        OutlinedTextField(
            value = address,
            onValueChange = { address = it },
            modifier = Modifier.fillMaxWidth(),
            enabled = !busy,
            singleLine = true,
            label = { Text("Sharing service address") },
            keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Uri),
            colors = tmFieldColors(),
        )
        val saved = config
        Text(
            when {
                busy -> "Connecting to the share service…"
                saved != null && saved.address.isNotBlank() ->
                    "${saved.applied} of ${saved.total} paired Rings configured. Offline Rings update when they reconnect."
                else -> "This address applies to all paired Rings."
            },
            style = MaterialTheme.typography.bodySmall,
        )
        error?.let { ErrorLine(it) }
        SharpButton(
            text = "Save",
            primary = true,
            enabled = !busy && address.isNotBlank(),
            onClick = {
                busy = true
                error = null
                scope.launch {
                    try {
                        val saved = withContext(Dispatchers.IO) { moon.setSharingSetup(address.trim()) }
                        config = saved
                        address = saved.address
                    } catch (cancelled: CancellationException) {
                        throw cancelled
                    } catch (failure: Exception) {
                        error = failure.message
                    } finally {
                        busy = false
                    }
                }
            },
        )
    }
}
