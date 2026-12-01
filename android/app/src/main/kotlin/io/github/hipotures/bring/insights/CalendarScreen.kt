package io.github.hipotures.bring.insights

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.lerp
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.TextMeasurer
import androidx.compose.ui.text.drawText
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.unit.dp
import io.github.hipotures.bring.ffi.Entry
import io.github.hipotures.bring.ui.ErrorLine
import io.github.hipotures.bring.ui.Segmented
import themechanics.compose.Tm
import themechanics.compose.TmDimens
import java.text.NumberFormat
import java.time.LocalDate
import java.time.format.DateTimeFormatter
import java.time.format.FormatStyle
import java.time.format.TextStyle
import java.util.Locale

private const val COLS = 4 // months per row
private const val TILE_COLS = 4 // files per row of a day

/**
 * Files taken per day: a year is twelve small months (Monday first), each day
 * shaded by how many files were taken then. A day opens its files below its year.
 */
@Composable
fun CalendarScreen(ringId: String, onOpen: (ids: LongArray, id: Long) -> Unit) {
    val context = LocalContext.current
    var kind by rememberSaveable { mutableStateOf(MetaKind.ALL) }
    var data by remember(ringId) { mutableStateOf<CalendarData?>(null) }
    var failed by remember(ringId) { mutableStateOf(false) }
    var day by rememberSaveable(ringId) { mutableStateOf<String?>(null) }
    // The open day's files, a page at a time: key "date/kind", files, ids asked so far, all asked.
    var files by remember(ringId) { mutableStateOf<DayFiles?>(null) }
    val list = rememberLazyListState()
    LaunchedEffect(ringId) {
        val d = RingMeta.calendar(context, ringId)
        data = d
        failed = d == null
    }
    val nearEnd by remember {
        derivedStateOf {
            val info = list.layoutInfo
            (info.visibleItemsInfo.lastOrNull()?.index ?: 0) >= info.totalItemsCount - 4
        }
    }
    LaunchedEffect(ringId, day, kind, nearEnd, files) {
        val d = day ?: return@LaunchedEffect
        val key = "$d/$kind"
        val have = files?.takeIf { it.key == key }
        if (have != null && (have.done || !nearEnd)) return@LaunchedEffect
        if (have == null) files = null
        val offset = have?.offset ?: 0
        val ids = RingMeta.day(context, ringId, d, kind, offset, DAY_PAGE) ?: LongArray(0)
        val more = RingMeta.entries(context, ringId, ids)
        files = DayFiles(key, (have?.files ?: emptyList()) + more, offset + ids.size, ids.size != DAY_PAGE)
    }
    val nf = remember { NumberFormat.getIntegerInstance() }
    Column(Modifier.fillMaxSize().padding(horizontal = TmDimens.space4)) {
        Spacer(Modifier.height(TmDimens.space3))
        Segmented(MetaKind.entries, kind, { kind = it; day = null }, { it.label })
        val d = data
        when {
            failed -> Box(Modifier.padding(vertical = TmDimens.space4)) { ErrorLine("The Ring cannot be reached") }
            d == null -> Box(Modifier.fillMaxWidth().padding(TmDimens.space8), contentAlignment = Alignment.Center) {
                CircularProgressIndicator()
            }
            else -> {
                val byDay = remember(d, kind) {
                    d.days.mapNotNull { (date, row) -> d.count(row, kind).takeIf { it > 0 }?.let { date to it } }.toMap()
                }
                val undated = if (kind.slot < 0) d.undated.sum() else d.undated[kind.slot]
                val levels = remember(byDay) {
                    val sorted = byDay.values.sorted()
                    listOf(0.25, 0.5, 0.75).map { f -> sorted.getOrElse((f * (sorted.size - 1)).toInt()) { 0 } }
                }
                val years = remember(byDay) { byDay.keys.map { it.take(4).toInt() }.distinct().sortedDescending() }
                Text(
                    "${nf.format(byDay.values.sum())} dated" + if (undated > 0) " · ${nf.format(undated)} without a date" else "",
                    style = Tm.text.numeric,
                    color = Tm.colors.text2,
                    modifier = Modifier.padding(vertical = TmDimens.space2),
                )
                if (years.isEmpty()) {
                    Text("No dated files", style = MaterialTheme.typography.bodyMedium, color = Tm.colors.text2)
                    return@Column
                }
                LazyColumn(Modifier.fillMaxSize(), state = list) {
                    years.forEach { y ->
                        item(key = "y$y") {
                            YearBlock(y, byDay, levels, day) { tapped -> day = if (day == tapped) null else tapped }
                        }
                        val open = day?.takeIf { it.startsWith("$y-") }
                        if (open != null) {
                            val got = files?.takeIf { it.key == "$open/$kind" }
                            item(key = "h$y") { DayHead(open, got, byDay[open] ?: 0) { day = null } }
                            if (got != null) {
                                val loaded = got.files
                                val ids = loaded.map { it.id }.toLongArray()
                                items(loaded.chunked(TILE_COLS), key = { "f$y-${it.first().id}" }) { row ->
                                    Row(
                                        Modifier.fillMaxWidth().padding(bottom = 4.dp),
                                        horizontalArrangement = Arrangement.spacedBy(4.dp),
                                    ) {
                                        row.forEach { e -> Box(Modifier.weight(1f)) { FileTile(e) { onOpen(ids, e.id) } } }
                                        repeat(TILE_COLS - row.size) { Spacer(Modifier.weight(1f)) }
                                    }
                                }
                                if (!got.done) item(key = "m$y") {
                                    Box(Modifier.fillMaxWidth().padding(TmDimens.space4), contentAlignment = Alignment.Center) {
                                        CircularProgressIndicator()
                                    }
                                }
                                if (loaded.isEmpty() && got.done) item(key = "e$y") {
                                    Text("Not on this device's list", style = MaterialTheme.typography.bodyMedium, color = Tm.colors.text2)
                                }
                            } else {
                                item(key = "w$y") {
                                    Box(Modifier.fillMaxWidth().padding(TmDimens.space4), contentAlignment = Alignment.Center) {
                                        CircularProgressIndicator()
                                    }
                                }
                            }
                        }
                    }
                    item { Spacer(Modifier.height(TmDimens.space8)) }
                }
            }
        }
    }
}

@Composable
private fun DayHead(date: String, got: DayFiles?, total: Int, onClose: () -> Unit) {
    val title = remember(date) {
        LocalDate.parse(date).format(DateTimeFormatter.ofLocalizedDate(FormatStyle.FULL))
    }
    val nf = remember { NumberFormat.getIntegerInstance() }
    Row(
        Modifier.fillMaxWidth().padding(top = TmDimens.space2, bottom = TmDimens.space2),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Column(Modifier.weight(1f)) {
            Text(title, style = MaterialTheme.typography.titleSmall, color = Tm.colors.text)
            if (got != null) {
                // Asked files this device does not list.
                val missing = got.offset - got.files.size
                Text(
                    if (missing > 0) "${nf.format(total - missing)} of ${nf.format(total)} on this device" else nf.format(total),
                    style = Tm.text.numeric,
                    color = Tm.colors.text2,
                )
            }
        }
        androidx.compose.material3.TextButton(onClick = onClose) { Text("Close") }
    }
}

/** One year: its number and count, then twelve months in rows of [COLS]. */
@Composable
private fun YearBlock(
    year: Int,
    byDay: Map<String, Int>,
    levels: List<Int>,
    selected: String?,
    onDay: (String) -> Unit,
) {
    val c = Tm.colors
    val nf = remember { NumberFormat.getIntegerInstance() }
    val total = remember(byDay, year) { byDay.filterKeys { it.startsWith("$year-") }.values.sum() }
    val measurer = rememberTextMeasurer()
    val monthStyle = Tm.text.eyebrow.copy(color = c.text2)
    val months = remember { (1..12).map { java.time.Month.of(it).getDisplayName(TextStyle.SHORT_STANDALONE, Locale.getDefault()) } }
    Column(Modifier.fillMaxWidth().padding(top = TmDimens.space4)) {
        Row(verticalAlignment = Alignment.Bottom) {
            Text("$year", style = MaterialTheme.typography.titleMedium, color = c.text)
            Spacer(Modifier.padding(start = TmDimens.space2))
            Text(nf.format(total), style = Tm.text.numeric, color = c.text2)
        }
        Spacer(Modifier.height(TmDimens.space2))
        // Layout in px, the same for drawing and for taps.
        val gapDp = 2.dp
        val monthGapDp = 10.dp
        val labelDp = 14.dp
        val rows = 12 / COLS
        androidx.compose.foundation.layout.BoxWithConstraints(Modifier.fillMaxWidth()) {
        val g0 = Grid(maxWidth.value, gapDp.value, monthGapDp.value, labelDp.value)
        Canvas(
            Modifier
                .fillMaxWidth()
                .height((g0.monthH * rows).dp)
                .pointerInput(year, byDay) {
                    detectTapGestures { p ->
                        val g = Grid(size.width.toFloat(), gapDp.toPx(), monthGapDp.toPx(), labelDp.toPx())
                        g.dayAt(year, p)?.let { if (byDay.containsKey(it)) onDay(it) }
                    }
                },
        ) {
            val g = Grid(size.width, gapDp.toPx(), monthGapDp.toPx(), labelDp.toPx())
            for (m in 1..12) {
                val (mx, my) = g.monthOrigin(m)
                drawMonthLabel(measurer, months[m - 1], monthStyle, Offset(mx, my))
                val first = LocalDate.of(year, m, 1)
                val lead = first.dayOfWeek.value - 1
                for (d in 1..first.lengthOfMonth()) {
                    val i = lead + d - 1
                    val x = mx + (i % 7) * (g.cell + g.gap)
                    val y = my + g.label + (i / 7) * (g.cell + g.gap)
                    val date = "%04d-%02d-%02d".format(year, m, d)
                    val n = byDay[date] ?: 0
                    val level = when {
                        n == 0 -> 0
                        n <= levels[0] -> 1
                        n <= levels[1] -> 2
                        n <= levels[2] -> 3
                        else -> 4
                    }
                    val color = if (level == 0) c.sunken else lerp(c.heatLo, c.heatHi, (level - 1) / 3f)
                    drawRoundRect(color, Offset(x, y), Size(g.cell, g.cell), CornerRadius(2f, 2f))
                    if (level == 0) drawRoundRect(c.line3, Offset(x, y), Size(g.cell, g.cell), CornerRadius(2f, 2f), style = Stroke(1f))
                    if (date == selected) drawRoundRect(c.ink, Offset(x - 1.5f, y - 1.5f), Size(g.cell + 3f, g.cell + 3f), style = Stroke(3f))
                }
            }
        }
        }
    }
}

/** Where each month and day sits in a year's canvas of width [w]. */
private class Grid(w: Float, val gap: Float, val monthGap: Float, val label: Float) {
    val monthW = (w - monthGap * (COLS - 1)) / COLS
    val cell = (monthW - gap * 6) / 7
    val monthH = label + 6 * (cell + gap) + monthGap

    fun monthOrigin(m: Int): Pair<Float, Float> {
        val i = m - 1
        return (i % COLS) * (monthW + monthGap) to (i / COLS) * monthH
    }

    fun dayAt(year: Int, p: Offset): String? {
        val col = (p.x / (monthW + monthGap)).toInt()
        val row = (p.y / monthH).toInt()
        if (col !in 0 until COLS || row !in 0 until 12 / COLS) return null
        val m = row * COLS + col + 1
        val (mx, my) = monthOrigin(m)
        val dx = ((p.x - mx) / (cell + gap)).toInt()
        val dy = ((p.y - my - label) / (cell + gap)).toInt()
        if (p.y < my + label || dx !in 0..6 || dy !in 0..5) return null
        val first = LocalDate.of(year, m, 1)
        val d = dy * 7 + dx - (first.dayOfWeek.value - 1) + 1
        if (d < 1 || d > first.lengthOfMonth()) return null
        return "%04d-%02d-%02d".format(year, m, d)
    }
}

private fun androidx.compose.ui.graphics.drawscope.DrawScope.drawMonthLabel(
    measurer: TextMeasurer,
    text: String,
    style: androidx.compose.ui.text.TextStyle,
    at: Offset,
) {
    drawText(measurer, text.uppercase(), at, style)
}

/** Files of the open day loaded so far. */
private class DayFiles(val key: String, val files: List<Entry>, val offset: Int, val done: Boolean)

private const val DAY_PAGE = 300
