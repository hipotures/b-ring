package io.github.hipotures.bring.insights

import android.annotation.SuppressLint
import android.graphics.Canvas
import android.graphics.Paint
import android.view.MotionEvent
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.runtime.derivedStateOf
import androidx.compose.foundation.lazy.grid.rememberLazyGridState
import androidx.compose.foundation.lazy.grid.GridItemSpan
import androidx.compose.foundation.clickable
import androidx.compose.foundation.border
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.LazyVerticalGrid
import androidx.compose.foundation.lazy.grid.items
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.graphics.toArgb
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalLifecycleOwner
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import io.github.hipotures.bring.ffi.Entry
import io.github.hipotures.bring.ui.SharpButton
import io.github.hipotures.bring.ui.ConfirmDialog
import io.github.hipotures.bring.ui.TagDialog
import io.github.hipotures.bring.ui.HIDDEN_TAG
import io.github.hipotures.bring.TRASH_TAG
import io.github.hipotures.bring.bring
import io.github.hipotures.bring.ui.ErrorLine
import io.github.hipotures.bring.ui.Segmented
import kotlinx.coroutines.launch
import org.osmdroid.config.Configuration
import org.osmdroid.tileprovider.tilesource.OnlineTileSourceBase
import org.osmdroid.tileprovider.tilesource.TileSourceFactory
import org.osmdroid.util.BoundingBox
import org.osmdroid.util.GeoPoint
import org.osmdroid.util.MapTileIndex
import org.osmdroid.views.CustomZoomButtonsController
import org.osmdroid.views.MapView
import org.osmdroid.views.overlay.CopyrightOverlay
import org.osmdroid.views.overlay.Overlay
import themechanics.compose.Tm
import themechanics.compose.TmDimens
import java.io.File
import java.text.NumberFormat
import kotlin.math.PI
import kotlin.math.abs
import kotlin.math.floor
import kotlin.math.ln
import kotlin.math.log10
import kotlin.math.min
import kotlin.math.pow
import kotlin.math.tan

private const val MAX_ZOOM = 20.0
private const val LIST_MAX = 1000

/** Inverted, then hue turned 180° (water stays blue, parks green), a little dimmer. */
private val DARK_STREETS = android.graphics.ColorMatrixColorFilter(
    android.graphics.ColorMatrix(
        floatArrayOf(-1f, 0f, 0f, 0f, 255f, 0f, -1f, 0f, 0f, 255f, 0f, 0f, -1f, 0f, 255f, 0f, 0f, 0f, 1f, 0f),
    ).apply {
        postConcat(
            android.graphics.ColorMatrix(
                floatArrayOf(
                    -0.574f, 1.43f, 0.144f, 0f, 0f,
                    0.426f, 0.43f, 0.144f, 0f, 0f,
                    0.426f, 1.43f, -0.856f, 0f, 0f,
                    0f, 0f, 0f, 1f, 0f,
                ),
            ),
        )
        postConcat(android.graphics.ColorMatrix().apply { setScale(0.9f, 0.9f, 0.9f, 1f) })
    },
)

private enum class Layer(val label: String) { MAP("Map"), SATELLITE("Satellite") }

private val ESRI = object : OnlineTileSourceBase(
    "EsriWorldImagery", 0, 19, 256, "",
    arrayOf("https://server.arcgisonline.com/ArcGIS/rest/services/World_Imagery/MapServer/tile/"),
    "Imagery © Esri, Maxar, Earthstar Geographics",
) {
    override fun getTileURLString(index: Long) =
        "$baseUrl${MapTileIndex.getZoom(index)}/${MapTileIndex.getY(index)}/${MapTileIndex.getX(index)}"
}

/**
 * Where files were taken: groups with a count that split as the map zooms in,
 * down to single files. A group that cannot split (taken in one spot) lists
 * its files below the map; a single file opens.
 */
/** The files below the map: a tapped group, or a picked area ([picked]); Ring file ids. */
private class Spot(val all: LongArray, val picked: Boolean)

/** Loaded files of the spot's picked dates: [offset] ids asked so far. */
private class SpotFiles(val key: Any, val files: List<Entry>, val offset: Int, val done: Boolean)

/** Dates picked in a spot: a year (or [NO_DATE]), a month 1..12, a day 1..31. */
private data class SpotDates(val y: Int? = null, val m: Int? = null, val d: Int? = null)

private const val NO_DATE = -1
private const val SPOT_PAGE = 300
/** A place with more files than this offers a picker of their dates. */
private const val SPOT_PICK = 300

private fun ymd(t: Long): IntArray {
    val d = java.time.LocalDateTime.ofEpochSecond(t, 0, java.time.ZoneOffset.UTC)
    return intArrayOf(d.year, d.monthValue, d.dayOfMonth)
}

@Composable
fun MapScreen(
    ringId: String,
    onOpen: (ids: LongArray, id: Long) -> Unit,
    showTags: Boolean = true,
    showTrash: Boolean = true,
    knownTags: List<String> = emptyList(),
    /** [tag] (also Trash or Hidden) on these Ring files; then runs when done. */
    onTag: (ids: List<Long>, tag: String, then: () -> Unit) -> Unit = { _, _, _ -> },
) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var kind by rememberSaveable { mutableStateOf(MetaKind.ALL) }
    var layer by rememberSaveable { mutableStateOf(Layer.MAP) }
    var data by remember(ringId) { mutableStateOf<PointsData?>(null) }
    var failed by remember(ringId) { mutableStateOf(false) }
    var spot by remember(ringId) { mutableStateOf<Spot?>(null) }
    var dates by remember(ringId) { mutableStateOf(SpotDates()) }
    var oldest by rememberSaveable { mutableStateOf(false) }
    var loaded by remember(ringId) { mutableStateOf<SpotFiles?>(null) }
    var picking by remember { mutableStateOf(false) }
    var askTag by remember { mutableStateOf(false) }
    var askTrash by remember { mutableStateOf(false) }
    var view by rememberSaveable(ringId) { mutableStateOf<DoubleArray?>(null) } // lat, lon, zoom
    val groupM = remember { context.bring.prefs.mapGroupM }
    LaunchedEffect(ringId) {
        val d = RingMeta.points(context, ringId)
        data = d
        failed = d == null
    }
    val nf = remember { NumberFormat.getIntegerInstance() }
    val timeOf = remember(data) {
        val d = data
        val m = HashMap<Long, Long>()
        if (d != null) for (i in d.ids.indices) m[d.ids[i]] = d.t[i]
        m
    }
    // The spot's files of the picked dates, in the picked order (no date last).
    val sel = remember(spot, dates, oldest, timeOf) {
        val sp = spot ?: return@remember LongArray(0)
        val (y, m, d) = dates
        val keep = sp.all.filter { id ->
            val t = timeOf[id] ?: NO_TIME
            when {
                y == null -> true
                y == NO_DATE -> t == NO_TIME
                t == NO_TIME -> false
                else -> ymd(t).let { it[0] == y && (m == null || it[1] == m) && (d == null || it[2] == d) }
            }
        }
        keep.sortedWith(compareBy<Long> { (timeOf[it] ?: NO_TIME) == NO_TIME }.thenBy { if (oldest) timeOf[it] ?: 0 else -(timeOf[it] ?: 0) })
            .toLongArray()
    }
    val grid = rememberLazyGridState()
    val nearEnd by remember {
        derivedStateOf {
            val info = grid.layoutInfo
            (info.visibleItemsInfo.lastOrNull()?.index ?: 0) >= info.totalItemsCount - 8
        }
    }
    LaunchedEffect(sel, nearEnd, loaded) {
        if (spot == null) return@LaunchedEffect
        val have = loaded?.takeIf { it.key === sel }
        if (have != null && (have.done || !nearEnd)) return@LaunchedEffect
        val offset = have?.offset ?: 0
        val part = sel.copyOfRange(offset, min(sel.size, offset + SPOT_PAGE))
        val files = if (part.isEmpty()) emptyList() else RingMeta.entries(context, ringId, part)
        if (have == null && !spot!!.picked && sel.size == 1 && files.size == 1) {
            spot = null
            onOpen(longArrayOf(files[0].id), files[0].id)
            return@LaunchedEffect
        }
        loaded = SpotFiles(sel, (have?.files ?: emptyList()) + files, offset + part.size, offset + part.size >= sel.size)
    }

    fun openIds(ids: LongArray, picked: Boolean = false) {
        dates = SpotDates()
        loaded = null
        spot = Spot(ids, picked)
    }
    // After a change files may have left the map (Trash, hidden).
    val done: () -> Unit = {
        spot = null
        scope.launch { RingMeta.points(context, ringId)?.let { data = it } }
    }
    val chosen = sel
    if (askTag && chosen.isNotEmpty()) {
        TagDialog(
            title = "Tag ${nf.format(chosen.size)} ${if (chosen.size == 1) "file" else "files"}",
            known = knownTags,
            onTag = { tag -> askTag = false; onTag(chosen.toList(), tag, done) },
            onDismiss = { askTag = false },
        )
    }
    if (askTrash && chosen.isNotEmpty()) {
        ConfirmDialog(
            title = "Move ${nf.format(chosen.size)} files to the Trash?",
            text = null,
            action = "Move to Trash",
            onConfirm = { askTrash = false; onTag(chosen.toList(), TRASH_TAG, done) },
            onDismiss = { askTrash = false },
        )
    }

    Column(Modifier.fillMaxSize()) {
        Column(Modifier.padding(horizontal = TmDimens.space4, vertical = TmDimens.space3), verticalArrangement = Arrangement.spacedBy(TmDimens.space2)) {
            Segmented(MetaKind.entries, kind, { kind = it; spot = null }, { it.label })
            Row(verticalAlignment = Alignment.CenterVertically) {
                Segmented(Layer.entries, layer, { layer = it }, { it.label }, Modifier.weight(1f))
                Spacer(Modifier.padding(start = TmDimens.space3))
                SharpButton(if (picking) "Drag…" else "Select", { picking = !picking }, primary = picking)
            }
            val d = data
            if (d != null) {
                val n = if (kind.slot < 0) d.ids.size else d.kind.count { it == kind.slot }
                Text("${nf.format(n)} with a place", style = Tm.text.numeric, color = Tm.colors.text2)
            }
        }
        val d = data
        when {
            failed -> Box(Modifier.padding(TmDimens.space4)) { ErrorLine("The Ring cannot be reached") }
            d == null -> Box(Modifier.fillMaxWidth().padding(TmDimens.space8), contentAlignment = Alignment.Center) {
                CircularProgressIndicator()
            }
            else -> {
                // osmdroid draws tiles past its edges (over the bar above) unless clipped.
                Box(Modifier.fillMaxWidth().weight(1f).clipToBounds()) {
                    ClusterMap(
                        d, kind, layer, view, groupM,
                        picking = picking,
                        showArea = spot?.picked == true,
                        onView = { view = it },
                        onGroup = { openIds(it) },
                        onPick = { ids -> picking = false; openIds(ids, picked = true) },
                        onClearArea = { if (spot?.picked == true) spot = null },
                    )
                }
                spot?.let { sp ->
                    val got = loaded?.takeIf { it.key === sel }
                    val files = got?.files
                    val total = sel.size
                    HorizontalDivider(thickness = TmDimens.bw2, color = Tm.colors.line2)
                    Column(Modifier.fillMaxWidth().fillMaxHeight(0.5f).padding(horizontal = TmDimens.space4)) {
                        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                            Column(Modifier.weight(1f)) {
                                Text(if (sp.picked) "Picked" else "In this place", style = MaterialTheme.typography.titleSmall, color = Tm.colors.text)
                                val missing = (got?.offset ?: 0) - (files?.size ?: 0)
                                Text(
                                    if (missing > 0) "${nf.format(total - missing)} of ${nf.format(total)} on this device" else nf.format(total),
                                    style = Tm.text.numeric,
                                    color = Tm.colors.text2,
                                )
                            }
                            if (sp.all.size > 1) {
                                TextButton(onClick = { oldest = !oldest }) { Text(if (oldest) "Oldest first" else "Newest first") }
                            }
                            TextButton(onClick = { spot = null }) { Text("Close") }
                        }
                        if (total > 0) {
                            Row(
                                Modifier.fillMaxWidth().padding(bottom = TmDimens.space2),
                                horizontalArrangement = Arrangement.spacedBy(TmDimens.space2),
                            ) {
                                if (showTags) SharpButton("Tag…", { askTag = true })
                                SharpButton("Hide", { onTag(chosen.toList(), HIDDEN_TAG, done) })
                                if (showTrash) {
                                    SharpButton("Trash", {
                                        if (context.bring.prefs.asksBeforeTrash(total)) askTrash = true
                                        else onTag(chosen.toList(), TRASH_TAG, done)
                                    }, danger = true)
                                }
                            }
                        }
                        LazyVerticalGrid(
                            GridCells.Adaptive(88.dp),
                            state = grid,
                            horizontalArrangement = Arrangement.spacedBy(4.dp),
                            verticalArrangement = Arrangement.spacedBy(4.dp),
                        ) {
                            if (sp.all.size > SPOT_PICK) {
                                item(key = "pick", span = { GridItemSpan(maxLineSpan) }) {
                                    SpotPicker(sp.all, timeOf, dates) { dates = it; loaded = null }
                                }
                            }
                            if (files == null) {
                                item(key = "wait", span = { GridItemSpan(maxLineSpan) }) {
                                    Box(Modifier.fillMaxWidth().padding(TmDimens.space4), contentAlignment = Alignment.Center) { CircularProgressIndicator() }
                                }
                            } else if (files.isEmpty() && total > 0 && got.done) {
                                item(key = "none", span = { GridItemSpan(maxLineSpan) }) {
                                    Text("Not on this device's list", style = MaterialTheme.typography.bodyMedium, color = Tm.colors.text2)
                                }
                            } else {
                                val ids = files.map { it.id }.toLongArray()
                                items(files, key = { it.id }) { e -> FileTile(e) { onOpen(ids, e.id) } }
                            }
                        }
                    }
                }
            }
        }
    }
}

/** Years with twelve month cells (shaded by count), then the picked month's days. */
@Composable
private fun SpotPicker(all: LongArray, timeOf: Map<Long, Long>, dates: SpotDates, onPick: (SpotDates) -> Unit) {
    val byMonth = remember(all) {
        val m = HashMap<Int, Int>()
        for (id in all) {
            val t = timeOf[id] ?: NO_TIME
            val k = if (t == NO_TIME) NO_DATE else ymd(t).let { it[0] * 100 + it[1] }
            m[k] = (m[k] ?: 0) + 1
        }
        m
    }
    val none = byMonth[NO_DATE] ?: 0
    val years = remember(byMonth) { byMonth.keys.filter { it != NO_DATE }.map { it / 100 }.distinct().sortedDescending() }
    val levels = remember(byMonth) { quartiles(byMonth.filterKeys { it != NO_DATE }.values) }
    val nf = remember { NumberFormat.getIntegerInstance() }
    Column(Modifier.fillMaxWidth().padding(bottom = TmDimens.space2), verticalArrangement = Arrangement.spacedBy(3.dp)) {
        Row(horizontalArrangement = Arrangement.spacedBy(TmDimens.space2)) {
            SharpButton("All dates", { onPick(SpotDates()) }, primary = dates.y == null)
            if (none > 0) SharpButton("No date · ${nf.format(none)}", { onPick(SpotDates(NO_DATE)) }, primary = dates.y == NO_DATE)
        }
        years.forEach { y ->
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(3.dp)) {
                Text(
                    "$y",
                    style = Tm.text.numeric,
                    color = if (dates.y == y && dates.m == null) Tm.colors.accent else Tm.colors.text2,
                    modifier = Modifier.width(44.dp).clickable { onPick(SpotDates(y)) },
                )
                for (m in 1..12) {
                    val n = byMonth[y * 100 + m] ?: 0
                    val on = dates.y == y && dates.m == m
                    Box(
                        Modifier.weight(1f).height(18.dp)
                            .background(shade(level(n, levels)))
                            .border(if (on) 2.dp else TmDimens.bw1, if (on) Tm.colors.text else Tm.colors.line3)
                            .then(if (n > 0) Modifier.clickable { onPick(if (on) SpotDates(y) else SpotDates(y, m)) } else Modifier),
                    )
                }
            }
        }
        val y = dates.y
        val m = dates.m
        if (y != null && y != NO_DATE && m != null) {
            val byDay = remember(all, y, m) {
                val c = IntArray(32)
                for (id in all) {
                    val t = timeOf[id] ?: NO_TIME
                    if (t == NO_TIME) continue
                    val d = ymd(t)
                    if (d[0] == y && d[1] == m) c[d[2]]++
                }
                c
            }
            val dl = remember(byDay) { quartiles(byDay.filter { it > 0 }) }
            val dim = java.time.YearMonth.of(y, m).lengthOfMonth()
            FlowRow(horizontalArrangement = Arrangement.spacedBy(3.dp), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                for (d in 1..dim) {
                    val n = byDay[d]
                    val on = dates.d == d
                    Box(
                        Modifier.width(30.dp).height(26.dp)
                            .background(shade(level(n, dl)))
                            .border(if (on) 2.dp else TmDimens.bw1, if (on) Tm.colors.text else Tm.colors.line3)
                            .then(if (n > 0) Modifier.clickable { onPick(SpotDates(y, m, if (on) null else d)) } else Modifier),
                        contentAlignment = Alignment.Center,
                    ) { Text("$d", style = Tm.text.numeric, color = Tm.colors.text2) }
                }
            }
        }
    }
}

private fun quartiles(v: Collection<Int>): IntArray {
    val s = v.sorted()
    return IntArray(3) { i -> s.getOrElse((0.25 * (i + 1) * (s.size - 1)).toInt()) { 0 } }
}

private fun level(n: Int, q: IntArray) = when {
    n == 0 -> 0
    n <= q[0] -> 1
    n <= q[1] -> 2
    n <= q[2] -> 3
    else -> 4
}

@Composable
private fun shade(level: Int): androidx.compose.ui.graphics.Color =
    if (level == 0) Tm.colors.sunken else Tm.colors.accent.copy(alpha = 0.25f * level)

@SuppressLint("ClickableViewAccessibility")
@Composable
private fun ClusterMap(
    data: PointsData,
    kind: MetaKind,
    layer: Layer,
    view: DoubleArray?,
    groupM: Int,
    picking: Boolean,
    showArea: Boolean,
    onView: (DoubleArray) -> Unit,
    onGroup: (LongArray) -> Unit,
    onPick: (LongArray) -> Unit,
    onClearArea: () -> Unit,
) {
    val context = LocalContext.current
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    // Markers in the theme's text colour: green would sink into parks and fields.
    val accent = Tm.colors.text.toArgb()
    val onAccent = Tm.colors.surface.toArgb()
    val dark = Tm.colors.isDark
    val density = context.resources.displayMetrics.density
    val map = remember {
        Configuration.getInstance().apply {
            userAgentValue = context.packageName
            osmdroidBasePath = File(context.cacheDir, "osmdroid")
            osmdroidTileCache = File(context.cacheDir, "osmdroid/tiles")
        }
        MapView(context).apply {
            setMultiTouchControls(true)
            zoomController.setVisibility(CustomZoomButtonsController.Visibility.SHOW_AND_FADEOUT)
            maxZoomLevel = MAX_ZOOM
            minZoomLevel = 2.0
            isVerticalMapRepetitionEnabled = false
            setScrollableAreaLimitLatitude(85.0, -85.0, 0)
            overlays.add(CopyrightOverlay(context))
        }
    }
    val overlay = remember(map) { ClusterOverlay(density, accent, onAccent) }
    overlay.onGroup = onGroup
    overlay.onPick = onPick
    overlay.onClearArea = onClearArea
    overlay.picking = picking
    LaunchedEffect(showArea) {
        if (!showArea) overlay.area = null
        map.invalidate()
    }
    overlay.onZoomTo = { box, single ->
        if (single) map.controller.animateTo(box.centerWithDateLine, MAX_ZOOM, 400L)
        else map.zoomToBoundingBox(box.increaseByScale(1.3f), true, (40 * density).toInt(), MAX_ZOOM - 1, 400L)
    }
    LaunchedEffect(data, kind) {
        overlay.setPoints(data, kind, groupM)
        map.invalidate()
    }
    LaunchedEffect(layer, dark) {
        map.setTileSource(if (layer == Layer.SATELLITE) ESRI else TileSourceFactory.MAPNIK)
        // The street map dimmed to a dark theme; satellite stays as it is.
        map.overlayManager.tilesOverlay.setColorFilter(if (dark && layer == Layer.MAP) DARK_STREETS else null)
        map.invalidate()
    }
    DisposableEffect(map) {
        if (!map.overlays.contains(overlay)) map.overlays.add(0, overlay)
        val obs = LifecycleEventObserver { _, e ->
            when (e) {
                Lifecycle.Event.ON_RESUME -> map.onResume()
                Lifecycle.Event.ON_PAUSE -> map.onPause()
                else -> {}
            }
        }
        lifecycle.addObserver(obs)
        map.onResume()
        onDispose {
            lifecycle.removeObserver(obs)
            val c = map.mapCenter
            onView(doubleArrayOf(c.latitude, c.longitude, map.zoomLevelDouble))
            map.onPause()
            map.onDetach()
        }
    }
    AndroidView(
        factory = {
            map.also { m ->
                m.post {
                    if (view != null) {
                        m.controller.setZoom(view[2])
                        m.controller.setCenter(GeoPoint(view[0], view[1]))
                    } else {
                        overlay.bounds()?.let { m.zoomToBoundingBox(it.increaseByScale(1.2f), false, (30 * density).toInt(), 15.0, 0L) }
                            ?: m.controller.setZoom(3.0)
                    }
                }
            }
        },
        modifier = Modifier.fillMaxSize().clipToBounds(),
    )
}

/**
 * Groups the points on a grid of [CELL] dp at each whole zoom level (Web
 * Mercator), and draws a group as a circle with its count.
 */
private class ClusterOverlay(private val density: Float, accent: Int, onAccent: Int) : Overlay() {
    private companion object {
        const val CELL = 56f
    }

    var onGroup: (LongArray) -> Unit = {}
    var onPick: (LongArray) -> Unit = {}
    var onClearArea: () -> Unit = {}
    /** A drag picks an area instead of moving the map. */
    var picking = false
    /** The picked (or being picked) area: north, east, south, west. */
    var area: BoundingBox? = null
    private var dragFrom: GeoPoint? = null
    var onZoomTo: (BoundingBox, Boolean) -> Unit = { _, _ -> }

    private var ids = LongArray(0)
    private var lat = DoubleArray(0)
    private var lon = DoubleArray(0)
    private var mx = DoubleArray(0) // 0..1 Mercator
    private var my = DoubleArray(0)
    private var groupsZoom = -1
    private var groups: List<Group> = emptyList()
    // Spots: points within the set distance of each other, never split.
    private var spotMembers: List<IntArray> = emptyList()
    private var spotLat = DoubleArray(0)
    private var spotLon = DoubleArray(0)
    private var spotMx = DoubleArray(0)
    private var spotMy = DoubleArray(0)

    private class Group(val members: IntArray, val lat: Double, val lon: Double, val spots: Int)

    private val fill = Paint(Paint.ANTI_ALIAS_FLAG).apply { color = accent }
    private val ring = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = onAccent
        style = Paint.Style.STROKE
        strokeWidth = 2f * density
    }
    private val edge = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = accent
        style = Paint.Style.STROKE
        strokeWidth = 1f * density
    }
    private val text = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = onAccent
        textAlign = Paint.Align.CENTER
        textSize = 12f * density
        isFakeBoldText = true
        typeface = android.graphics.Typeface.MONOSPACE
    }
    private val areaFill = Paint().apply { color = accent; alpha = 30 }
    private val areaLine = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = accent
        style = Paint.Style.STROKE
        strokeWidth = 2f * density
        pathEffect = android.graphics.DashPathEffect(floatArrayOf(8f * density, 5f * density), 0f)
    }
    private val pt = android.graphics.Point()
    private val drawn = ArrayList<Pair<Group, FloatArray>>()

    fun setPoints(d: PointsData, kind: MetaKind, groupM: Int) {
        val keep = (0 until d.ids.size).filter { kind.slot < 0 || d.kind[it] == kind.slot }
        ids = LongArray(keep.size) { d.ids[keep[it]] }
        lat = DoubleArray(keep.size) { d.lat[keep[it]] }
        lon = DoubleArray(keep.size) { d.lon[keep[it]] }
        mx = DoubleArray(keep.size) { (lon[it] + 180.0) / 360.0 }
        my = DoubleArray(keep.size) {
            val r = lat[it].coerceIn(-85.0, 85.0) * PI / 180
            (1 - ln(tan(r) + 1 / kotlin.math.cos(r)) / PI) / 2
        }
        spotMembers = spots(groupM.toDouble())
        spotLat = DoubleArray(spotMembers.size) { s -> spotMembers[s].sumOf { lat[it] } / spotMembers[s].size }
        spotLon = DoubleArray(spotMembers.size) { s -> spotMembers[s].sumOf { lon[it] } / spotMembers[s].size }
        spotMx = DoubleArray(spotMembers.size) { s -> spotMembers[s].sumOf { mx[it] } / spotMembers[s].size }
        spotMy = DoubleArray(spotMembers.size) { s -> spotMembers[s].sumOf { my[it] } / spotMembers[s].size }
        groupsZoom = -1
    }

    /** Points within [r] metres of a spot's first point join it (a grid of r-metre cells finds them). */
    private fun spots(r: Double): List<IntArray> {
        if (r <= 0) return ids.indices.map { intArrayOf(it) }
        class S(val x: Double, val y: Double, val members: MutableList<Int>)
        val all = ArrayList<S>()
        val grid = HashMap<Long, MutableList<S>>()
        for (i in ids.indices) {
            val x = lon[i] * 111_320.0 * kotlin.math.cos(lat[i] * PI / 180)
            val y = lat[i] * 110_540.0
            val cx = floor(x / r).toLong()
            val cy = floor(y / r).toLong()
            var hit: S? = null
            loop@ for (dx in -1..1) for (dy in -1..1) {
                for (s in grid[(cx + dx) * 4_000_000_000L + (cy + dy)] ?: continue) {
                    if ((s.x - x) * (s.x - x) + (s.y - y) * (s.y - y) <= r * r) { hit = s; break@loop }
                }
            }
            if (hit != null) { hit.members.add(i); continue }
            val s = S(x, y, mutableListOf(i))
            all.add(s)
            grid.getOrPut(cx * 4_000_000_000L + cy) { ArrayList() }.add(s)
        }
        return all.map { it.members.toIntArray() }
    }

    fun bounds(): BoundingBox? {
        if (ids.isEmpty()) return null
        return BoundingBox(lat.max(), lon.max(), lat.min(), lon.min())
    }

    private fun groupsAt(zoom: Int): List<Group> {
        if (zoom == groupsZoom) return groups
        val cells = 256.0 * 2.0.pow(zoom) / (CELL * density)
        val byCell = HashMap<Long, MutableList<Int>>()
        for (s in spotMembers.indices) {
            val key = floor(spotMx[s] * cells).toLong() * 4_000_000_000L + floor(spotMy[s] * cells).toLong()
            byCell.getOrPut(key) { ArrayList() }.add(s)
        }
        groups = byCell.values.map { ss ->
            val m = ss.flatMap { spotMembers[it].asList() }.toIntArray()
            Group(m, m.sumOf { lat[it] } / m.size, m.sumOf { lon[it] } / m.size, ss.size)
        }
        groupsZoom = zoom
        return groups
    }

    override fun draw(c: Canvas, map: MapView, shadow: Boolean) {
        if (shadow) return
        val proj = map.projection
        val box = map.boundingBox
        val zoom = floor(map.zoomLevelDouble).toInt().coerceAtMost((MAX_ZOOM - 1).toInt())
        drawn.clear()
        area?.let { a ->
            val p1 = proj.toPixels(GeoPoint(a.latNorth, a.lonWest), null)
            val p2 = proj.toPixels(GeoPoint(a.latSouth, a.lonEast), null)
            val rect = android.graphics.RectF(
                min(p1.x, p2.x).toFloat(), min(p1.y, p2.y).toFloat(),
                kotlin.math.max(p1.x, p2.x).toFloat(), kotlin.math.max(p1.y, p2.y).toFloat(),
            )
            c.drawRect(rect, areaFill)
            c.drawRect(rect, areaLine)
        }
        val padLat = (box.latNorth - box.latSouth) * 0.1
        val padLon = (box.lonEast - box.lonWest).let { if (it < 0) it + 360 else it } * 0.1
        for (g in groupsAt(zoom)) {
            if (g.lat < box.latSouth - padLat || g.lat > box.latNorth + padLat) continue
            if (box.lonWest <= box.lonEast && (g.lon < box.lonWest - padLon || g.lon > box.lonEast + padLon)) continue
            proj.toPixels(GeoPoint(g.lat, g.lon), pt)
            val n = g.members.size
            val r = if (n == 1) 7f * density else (13f + min(13f, (log10(n.toFloat()) * 4.5f))) * density
            c.drawCircle(pt.x.toFloat(), pt.y.toFloat(), r, fill)
            c.drawCircle(pt.x.toFloat(), pt.y.toFloat(), r, ring)
            c.drawCircle(pt.x.toFloat(), pt.y.toFloat(), r + 1.5f * density, edge)
            if (n > 1) {
                val label = when {
                    n >= 10_000 -> "${n / 1000}k"
                    n >= 1_000 -> "%.1fk".format(n / 1000f)
                    else -> "$n"
                }
                c.drawText(label, pt.x.toFloat(), pt.y - (text.descent() + text.ascent()) / 2, text)
            }
            drawn.add(g to floatArrayOf(pt.x.toFloat(), pt.y.toFloat(), r))
        }
    }

    /** While [picking], a drag draws the area; on lift its files go to [onPick]. */
    override fun onTouchEvent(e: MotionEvent, map: MapView): Boolean {
        if (!picking && dragFrom == null) return false
        val at = map.projection.fromPixels(e.x.toInt(), e.y.toInt()) as GeoPoint
        when (e.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                dragFrom = at
                area = null
            }
            MotionEvent.ACTION_MOVE -> dragFrom?.let { f ->
                area = BoundingBox(
                    kotlin.math.max(f.latitude, at.latitude), kotlin.math.max(f.longitude, at.longitude),
                    min(f.latitude, at.latitude), min(f.longitude, at.longitude),
                )
            }
            MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> {
                dragFrom = null
                val a = area
                val big = a != null && map.projection.toPixels(GeoPoint(a.latNorth, a.lonWest), null).let { p1 ->
                    val p2 = map.projection.toPixels(GeoPoint(a.latSouth, a.lonEast), null)
                    abs(p1.x - p2.x) > 10 * density && abs(p1.y - p2.y) > 10 * density
                }
                if (e.actionMasked == MotionEvent.ACTION_UP && a != null && big) {
                    val picked = ids.indices.filter {
                        lat[it] <= a.latNorth && lat[it] >= a.latSouth && lon[it] <= a.lonEast && lon[it] >= a.lonWest
                    }
                    onPick(LongArray(picked.size) { ids[picked[it]] })
                } else {
                    area = null
                }
            }
        }
        map.invalidate()
        return true
    }

    override fun onSingleTapConfirmed(e: MotionEvent, map: MapView): Boolean {
        val hit = drawn.lastOrNull { (_, p) ->
            val dx = e.x - p[0]
            val dy = e.y - p[1]
            dx * dx + dy * dy <= (p[2] + 6 * density).let { it * it }
        }?.first
        if (hit == null) {
            // A tap beside the groups lets the picked area go.
            if (area == null) return false
            area = null
            onClearArea()
            map.invalidate()
            return true
        }
        val m = hit.members
        if (m.size == 1) {
            onGroup(longArrayOf(ids[m[0]]))
            return true
        }
        val n = m.maxOf { lat[it] }
        val s = m.minOf { lat[it] }
        val east = m.maxOf { lon[it] }
        val west = m.minOf { lon[it] }
        // All in one spot (or already as close as the map goes): list them.
        val oneSpot = hit.spots == 1 || (abs(n - s) < 2e-5 && abs(east - west) < 2e-5)
        if (oneSpot || map.zoomLevelDouble >= MAX_ZOOM - 1.01) {
            onGroup(LongArray(m.size) { ids[m[it]] })
        } else {
            val box = BoundingBox(n, east, s, west)
            onZoomTo(box, abs(n - s) < 2e-4 && abs(east - west) < 2e-4)
        }
        return true
    }
}
