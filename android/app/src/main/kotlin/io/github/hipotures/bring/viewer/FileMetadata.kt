package io.github.hipotures.bring.viewer

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import io.github.hipotures.bring.bring
import io.github.hipotures.bring.ui.KeyValue
import themechanics.compose.Tm
import themechanics.compose.TmDimens
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject

/** XMP properties inside a picture, by local name (Subdicta's first). */
private val XMP_LABEL = mapOf(
    "Dictation" to "Note", "DictationLanguage" to "Note language", "SourceAppLabel" to "App",
    "SourceApp" to "App package", "OcrText" to "Text on screen", "OcrEngine" to "OCR engine",
    "CapturedAt" to "Captured", "OriginalSize" to "Original size", "Crop" to "Crop", "CropRect" to "Crop area",
    "ScrollFrames" to "Screens", "Format" to "Format", "Quality" to "Quality", "Version" to "Subdicta version",
    "CreateDate" to "Created", "CreatorTool" to "Creator tool",
)
private val XMP_ORDER = listOf("Dictation", "SourceAppLabel")

internal data class FileMeta(val xmp: List<Pair<String, String>>, val all: List<Pair<String, String>>)

private fun JSONArray?.pairs(): List<Pair<String, String>> =
    if (this == null) emptyList() else (0 until length()).map { getJSONObject(it).let { o -> o.getString("name") to o.getString("value") } }

internal fun parseFileMeta(text: String): FileMeta {
    val o = JSONObject(text)
    return FileMeta(o.optJSONArray("xmp").pairs(), o.optJSONArray("all").pairs())
}

private fun local(name: String) = name.substringAfterLast(':')

/** What the file itself says (its XMP, then its Exif), read on the Ring. */
@Composable
internal fun FileMetadata(ringId: String, fileId: Long) {
    val context = LocalContext.current
    val meta by produceState<FileMeta?>(null, ringId, fileId) {
        value = withContext(Dispatchers.IO) {
            runCatching { context.bring.moon.ringJobsApi(ringId, "GET", "/files/$fileId/meta", null) }
                .getOrNull()?.let { runCatching { parseFileMeta(it) }.getOrNull() }
        }
    }
    val m = meta ?: return
    if (m.xmp.isEmpty() && m.all.isEmpty()) return
    Text(
        "METADATA",
        style = MaterialTheme.typography.labelMedium,
        color = Tm.colors.text3,
        modifier = Modifier.padding(top = TmDimens.space3),
    )
    val xmp = m.xmp.sortedBy { (n, _) -> XMP_ORDER.indexOf(local(n)).let { if (it < 0) XMP_ORDER.size else it } }
    var opened by remember(fileId) { mutableStateOf(emptySet<String>()) }
    xmp.forEach { (n, v) ->
        val label = XMP_LABEL[local(n)] ?: n
        val long = local(n) in setOf("Dictation", "OcrText") && v.length > 120
        if (long && n !in opened) {
            KeyValue(label, v.take(120).trimEnd() + "…")
            Text(
                "› ${v.length} chars",
                style = MaterialTheme.typography.labelMedium,
                color = Tm.colors.link,
                modifier = Modifier.clickable { opened = opened + n }.padding(vertical = TmDimens.space1),
            )
        } else {
            KeyValue(label, v, copy = local(n) in setOf("Dictation", "OcrText"))
        }
    }
    m.all.forEach { (n, v) -> KeyValue(n, v) }
}
