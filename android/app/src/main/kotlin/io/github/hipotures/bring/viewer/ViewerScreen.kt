package io.github.hipotures.bring.viewer

import io.github.hipotures.bring.ui.TagChip
import io.github.hipotures.bring.ui.learnTagColors
import io.github.hipotures.bring.ui.TagDialog
import io.github.hipotures.bring.ui.mark
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.widthIn
import androidx.compose.runtime.produceState
import androidx.compose.runtime.mutableIntStateOf
import android.content.ActivityNotFoundException
import android.content.Context
import android.content.Intent
import android.webkit.MimeTypeMap
import androidx.compose.foundation.background
import androidx.compose.material3.Icon
import androidx.compose.material.icons.outlined.KeyboardArrowUp
import androidx.compose.material.icons.outlined.KeyboardArrowDown
import androidx.compose.material.icons.Icons
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.activity.compose.BackHandler
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.material3.Text
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.HorizontalDivider
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.calculatePan
import androidx.compose.foundation.gestures.calculateZoom
import androidx.compose.foundation.layout.BoxScope
import androidx.compose.foundation.pager.HorizontalPager
import androidx.compose.foundation.pager.rememberPagerState
import androidx.compose.material.icons.automirrored.outlined.KeyboardArrowLeft
import androidx.compose.material.icons.automirrored.outlined.KeyboardArrowRight
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.input.pointer.positionChanged
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.unit.IntSize
import androidx.core.content.FileProvider
import androidx.core.net.toUri
import coil3.compose.AsyncImage
import io.github.hipotures.bring.FileSources
import io.github.hipotures.bring.bring
import io.github.hipotures.bring.describe
import io.github.hipotures.bring.ffi.Entry
import io.github.hipotures.bring.formatBytes
import io.github.hipotures.bring.formatMtime
import io.github.hipotures.bring.media.MediaKind
import io.github.hipotures.bring.media.RingImage
import io.github.hipotures.bring.media.extensionOf
import io.github.hipotures.bring.media.kindOf
import io.github.hipotures.bring.sync.RouteStatus
import io.github.hipotures.bring.ui.BadgeChip
import io.github.hipotures.bring.ui.ErrorLine
import io.github.hipotures.bring.ui.KeyValue
import io.github.hipotures.bring.ui.SharpButton
import io.github.hipotures.bring.ui.ConfirmDialog
import io.github.hipotures.bring.ui.badgesFor
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import themechanics.compose.Tm
import themechanics.compose.TmDimens
import java.io.File

/**
 * The files of a folder, one at a time, from [start]: swipe, tap near an edge or use the arrows
 * for the next / previous one. Swiping is off while a picture is zoomed in (the arrows still go).
 */
@Composable
fun ViewerPager(
    ids: List<Long>,
    start: Int,
    route: RouteStatus,
    uploading: String? = null,
    showTags: Boolean = true,
    showTrash: Boolean = true,
    /** A file into the Trash (true) or out of it; the callback runs when it is done. */
    onTrash: (files: List<Entry>, add: Boolean, done: () -> Unit) -> Unit = { _, _, _ -> },
) {
    val pager = rememberPagerState(initialPage = start.coerceIn(0, (ids.size - 1).coerceAtLeast(0))) { ids.size }
    val scope = rememberCoroutineScope()
    var zoomed by remember { mutableStateOf(false) }
    LaunchedEffect(pager.currentPage) { zoomed = false }
    HorizontalPager(
        pager,
        Modifier.fillMaxSize(),
        userScrollEnabled = !zoomed,
        key = { ids[it] },
    ) { page ->
        val active = page == pager.currentPage
        ViewerScreen(
            ids[page],
            route,
            uploading,
            active = active,
            hasPrev = page > 0,
            hasNext = page < ids.size - 1,
            onStep = { d -> scope.launch { pager.animateScrollToPage((page + d).coerceIn(0, ids.size - 1)) } },
            onZoomed = { if (active) zoomed = it },
            showTags = showTags,
            showTrash = showTrash,
            onTrash = onTrash,
        )
    }
}

/** One file: media fills the screen, a compact info bar below. */
@Composable
fun ViewerScreen(
    entryId: Long,
    route: RouteStatus,
    uploading: String? = null,
    /** On screen (a page next to it is not: its zoom goes back to the whole picture). */
    active: Boolean = true,
    hasPrev: Boolean = false,
    hasNext: Boolean = false,
    /** Go to the previous (-1) or next (+1) file. */
    onStep: ((Int) -> Unit)? = null,
    onZoomed: (Boolean) -> Unit = {},
    showTags: Boolean = true,
    showTrash: Boolean = true,
    onTrash: (files: List<Entry>, add: Boolean, done: () -> Unit) -> Unit = { _, _, _ -> },
) {
    val context = LocalContext.current
    var entry by remember { mutableStateOf<Entry?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    // Bumped after a change to the file (its tags) to read it again.
    var version by remember { mutableIntStateOf(0) }
    LaunchedEffect(entryId, version) {
        try {
            entry = withContext(Dispatchers.IO) { context.bring.moon.entry(entryId) }
        } catch (e: Exception) {
            error = e.describe()
        }
    }
    val e = entry
    if (e == null) {
        error?.let { Box(Modifier.padding(TmDimens.panelPad)) { ErrorLine(it) } }
        return
    }
    val name = e.ringPath.substringAfterLast('/')
    val kind = remember(e) { kindOf(e.mime, name) }
    val local = remember(e) { e.localPath?.let(::File)?.takeIf { it.isFile } }
    val playable = local != null || e.remoteFileId != null

    // Media fills the screen; for other files the details are the content.
    val media = playable && kind != MediaKind.OTHER
    var details by rememberSaveable(e.ringPath) { mutableStateOf(!media) }
    // Back closes the details first, then the file.
    BackHandler(enabled = media && details) { details = false }
    Column(Modifier.fillMaxSize()) {
        when {
            kind == MediaKind.IMAGE && playable -> Box(Modifier.weight(1f).fillMaxWidth().clipToBounds().background(Color.Black)) {
                ZoomableImage(
                    local ?: RingImage(e.ringId, e.remoteFileId!!, e.blake3, e.size),
                    active = active,
                    onEdgeTap = { d -> if ((d < 0 && hasPrev) || (d > 0 && hasNext)) onStep?.invoke(d) },
                    onZoomed = onZoomed,
                )
                StepArrows(hasPrev, hasNext, onStep)
            }
            (kind == MediaKind.VIDEO || kind == MediaKind.AUDIO) && playable ->
                Box(Modifier.weight(1f).fillMaxWidth().clipToBounds().background(Color.Black)) { MediaPlayer(e, local) }
            else -> {}
        }
        InfoBar(
            e, name, kind, local, route, media, details, { details = it }, e.ringPath == uploading,
            if (media) Modifier else Modifier.weight(1f),
            onChanged = { version++ },
            showTags = showTags,
            showTrash = showTrash,
            onTrash = { add -> onTrash(listOf(e), add) { version++ } },
        )
    }
}

/** Previous / next arrows at the middle of the sides, above the picture (also when zoomed in). */
@Composable
private fun BoxScope.StepArrows(hasPrev: Boolean, hasNext: Boolean, onStep: ((Int) -> Unit)?) {
    if (onStep == null) return
    @Composable
    fun Arrow(icon: ImageVector, desc: String, align: Alignment, d: Int) = Box(
        Modifier
            .align(align)
            .padding(TmDimens.space2)
            .size(44.dp)
            .background(Color.Black.copy(alpha = 0.45f))
            .clickable { onStep(d) },
        contentAlignment = Alignment.Center,
    ) { Icon(icon, desc, Modifier.size(28.dp), tint = Color.White) }
    if (hasPrev) Arrow(Icons.AutoMirrored.Outlined.KeyboardArrowLeft, "Previous", Alignment.CenterStart, -1)
    if (hasNext) Arrow(Icons.AutoMirrored.Outlined.KeyboardArrowRight, "Next", Alignment.CenterEnd, 1)
}

/**
 * Pinch to zoom, drag to move when zoomed in; double tap zooms in at that point or back out.
 * Not zoomed in, a tap near the left / right edge goes to the previous / next file and a
 * one-finger swipe is left to the pager.
 */
@Composable
private fun ZoomableImage(model: Any, active: Boolean, onEdgeTap: (Int) -> Unit, onZoomed: (Boolean) -> Unit) {
    // The gesture handlers live as long as the picture; they call the latest callbacks.
    val edgeTap by rememberUpdatedState(onEdgeTap)
    val zoomedNow by rememberUpdatedState(onZoomed)
    var scale by remember { mutableFloatStateOf(1f) }
    var offset by remember { mutableStateOf(Offset.Zero) }
    var loading by remember { mutableStateOf(true) }
    var box by remember { mutableStateOf(IntSize.Zero) }
    fun clamp(o: Offset, s: Float): Offset {
        val mx = box.width * (s - 1f) / 2f
        val my = box.height * (s - 1f) / 2f
        return Offset(o.x.coerceIn(-mx, mx), o.y.coerceIn(-my, my))
    }
    fun set(s: Float, o: Offset) {
        scale = s
        offset = if (s == 1f) Offset.Zero else clamp(o, s)
        zoomedNow(s > 1f)
    }
    LaunchedEffect(active) { if (!active) set(1f, Offset.Zero) }
    Box(Modifier.fillMaxSize().onSizeChanged { box = it }, contentAlignment = Alignment.Center) {
        AsyncImage(
            model = model,
            contentDescription = null,
            contentScale = ContentScale.Fit,
            onState = { loading = it is coil3.compose.AsyncImagePainter.State.Loading },
            modifier = Modifier
                .fillMaxSize()
                .pointerInput(Unit) {
                    detectTapGestures(
                        onDoubleTap = { at ->
                            if (scale > 1f) {
                                set(1f, Offset.Zero)
                            } else {
                                // Keep the tapped point under the finger.
                                val c = Offset(size.width / 2f, size.height / 2f)
                                set(DOUBLE_TAP_ZOOM, (at - c) * (1f - DOUBLE_TAP_ZOOM))
                            }
                        },
                        onTap = { at ->
                            if (scale == 1f) {
                                when {
                                    at.x < size.width * EDGE -> edgeTap(-1)
                                    at.x > size.width * (1f - EDGE) -> edgeTap(1)
                                }
                            }
                        },
                    )
                }
                .pointerInput(Unit) {
                    // Two fingers zoom; one finger moves only a zoomed-in picture (else the pager
                    // gets the swipe).
                    awaitEachGesture {
                        awaitFirstDown(requireUnconsumed = false)
                        do {
                            val event = awaitPointerEvent()
                            val fingers = event.changes.count { it.pressed }
                            if (fingers > 1 || scale > 1f) {
                                val s = (scale * event.calculateZoom()).coerceIn(1f, 8f)
                                set(s, offset + event.calculatePan())
                                event.changes.forEach { if (it.positionChanged()) it.consume() }
                            }
                        } while (event.changes.any { it.pressed })
                    }
                }
                .graphicsLayer {
                    scaleX = scale
                    scaleY = scale
                    translationX = offset.x
                    translationY = offset.y
                },
        )
        if (loading) CircularProgressIndicator(color = Tm.colors.accent, trackColor = Tm.colors.line3, strokeCap = StrokeCap.Butt)
    }
}

/** Share of the width at each side where a tap goes to the previous / next file. */
private const val EDGE = 0.2f

/** Zoom of a double tap. */
private const val DOUBLE_TAP_ZOOM = 2.5f

/**
 * Name (one line, cut at the end) and "Open with…"; state, size and date;
 * full paths and hash, selectable and copyable, only when asked for.
 */
@Composable
private fun InfoBar(
    e: Entry,
    name: String,
    kind: MediaKind,
    local: File?,
    route: RouteStatus,
    media: Boolean,
    open: Boolean,
    onOpen: (Boolean) -> Unit,
    uploading: Boolean,
    modifier: Modifier,
    onChanged: () -> Unit,
    showTags: Boolean,
    showTrash: Boolean,
    onTrash: (add: Boolean) -> Unit,
) {
    val c = Tm.colors
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var message by remember { mutableStateOf<String?>(null) }
    var tagging by remember { mutableStateOf(false) }
    var sharing by remember(e.id) { mutableStateOf(false) }
    if (sharing) io.github.hipotures.bring.share.ShareDialog(e.ringId, e.ringPath, e.remoteFileId) { sharing = false }
    var askTrash by remember { mutableStateOf(false) }
    if (askTrash) {
        ConfirmDialog(
            title = "Move $name to the Trash?",
            text = null,
            action = "Move to Trash",
            onConfirm = {
                askTrash = false
                onTrash(true)
            },
            onDismiss = { askTrash = false },
        )
    }
    fun tag(name: String, add: Boolean) {
        scope.launch {
            message = try {
                withContext(Dispatchers.IO) { context.bring.moon.tagEntriesFor(e.ringId, listOf(e.id), name, add) }
                onChanged()
                null
            } catch (ex: Exception) {
                ex.describe()
            }
        }
    }
    if (tagging) {
        val known by produceState(emptyList<String>()) {
            value = withContext(Dispatchers.IO) {
                runCatching { context.bring.moon.tagColorsFor(e.ringId) }.getOrNull()?.let { learnTagColors(it) }
                runCatching { context.bring.moon.tagsFor(e.ringId).map { it.value } }.getOrDefault(emptyList())
            }
        }
        TagDialog(
            title = "Tag $name",
            known = known.filter { k -> e.tags.none { it.name.equals(k, ignoreCase = true) } },
            onTag = {
                tagging = false
                tag(it, true)
            },
            onDismiss = { tagging = false },
        )
    }
    Column(modifier.fillMaxWidth().background(c.surface)) {
        HorizontalDivider(thickness = TmDimens.bw2, color = c.line2)
        Row(
            Modifier
                .fillMaxWidth()
                .heightIn(min = 48.dp)
                .padding(start = TmDimens.regionPad, end = TmDimens.space3, top = TmDimens.space1),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(TmDimens.space2),
        ) {
            Text(
                name,
                style = MaterialTheme.typography.titleSmall,
                color = c.text,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f),
            )
        }
        Row(
            Modifier
                .fillMaxWidth()
                // The whole line toggles the details; the chevron shows which way.
                .clickable(enabled = media) { onOpen(!open) }
                .heightIn(min = 48.dp)
                .padding(start = TmDimens.regionPad, end = if (media) 0.dp else TmDimens.space3),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(TmDimens.space2),
        ) {
            Text(
                "${formatBytes(e.size)} · ${formatMtime(e.mtimeNs)}",
                style = Tm.text.numeric,
                color = c.text2,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            // The state on the size line, so the name above stays whole.
            Spacer(Modifier.weight(1f, fill = true))
            badgesFor(e.state, e.uploadPending, e.lastError, e.suppressed, uploading).forEach { BadgeChip(it) }
            if (e.trashed && showTrash) BadgeChip(io.github.hipotures.bring.ui.Badge.TRASHED)
            if (media) {
                Box(Modifier.size(48.dp), contentAlignment = Alignment.Center) {
                    Icon(
                        if (open) Icons.Outlined.KeyboardArrowDown else Icons.Outlined.KeyboardArrowUp,
                        contentDescription = if (open) "Hide details" else "Show details",
                        tint = c.link,
                        modifier = Modifier.size(TmDimens.iconLg),
                    )
                }
            }
        }
        if (open) {
            HorizontalDivider(thickness = TmDimens.bw3, color = c.line3)
            SelectionContainer(
                Modifier
                    .then(if (media) Modifier.heightIn(max = 320.dp) else Modifier.weight(1f))
                    .verticalScroll(rememberScrollState()),
            ) {
                Column(
                    Modifier.padding(horizontal = TmDimens.regionPad, vertical = TmDimens.space3),
                    verticalArrangement = Arrangement.spacedBy(TmDimens.space2),
                ) {
                    // What can be done with the file, in one row; below it only facts.
                    val fileId = e.remoteFileId
                    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(TmDimens.space2)) {
                        val wide = Modifier.weight(1f)
                        if (fileId != null && !e.trashed) SharpButton("Share", onClick = { sharing = true }, modifier = wide)
                        if (fileId != null && showTags) SharpButton("Tag…", onClick = { tagging = true }, modifier = wide)
                        if (fileId != null && showTrash) {
                            if (e.trashed) {
                                SharpButton("Restore", onClick = { onTrash(false) }, modifier = wide)
                            } else {
                                SharpButton("Trash", danger = true, modifier = wide, onClick = {
                                    if (context.bring.prefs.asksBeforeTrash(1)) askTrash = true else onTrash(true)
                                })
                            }
                        }
                        if (local != null) {
                            SharpButton("Open with…", onClick = { message = openLocal(context, local, e.mime) }, modifier = wide)
                        } else if (fileId != null && route == RouteStatus.WAN && kind != MediaKind.IMAGE) {
                            // External players cannot pin the LAN certificate (§3.1).
                            SharpButton("External player", modifier = wide, onClick = {
                                scope.launch {
                                    message = try {
                                        val url = withContext(Dispatchers.IO) { context.bring.moon.streamUrlFor(e.ringId, fileId) }
                                        openUrl(context, url, e.mime)
                                    } catch (ex: Exception) {
                                        ex.describe()
                                    }
                                }
                            })
                        }
                    }
                    e.title?.let { KeyValue("Title", it, copy = true) }
                    e.description?.let { KeyValue("Description", it, copy = true) }
                    KeyValue("On the Ring", e.ringPath, copy = true)
                    KeyValue("On this device", e.localPath ?: "—", copy = e.localPath != null)
                    KeyValue("Size", "${formatBytes(e.size)} (${e.size} B)")
                    KeyValue("Modified", formatMtime(e.mtimeNs))
                    KeyValue("Type", e.mime ?: extensionOf(name).ifEmpty { "?" })
                    e.source?.let { s ->
                        val label = FileSources.label(s)
                        KeyValue("Source", if (label == s) s else "$label · $s", copy = true)
                    }
                    if (fileId != null && showTags && e.tags.isNotEmpty()) {
                        Labeled("Tags") {
                            e.tags.forEach { t -> TagChip(t.name, mark = t.via.mark(), onRemove = { tag(t.name, false) }) }
                        }
                    }
                    e.blake3?.let { KeyValue("BLAKE3", it, copy = true) }
                    e.lastError?.let { KeyValue("Error", it) }
                    if (e.suppressed) KeyValue("Note", "Held: removed on the Ring, never uploaded again")
                    if (fileId != null) FileMetadata(e.ringId, fileId)
                }
            }
        }
        message?.let { Box(Modifier.padding(horizontal = TmDimens.regionPad, vertical = TmDimens.space2)) { ErrorLine(it) } }
    }
}

/** A label and chips, lined up like [KeyValue]. */
@Composable
private fun Labeled(label: String, content: @Composable () -> Unit) {
    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.Top) {
        Text(
            label,
            style = MaterialTheme.typography.labelMedium,
            color = Tm.colors.text2,
            modifier = Modifier.widthIn(min = 104.dp).padding(end = TmDimens.space3, top = TmDimens.space1_5),
        )
        FlowRow(
            Modifier.weight(1f),
            horizontalArrangement = Arrangement.spacedBy(TmDimens.space1_5),
            verticalArrangement = Arrangement.spacedBy(TmDimens.space1_5),
        ) { content() }
    }
}

private fun mimeFor(mime: String?, file: File): String =
    mime ?: MimeTypeMap.getSingleton().getMimeTypeFromExtension(file.extension.lowercase()) ?: "*/*"

/** ACTION_VIEW through the FileProvider; returns an error line or null. */
private fun openLocal(context: Context, file: File, mime: String?): String? {
    val uri = FileProvider.getUriForFile(context, "${context.packageName}.files", file)
    val intent = Intent(Intent.ACTION_VIEW)
        .setDataAndType(uri, mimeFor(mime, file))
        .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
    return launch(context, Intent.createChooser(intent, null))
}

private fun openUrl(context: Context, url: String, mime: String?): String? =
    launch(context, Intent(Intent.ACTION_VIEW).setDataAndType(url.toUri(), mime ?: "video/*"))

private fun launch(context: Context, intent: Intent): String? = try {
    context.startActivity(intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
    null
} catch (_: ActivityNotFoundException) {
    "No app can open this file"
}
