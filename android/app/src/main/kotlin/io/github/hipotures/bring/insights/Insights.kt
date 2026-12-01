package io.github.hipotures.bring.insights

import android.content.Context
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.size
import androidx.compose.ui.graphics.RectangleShape
import androidx.compose.material3.Icon
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.unit.dp
import coil3.compose.AsyncImage
import io.github.hipotures.bring.bring
import io.github.hipotures.bring.ffi.Entry
import io.github.hipotures.bring.media.RingThumb
import io.github.hipotures.bring.ui.FileIcons
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject
import themechanics.compose.Tm
import themechanics.compose.TmDimens

/** What the Calendar and the Map show: all files, or one kind. */
enum class MetaKind(val label: String, val query: String, val slot: Int) {
    ALL("All", "all", -1),
    PHOTOS("Photos", "image", 0),
    VIDEOS("Videos", "video", 1),
    AUDIO("Audio", "audio", 2),
}

/** Files taken per day: [photos, videos, audio] by "YYYY-MM-DD", days in order. */
class CalendarData(val days: List<Pair<String, IntArray>>, val undated: IntArray) {
    fun count(row: IntArray, kind: MetaKind) = if (kind.slot < 0) row.sum() else row[kind.slot]
}

/** Files with a place, as columns. */
class PointsData(
    val ids: LongArray,
    val lat: DoubleArray,
    val lon: DoubleArray,
    val kind: IntArray,
    /** When taken: seconds of the local capture time read as UTC, [NO_TIME] when not known. */
    val t: LongArray,
)

const val NO_TIME = Long.MIN_VALUE

/** Calls to the Ring's metadata (through the Moon); null when the Ring cannot be reached. */
object RingMeta {
    private suspend fun get(context: Context, ringId: String, path: String): String? = withContext(Dispatchers.IO) {
        runCatching { context.bring.moon.ringJobsApi(ringId, "GET", path, null) }.getOrNull()
    }

    suspend fun calendar(context: Context, ringId: String): CalendarData? {
        val text = get(context, ringId, "/meta/calendar") ?: return null
        return runCatching {
            val o = JSONObject(text)
            val days = o.getJSONArray("days")
            val list = (0 until days.length()).map { i ->
                val d = days.getJSONArray(i)
                d.getString(0) to intArrayOf(d.getInt(1), d.getInt(2), d.getInt(3))
            }
            val u = o.getJSONArray("undated")
            CalendarData(list, intArrayOf(u.getInt(0), u.getInt(1), u.getInt(2)))
        }.getOrNull()
    }

    /** Ring file ids taken on [date], [limit] of them after skipping [offset]. */
    suspend fun day(context: Context, ringId: String, date: String, kind: MetaKind, offset: Int, limit: Int): LongArray? {
        val text = get(context, ringId, "/meta/day?date=$date&kind=${kind.query}&offset=$offset&limit=$limit") ?: return null
        return runCatching {
            val a = JSONArray(text)
            LongArray(a.length()) { a.getLong(it) }
        }.getOrNull()
    }

    suspend fun points(context: Context, ringId: String): PointsData? {
        val text = get(context, ringId, "/meta/points") ?: return null
        return runCatching {
            val o = JSONObject(text)
            val ids = o.getJSONArray("ids")
            val lat = o.getJSONArray("lat")
            val lon = o.getJSONArray("lon")
            val kind = o.getJSONArray("kind")
            val t = o.optJSONArray("t")
            val n = ids.length()
            PointsData(
                LongArray(n) { ids.getLong(it) },
                DoubleArray(n) { lat.getDouble(it) },
                DoubleArray(n) { lon.getDouble(it) },
                IntArray(n) { kind.getInt(it) },
                LongArray(n) { if (t == null || t.isNull(it)) NO_TIME else t.getLong(it) },
            )
        }.getOrNull()
    }

    /** This device's list entries of Ring files, in the order asked; files it does not list are left out. */
    suspend fun entries(context: Context, ringId: String, ids: LongArray): List<Entry> = withContext(Dispatchers.IO) {
        ids.toList().chunked(500).flatMap { part ->
            runCatching { context.bring.moon.entriesByRingFileIds(ringId, part) }.getOrDefault(emptyList())
        }
    }
}

/** A square tile of a file: its thumbnail, or its icon on `sunken`. */
@Composable
fun FileTile(entry: Entry, onClick: () -> Unit) {
    val name = entry.ringPath.substringAfterLast('/')
    Box(
        Modifier
            .aspectRatio(1f)
            .border(TmDimens.bw3, Tm.colors.line3, RectangleShape)
            .background(Tm.colors.sunken)
            .clickable(onClick = onClick),
        contentAlignment = Alignment.Center,
    ) {
        val icon = remember(entry.mime, name) { FileIcons.forFile(entry.mime, name) }
        Icon(icon, name, Modifier.size(24.dp), tint = Tm.colors.text2)
        entry.thumb?.let {
            AsyncImage(RingThumb(entry.ringId, it), null, Modifier.fillMaxSize(), contentScale = ContentScale.Crop)
        }
    }
}
