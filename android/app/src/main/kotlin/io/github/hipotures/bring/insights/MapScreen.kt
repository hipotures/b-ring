package io.github.hipotures.bring.insights

import android.annotation.SuppressLint
import android.graphics.Canvas
import android.graphics.Paint
import android.view.MotionEvent
import androidx.compose.foundation.layout.Arrangement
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
/** The files below the map: a tapped group, or a picked area ([picked]). */
private class Spot(val ids: LongArray, val files: List<Entry>?, val picked: Boolean)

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

    fun openIds(ids: LongArray, picked: Boolean = false) {
        spot = Spot(ids, null, picked)
        if (ids.isEmpty()) {
            spot = Spot(ids, emptyList(), picked)
            return
        }
        scope.launch {
            val entries = RingMeta.entries(context, ringId, ids.copyOf(min(ids.size, LIST_MAX)))
            if (spot?.ids !== ids) return@launch
            if (!picked && ids.size == 1 && entries.size == 1) {
                spot = null
                onOpen(longArrayOf(entries[0].id), entries[0].id)
            } else {
                spot = Spot(ids, entries, picked)
            }
        }
    }
    // After a change files may have left the map (Trash, hidden).
    val done: () -> Unit = {
        spot = null
        scope.launch { RingMeta.points(context, ringId)?.let { data = it } }
    }
    val s = spot
    if (askTag && s != null) {
        TagDialog(
            title = "Tag ${nf.format(s.ids.size)} ${if (s.ids.size == 1) "file" else "files"}",
            known = knownTags,
            onTag = { tag -> askTag = false; onTag(s.ids.toList(), tag, done) },
            onDismiss = { askTag = false },
        )
    }
    if (askTrash && s != null) {
        ConfirmDialog(
            title = "Move ${nf.format(s.ids.size)} files to the Trash?",
            text = null,
            action = "Move to Trash",
            onConfirm = { askTrash = false; onTag(s.ids.toList(), TRASH_TAG, done) },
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
                    )
                }
                spot?.let { sp ->
                    val total = sp.ids.size
                    val files = sp.files
                    HorizontalDivider(thickness = TmDimens.bw2, color = Tm.colors.line2)
                    Column(Modifier.fillMaxWidth().fillMaxHeight(0.45f).padding(horizontal = TmDimens.space4)) {
                        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                            Column(Modifier.weight(1f)) {
                                Text(if (sp.picked) "Picked" else "In this place", style = MaterialTheme.typography.titleSmall, color = Tm.colors.text)
                                Text(
                                    if (files != null && files.size < min(total, LIST_MAX)) "${nf.format(files.size)} of ${nf.format(total)} on this device" else nf.format(total),
                                    style = Tm.text.numeric,
                                    color = Tm.colors.text2,
                                )
                            }
                            TextButton(onClick = { spot = null }) { Text("Close") }
                        }
                        if (total > 0) {
                            Row(
                                Modifier.fillMaxWidth().padding(bottom = TmDimens.space2),
                                horizontalArrangement = Arrangement.spacedBy(TmDimens.space2),
                            ) {
                                if (showTags) SharpButton("Tag…", { askTag = true })
                                SharpButton("Hide", { onTag(sp.ids.toList(), HIDDEN_TAG, done) })
                                if (showTrash) {
                                    SharpButton("Trash", {
                                        if (context.bring.prefs.asksBeforeTrash(total)) askTrash = true
                                        else onTag(sp.ids.toList(), TRASH_TAG, done)
                                    }, danger = true)
                                }
                            }
                        }
                        if (files == null) {
                            Box(Modifier.fillMaxWidth().padding(TmDimens.space4), contentAlignment = Alignment.Center) { CircularProgressIndicator() }
                        } else if (files.isEmpty() && total > 0) {
                            Text("Not on this device's list", style = MaterialTheme.typography.bodyMedium, color = Tm.colors.text2)
                        } else {
                            val ids = remember(files) { files.map { it.id }.toLongArray() }
                            LazyVerticalGrid(
                                GridCells.Adaptive(88.dp),
                                horizontalArrangement = Arrangement.spacedBy(4.dp),
                                verticalArrangement = Arrangement.spacedBy(4.dp),
                            ) {
                                items(files, key = { it.id }) { e -> FileTile(e) { onOpen(ids, e.id) } }
                            }
                        }
                    }
                }
            }
        }
    }
}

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
        }?.first ?: return false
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
