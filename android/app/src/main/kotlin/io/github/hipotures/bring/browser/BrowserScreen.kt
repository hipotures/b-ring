package io.github.hipotures.bring.browser

import io.github.hipotures.bring.ui.SharpButton
import io.github.hipotures.bring.ui.ConfirmDialog
import io.github.hipotures.bring.ui.ActionIcon
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.Check
import androidx.compose.foundation.combinedClickable
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxScope
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.ArrowBack
import androidx.compose.material.icons.automirrored.outlined.KeyboardArrowRight
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.RectangleShape
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import coil3.compose.AsyncImage
import io.github.hipotures.bring.ffi.Entry
import io.github.hipotures.bring.ffi.EntryState
import io.github.hipotures.bring.formatBytes
import io.github.hipotures.bring.formatMtime
import io.github.hipotures.bring.media.LocalVideoThumb
import io.github.hipotures.bring.media.MediaKind
import io.github.hipotures.bring.media.RingThumb
import io.github.hipotures.bring.media.extensionOf
import io.github.hipotures.bring.media.kindOf
import io.github.hipotures.bring.ui.FileIcons
import io.github.hipotures.bring.ui.NewFolderGlyph
import io.github.hipotures.bring.ui.FolderGlyph
import io.github.hipotures.bring.ui.FullFolderGlyph
import io.github.hipotures.bring.ui.RowDivider
import io.github.hipotures.bring.ui.Segmented
import io.github.hipotures.bring.ui.badgesFor
import io.github.hipotures.bring.ui.TagChip
import io.github.hipotures.bring.ui.TagDialog
import io.github.hipotures.bring.ui.TagGlyph
import themechanics.compose.tmHardShadow
import io.github.hipotures.bring.ffi.TagRule
import io.github.hipotures.bring.itemsCount
import androidx.compose.material3.AlertDialog
import androidx.compose.runtime.produceState
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.SideEffect
import themechanics.compose.Tm
import themechanics.compose.TmDimens
import java.io.File
import androidx.compose.material.icons.outlined.Delete
import androidx.compose.ui.platform.LocalContext
import io.github.hipotures.bring.bring
import io.github.hipotures.bring.ListDensity
import io.github.hipotures.bring.ui.BadgeMark
import io.github.hipotures.bring.ui.BadgeChip
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.hipotures.bring.TagPick
import androidx.compose.runtime.collectAsState

/** Which entries the list shows. */
enum class Filter(val label: String, val state: EntryState?) {
    ALL("All", null),
    LOCAL("Local", EntryState.LOCAL_ONLY),
    SYNCED("Synced", EntryState.SYNCED),
    REMOTE("Remote", EntryState.REMOTE_ONLY),
}

/** Files loaded per request; more follow as the list is scrolled to its end. */
private const val PAGE = 200

@Composable
fun BrowserScreen(
    /** The folder to show, from [onShow]; null until the first answer. */
    browse: Browse?,
    dir: String,
    onDir: (String) -> Unit,
    /** Asks for [dir] with the state filter, the number of files wanted and the tags picked. */
    onShow: (dir: String, state: EntryState?, limit: Int, tags: TagFilter, trash: Boolean) -> Unit,
    onOpen: (Entry) -> Unit,
    header: @Composable () -> Unit,
    /** Ring path of the file being uploaded right now, if any. */
    uploading: String? = null,
    /** Delete the local copies of these synced files (they stay on the Ring). */
    onFreeLocal: (List<Entry>) -> Unit = {},
    /** Custom name of the active Ring, shown as the breadcrumb root. */
    ringName: String = "Ring",
    /** Watched Ring folder paths (`ringFolder`) so empty watched folders stay visible. */
    watchedFolders: List<String> = emptyList(),
    /** Quick-add a watched folder from the root breadcrumbs bar. */
    onAddFolder: (() -> Unit)? = null,
    onShareFolder: (() -> Unit)? = null,
    /** A tag on (true) or off some files; the callback runs when it is done. */
    onTagFiles: (files: List<Entry>, tag: String, add: Boolean, done: () -> Unit) -> Unit = { _, _, _, _ -> },
    /** Tag a Ring folder (it and everything below, also later). */
    onTagFolder: (dir: String, tag: String) -> Unit = { _, _ -> },
    /** Files and whole folders (also what comes into them later) get a tag. */
    onTagItems: (files: List<Entry>, dirs: List<String>, tag: String, done: () -> Unit) -> Unit = { _, _, _, _ -> },
    /** The tags picked files and folders have, each with how many of them have it. */
    itemsTags: suspend (files: List<Entry>, dirs: List<String>) -> List<Pair<String, Int>> = { _, _ -> emptyList() },
    onSaveItemsTags: (files: List<Entry>, dirs: List<String>, add: List<String>, remove: List<String>, done: () -> Unit) -> Unit =
        { _, _, _, _, _ -> },
    /** The folder tags of a folder and of the folders above it. */
    folderTags: suspend (dir: String) -> List<TagRule> = { emptyList() },
    onDeleteFolderTag: (TagRule) -> Unit = {},
    /** What the Ring shows (its switches): tags, the Trash. */
    showTags: Boolean = true,
    showTrash: Boolean = true,
    /** The Ring's Trash instead of [dir]. */
    trash: Boolean = false,
    onTrashView: (Boolean) -> Unit = {},
    /** Files and whole folders (Ring paths) into the Trash; the callback runs when it is done. */
    onTrash: (files: List<Entry>, dirs: List<String>, done: () -> Unit) -> Unit = { _, _, _ -> },
    /** Files and folders out of the Trash. */
    onRestore: (files: List<Entry>, folders: List<TagRule>, done: () -> Unit) -> Unit = { _, _, _ -> },
    onRestoreAll: () -> Unit = {},
    /** The folders in the Trash, whole; null when the Ring cannot say. */
    trashedFolders: suspend () -> List<TagRule>? = { emptyList() },
    /**
     * While selecting, the actions for the bar above the list (they cover the Ring bar,
     * at its height, so the list does not move); null when nothing is picked.
     */
    onActions: (SelectionActions?) -> Unit = {},
) {
    var filter by rememberSaveable { mutableStateOf(Filter.ALL) }
    // Files that match these tags in this folder and below, instead of the folder's own list.
    var tagsSaved by rememberSaveable { mutableStateOf("") }
    val tags = remember(tagsSaved) { TagFilter.decode(tagsSaved) }
    LaunchedEffect(showTags) { if (!showTags) tagsSaved = "" }
    val prefs = LocalContext.current.bring.prefs
    val tagPick by prefs.tagPick.collectAsState()
    /** A tap on a tag chip, as the "Tag filter" setting says. */
    fun tapTag(t: String) {
        val on = t in tags.with
        val off = t in tags.without
        tagsSaved = when {
            tagPick == TagPick.ONE -> if (on || off) TagFilter() else TagFilter(listOf(t))
            on -> TagFilter(tags.with - t, tags.without + t)
            off -> TagFilter(tags.with, tags.without - t)
            else -> TagFilter(tags.with + t, tags.without)
        }.encode()
    }
    val state = if (trash) null else filter.state
    var limit by rememberSaveable(dir, filter, tagsSaved, trash) { mutableIntStateOf(PAGE) }
    LaunchedEffect(dir, state, limit, tags, trash) { onShow(dir, state, limit, tags, trash) }
    var trashing by remember { mutableStateOf<Pair<List<Entry>, List<String>>?>(null) }
    fun toTrash(files: List<Entry>, dirs: List<String>, then: () -> Unit) {
        if (files.isEmpty() && dirs.isEmpty()) return
        if (prefs.asksBeforeTrash(files.size + dirs.size)) trashing = files to dirs else onTrash(files, dirs, then)
    }
    // In the Trash: its folders, whole, above its files (reloaded with them).
    val binFolders by produceState<List<TagRule>?>(emptyList(), trash, browse) {
        value = if (trash) trashedFolders() else emptyList()
    }
    val allTags = browse?.tags.orEmpty()
    var tagging by remember { mutableStateOf(false) }
    var folderTagging by remember { mutableStateOf(false) }
    val counts = browse?.counts
    val files = browse?.files.orEmpty()
    val ready = browse?.ready == true
    val moreFiles = browse != null && ready && files.size < browse.total
    val rows = remember(browse, dir, filter, watchedFolders, trash, tags) {
        if (browse == null) {
            emptyList()
        } else {
            // The Trash and a tag filter list files only, from every folder below: no folders.
            val folders = when {
                trash || !tags.isEmpty -> emptyList()
                filter == Filter.ALL -> withWatchedFolders(browse.folders, dir, watchedFolders)
                else -> browse.folders
            }
            folders.map { DirRow.Folder(it.name, it.path, it.files.toInt(), it.bytes.toLong(), it.library) } +
                browse.files.map { DirRow.File(it, it.ringPath.substringAfterLast('/')) }
        }
    }
    // Long-press starts selecting (files and folders); a tap then toggles instead of opening.
    var selected by remember(dir, trash) { mutableStateOf(emptySet<Long>()) }
    var selectedDirs by remember(dir, trash) { mutableStateOf(emptySet<String>()) }
    val picked = remember(files, selected) { files.filter { it.id in selected } }
    val selecting = picked.isNotEmpty() || selectedDirs.isNotEmpty()
    var confirm by remember { mutableStateOf(false) }
    val haptics = LocalHapticFeedback.current
    fun clearSelection() {
        selected = emptySet()
        selectedDirs = emptySet()
    }
    BackHandler(enabled = selecting) { clearSelection() }
    fun toggle(e: Entry) {
        selected = if (e.id in selected) selected - e.id else selected + e.id
    }
    fun toggleDir(path: String) {
        selectedDirs = if (path in selectedDirs) selectedDirs - path else selectedDirs + path
    }

    Box(Modifier.fillMaxSize()) {
    val density by androidx.compose.ui.platform.LocalContext.current.bring.prefs.density.collectAsStateWithLifecycle()
    androidx.compose.runtime.CompositionLocalProvider(LocalCompact provides (density == ListDensity.COMPACT)) {
    LazyColumn(
        Modifier.fillMaxSize(),
        contentPadding = PaddingValues(bottom = if (selecting) 64.dp else TmDimens.space6),
    ) {
        item { header() }
        if (!trash) item {
            Segmented(
                options = Filter.entries,
                selected = filter,
                onSelect = { filter = it },
                label = { it.label },
                sub = { f ->
                    val c = counts
                    when {
                        c == null -> "…"
                        else -> "${when (f.state) {
                            null -> c.all
                            EntryState.LOCAL_ONLY -> c.localOnly
                            EntryState.SYNCED -> c.synced
                            EntryState.REMOTE_ONLY -> c.remoteOnly
                        }}"
                    }
                },
                modifier = Modifier.padding(horizontal = TmDimens.panelPad, vertical = TmDimens.space2),
            )
            HorizontalDivider(thickness = TmDimens.bw2, color = Tm.colors.line2)
        }
        if (!trash && showTags && (allTags.isNotEmpty() || !tags.isEmpty)) {
            item {
                // Always in the Ring's order (picking one moves nothing); a tap picks a tag
                // or lets it go.
                val names = allTags.map { it.value }.let { all -> (tags.with + tags.without).filter { it !in all } + all }
                val counts = allTags.associate { it.value to it.files.toLong() }
                Row(
                    Modifier
                        .fillMaxWidth()
                        .horizontalScroll(rememberScrollState())
                        .padding(horizontal = TmDimens.panelPad, vertical = TmDimens.space2),
                    horizontalArrangement = Arrangement.spacedBy(TmDimens.space1_5),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Icon(TagGlyph, "Tags", Modifier.size(18.dp), tint = Tm.colors.text2)
                    names.forEach { t ->
                        TagChip(
                            t,
                            count = counts[t].takeIf { t !in tags.with && t !in tags.without },
                            selected = t in tags.with || t in tags.without,
                            excluded = t in tags.without,
                            onClick = { tapTag(t) },
                            onRemove = if (t in tags.with || t in tags.without) ({
                                tagsSaved = TagFilter(tags.with - t, tags.without - t).encode()
                            }) else null,
                        )
                    }
                }
                RowDivider()
            }
        }
        item {
            if (trash) {
                TrashBar(
                    files = browse?.total?.takeIf { ready }?.toInt(),
                    folders = binFolders?.size ?: 0,
                    onBack = { onTrashView(false) },
                    onRestoreAll = onRestoreAll,
                )
            } else {
                Breadcrumbs(
                    dir, onDir, rootLabel = ringName, onAddFolder = onAddFolder,
                    onShareFolder = onShareFolder,
                    onFolderTags = if (showTags) ({ folderTagging = true }) else null,
                )
            }
            RowDivider()
        }
        if (!trash && !tags.isEmpty && ready) {
            item {
                Text(
                    "${files(browse.total.toInt())} ${describe(tags)} in ${if (dir.isEmpty()) ringName else dir.substringAfterLast('/')} and below",
                    style = Tm.text.numeric,
                    color = Tm.colors.text2,
                    modifier = Modifier.padding(horizontal = TmDimens.regionPad, vertical = TmDimens.space2),
                )
                RowDivider()
            }
        }
        if (trash) {
            if (binFolders == null) {
                item {
                    Text(
                        "Folders in the Trash: the Ring is not reachable.",
                        style = Tm.text.numeric,
                        color = Tm.colors.text2,
                        modifier = Modifier.padding(horizontal = TmDimens.regionPad, vertical = TmDimens.space2),
                    )
                    RowDivider()
                }
            }
            items(binFolders.orEmpty(), key = { "t:${it.id}" }) { r ->
                FolderRow(
                    DirRow.Folder(r.dir.substringAfterLast('/'), r.dir, r.files.toInt(), 0L, false),
                    location = parentOf(r.dir).ifEmpty { ringName },
                    selected = r.dir in selectedDirs,
                    onLongClick = {
                        haptics.performHapticFeedback(HapticFeedbackType.LongPress)
                        toggleDir(r.dir)
                    },
                ) { toggleDir(r.dir) }
                RowDivider()
            }
        }
        if (rows.isEmpty() && !(trash && !binFolders.isNullOrEmpty())) {
            item {
                Text(
                    when {
                        !ready -> "Loading…"
                        trash && binFolders.isNullOrEmpty() -> "The Trash is empty."
                        !tags.isEmpty -> "No files ${describe(tags)} here or below."
                        filter.state != null -> "No ${filter.label.lowercase()} files in this folder."
                        dir.isNotEmpty() -> "This folder is empty. Files added here will sync automatically."
                        dir.isEmpty() && counts?.all == 0UL -> "Nothing here yet. Files appear as they are synced."
                        else -> "No files match."
                    },
                    style = MaterialTheme.typography.bodyMedium,
                    color = Tm.colors.text2,
                    modifier = Modifier.padding(horizontal = TmDimens.regionPad, vertical = TmDimens.space6),
                )
            }
        }
        items(rows, key = { row ->
            when (row) {
                is DirRow.Folder -> "d:${row.path}"
                is DirRow.File -> "f:${row.item.id}"
            }
        }) { row ->
            when (row) {
                is DirRow.Folder -> FolderRow(
                    row,
                    selected = row.path in selectedDirs,
                    // A folder is tagged or trashed whole (a rule); only one the Ring holds.
                    onLongClick = if ((showTrash || showTags) && row.files > 0) ({
                        haptics.performHapticFeedback(HapticFeedbackType.LongPress)
                        toggleDir(row.path)
                    }) else null,
                ) { if (selecting) { if ((showTrash || showTags) && row.files > 0) toggleDir(row.path) } else onDir(row.path) }
                is DirRow.File -> FileRow(
                    row.item,
                    row.name,
                    uploading = row.item.ringPath == uploading,
                    selected = row.item.id in selected,
                    location = if (trash) parentOf(row.item.ringPath).ifEmpty { ringName } else null,
                    onClick = { if (selecting) toggle(row.item) else onOpen(row.item) },
                    onLongClick = {
                        haptics.performHapticFeedback(HapticFeedbackType.LongPress)
                        toggle(row.item)
                    },
                )
            }
            RowDivider()
        }
        if (moreFiles) {
            item(key = "more") {
                // Reaching the end of the loaded files asks for the next page.
                LaunchedEffect(files.size) { limit += PAGE }
            }
        }
    }
    }
    if (selecting) {
        SelectionStatus(
            picked = picked,
            folders = selectedDirs.size,
            onClear = { clearSelection() },
            onAll = {
                selected = rows.filterIsInstance<DirRow.File<Entry>>().map { it.item.id }.toSet()
                if (trash) selectedDirs = binFolders.orEmpty().map { it.dir }.toSet()
            },
            modifier = Modifier.align(Alignment.BottomCenter),
        )
    }
    val onRingPicked = picked.filter { it.remoteFileId != null }
    val doAction by rememberUpdatedState { a: SelectionAction ->
        when (a) {
            SelectionAction.RESTORE ->
                onRestore(onRingPicked, binFolders.orEmpty().filter { it.dir in selectedDirs }) { clearSelection() }
            SelectionAction.TAG -> tagging = true
            SelectionAction.TRASH -> toTrash(onRingPicked, selectedDirs.toList()) { clearSelection() }
            SelectionAction.FREE -> confirm = true
        }
    }
    val run = remember { { a: SelectionAction -> doAction(a) } }
    val some = onRingPicked.size + selectedDirs.size > 0
    val actions = if (!selecting) null else SelectionActions(
        buildList {
            if (trash) add(SelectionAction.RESTORE)
            else {
                if (showTags && some) add(SelectionAction.TAG)
                if (showTrash && some) add(SelectionAction.TRASH)
                if (selectedDirs.isEmpty() && picked.any { it.isFreeable() }) add(SelectionAction.FREE)
            }
        },
        run,
    )
    SideEffect { onActions(actions) }
    DisposableEffect(Unit) { onDispose { onActions(null) } }
    }

    if (tagging) {
        val onRing = picked.filter { it.remoteFileId != null }
        val dirs = selectedDirs.toList()
        val has by produceState<List<Pair<String, Int>>?>(null) {
            value = runCatching { itemsTags(onRing, dirs) }.getOrDefault(emptyList())
        }
        TagDialog(
            title = "Tags · ${itemsCount(onRing.size, dirs.size)}",
            known = allTags.map { it.value },
            has = has.orEmpty(),
            of = onRing.size + dirs.size,
            onSave = { add, remove ->
                tagging = false
                onSaveItemsTags(onRing, dirs, add, remove) { clearSelection() }
            },
            onTag = { },
            onDismiss = { tagging = false },
        )
    }
    if (folderTagging) {
        FolderTagsDialog(
            dir = dir,
            known = allTags.map { it.value },
            load = folderTags,
            onAdd = { t ->
                folderTagging = false
                onTagFolder(dir, t)
            },
            onDelete = {
                folderTagging = false
                onDeleteFolderTag(it)
            },
            onDismiss = { folderTagging = false },
        )
    }

    trashing?.let { (list, dirs) ->
        ConfirmDialog(
            title = "Move ${itemsCount(list.size, dirs.size)} to the Trash?",
            text = null,
            action = "Move to Trash",
            onConfirm = {
                trashing = null
                onTrash(list, dirs) { clearSelection() }
            },
            onDismiss = { trashing = null },
        )
    }

    if (confirm) {
        val synced = picked.filter { it.isFreeable() }
        ConfirmDialog(
            title = "Remove ${files(synced.size)} from this phone?",
            text = "${formatBytes(synced.sumOf { it.size })} freed. " +
                (if (synced.size == 1) "The file stays on the Ring and shows" else "The files stay on the Ring and show") +
                " as Remote: you can still open and stream ${if (synced.size == 1) "it" else "them"} here.",
            action = "Remove from phone",
            onConfirm = {
                confirm = false
                onFreeLocal(synced)
                clearSelection()
            },
            onDismiss = { confirm = false },
        )
    }
}

/** Only a synced copy (verified on the Ring, nothing pending) may go. */
private fun Entry.isFreeable() = state == EntryState.SYNCED && !uploadPending && localPath != null

/** "tagged “a” and “b”, not “c”". */
private fun describe(t: TagFilter): String = listOfNotNull(
    t.with.takeIf { it.isNotEmpty() }?.joinToString(" and ", "tagged ") { "“$it”" },
    t.without.takeIf { it.isNotEmpty() }?.joinToString(" or ", "without ") { "“$it”" },
).joinToString(", ")

private fun files(n: Int) = "$n ${if (n == 1) "file" else "files"}"

enum class SelectionAction(val label: String, val danger: Boolean) {
    RESTORE("Restore", false),
    TAG("Tags", false),
    TRASH("Trash", true),
    FREE("Free", true),
}

/** What the picked files and folders can have done ([run] stays the same while selecting). */
data class SelectionActions(val actions: List<SelectionAction>, val run: (SelectionAction) -> Unit)

/**
 * The actions for the picked files, spread evenly over the width; drawn over the Ring bar
 * at its height (see [BrowserScreen]'s onActions).
 */
@Composable
fun SelectionActionRow(a: SelectionActions, modifier: Modifier = Modifier) {
    Row(
        modifier
            .background(Tm.colors.surface)
            // Taps between the buttons must not reach the Ring bar underneath.
            .pointerInput(Unit) { awaitPointerEventScope { while (true) awaitPointerEvent() } }
            .padding(horizontal = TmDimens.regionPad),
        horizontalArrangement = Arrangement.spacedBy(TmDimens.space2),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        val wide = Modifier.weight(1f)
        a.actions.forEach { act -> SharpButton(act.label, onClick = { a.run(act) }, danger = act.danger, modifier = wide) }
    }
}

/** One line at the bottom while selecting: clear, how many and how big, select all. */
@Composable
private fun SelectionStatus(
    picked: List<Entry>,
    folders: Int,
    onClear: () -> Unit,
    onAll: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val c = Tm.colors
    Column(modifier.fillMaxWidth().background(c.chrome)) {
        HorizontalDivider(thickness = TmDimens.bw1, color = c.line1)
        Row(
            Modifier.padding(start = TmDimens.space1, end = TmDimens.regionPad, top = TmDimens.space1, bottom = TmDimens.space1),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            ActionIcon(Icons.Outlined.Close, "Clear selection", onClear)
            Text(
                if (folders > 0) "${itemsCount(picked.size, folders).replace(" and ", " · ")} selected"
                else "${picked.size} selected · ${formatBytes(picked.sumOf { it.size })}",
                style = Tm.text.numeric,
                color = c.text,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f),
            )
            SharpButton("All", onClick = onAll)
        }
    }
}

/** The Mechanics `.tm-breadcrumbs` bar on the file-list area, separate from the filter stats. */
@Composable
private fun Breadcrumbs(
    dir: String,
    onDir: (String) -> Unit,
    rootLabel: String = "Ring",
    onAddFolder: (() -> Unit)? = null,
    onFolderTags: (() -> Unit)? = null,
    onShareFolder: (() -> Unit)? = null,
) {
    val c = Tm.colors
    Row(
        Modifier
            .fillMaxWidth()
            .background(c.head2)
            .padding(start = TmDimens.space2, end = TmDimens.space1),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Row(
            Modifier
                .weight(1f)
                .horizontalScroll(rememberScrollState()),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            if (dir.isNotEmpty()) {
                ActionIcon(Icons.AutoMirrored.Outlined.ArrowBack, "Up", { onDir(parentOf(dir)) })
            }
            Crumb(rootLabel, current = dir.isEmpty()) { onDir("") }
            crumbs(dir).forEach { (name, path) ->
                Text("/", style = Tm.text.code, color = c.line2)
                Crumb(name, current = path == dir) { onDir(path) }
            }
        }
        if (dir.isEmpty() && onAddFolder != null) {
            ActionIcon(NewFolderGlyph, "Watch folder", onAddFolder)
        }
        if (dir.isNotEmpty() && onShareFolder != null) {
            SharpButton("Share", onClick = onShareFolder)
        }
        if (dir.isNotEmpty() && onFolderTags != null) {
            ActionIcon(TagGlyph, "Folder tags", onFolderTags)
        }
    }
}

/** In place of the breadcrumbs in the Trash: back to the folders, the count, Restore all. */
@Composable
private fun TrashBar(files: Int?, folders: Int, onBack: () -> Unit, onRestoreAll: () -> Unit) {
    val count = files?.let { it + folders }
    val c = Tm.colors
    Row(
        Modifier
            .fillMaxWidth()
            .background(c.head2)
            .padding(start = TmDimens.space2, end = TmDimens.space2),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        ActionIcon(Icons.AutoMirrored.Outlined.ArrowBack, "Back to the folders", onBack)
        Text(
            "Trash",
            style = Tm.text.code,
            fontWeight = FontWeight.SemiBold,
            color = c.text,
            modifier = Modifier.padding(horizontal = TmDimens.space2, vertical = 12.dp),
        )
        Text(
            files?.let { itemsCount(it, folders).replace(" and ", " · ") } ?: "…",
            style = Tm.text.numeric,
            color = c.text2,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f).padding(end = TmDimens.space2),
        )
        if ((count ?: 0) > 0) SharpButton("Restore all", onClick = onRestoreAll)
    }
}

@Composable
private fun Crumb(text: String, current: Boolean, onClick: () -> Unit) {
    Text(
        text,
        style = Tm.text.code,
        fontWeight = if (current) FontWeight.SemiBold else FontWeight.Normal,
        color = if (current) Tm.colors.text else Tm.colors.text2,
        modifier = Modifier
            .clickable(enabled = !current, onClick = onClick)
            .padding(vertical = 12.dp, horizontal = TmDimens.space2),
    )
}

/** Record row on `surface`: 56 dp media square, name (wraps to two lines), mono meta. */
/** Compact rows (Settings → File list): 40 dp thumbnails, the state as its mark. */
private val LocalCompact = androidx.compose.runtime.staticCompositionLocalOf { false }

@Composable
private fun RecordRow(
    onClick: () -> Unit,
    leading: @Composable () -> Unit,
    onLongClick: (() -> Unit)? = null,
    selected: Boolean = false,
    content: @Composable () -> Unit,
) {
    Row(
        Modifier
            .fillMaxWidth()
            .background(if (selected) Tm.colors.selectBg else Tm.colors.surface)
            .combinedClickable(onClick = onClick, onLongClick = onLongClick)
            .padding(horizontal = TmDimens.regionPad, vertical = if (LocalCompact.current) TmDimens.space1 else TmDimens.space2),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        leading()
        Spacer(Modifier.width(TmDimens.space3))
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(TmDimens.space0_5)) { content() }
    }
}

@Composable
private fun FolderRow(
    row: DirRow.Folder,
    /** Where it is, shown in the Trash. */
    location: String? = null,
    selected: Boolean = false,
    onLongClick: (() -> Unit)? = null,
    onClick: () -> Unit,
) {
    RecordRow(
        onClick,
        onLongClick = onLongClick,
        selected = selected,
        leading = {
            MediaSquare(selected) {
                Icon(
                    if (row.library) FullFolderGlyph else FolderGlyph,
                    null,
                    Modifier.size(TmDimens.iconLg),
                    tint = Tm.colors.text2,
                )
            }
        },
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(TmDimens.space0_5)) {
                Name(row.name)
                if (location != null) {
                    Text("in $location", style = Tm.text.code, color = Tm.colors.text2, maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
                Text(
                    when {
                        location != null -> files(row.files)
                        row.files == 0 -> "0 files"
                        else -> "${files(row.files)} · ${formatBytes(row.bytes)}"
                    },
                    style = Tm.text.numeric,
                    color = Tm.colors.text2,
                )
            }
            if (location == null) Icon(
                Icons.AutoMirrored.Outlined.KeyboardArrowRight,
                null,
                Modifier.size(TmDimens.iconLg),
                tint = Tm.colors.text3,
            )
        }
    }
}

@Composable
private fun FileRow(
    entry: Entry,
    name: String,
    uploading: Boolean,
    selected: Boolean,
    /** Where the file is, shown in the Trash. */
    location: String? = null,
    onClick: () -> Unit,
    onLongClick: () -> Unit,
) {
    RecordRow(
        onClick,
        onLongClick = onLongClick,
        selected = selected,
        leading = {
            // Picked: the framed selection of The Mechanics (2 dp select-line, the widest
            // line it has, against 1 dp line-3) with the row's fill; the picture stays whole.
            Thumb(entry, name, selected)
        },
    ) {
        Name(name)
        if (location != null) {
            Text(
                "in $location",
                style = Tm.text.code,
                color = Tm.colors.text2,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
        Text(
            "${formatBytes(entry.size)} · ${formatMtime(entry.mtimeNs)}",
            style = Tm.text.numeric,
            color = Tm.colors.text2,
            maxLines = 1,
        )
        // Local / Synced / Remote is what the filter above picks, so rows leave it out (like
        // the tags); only what needs a look shows: queued or uploading, failed, held back.
        val flags = badgesFor(entry.state, entry.uploadPending, entry.lastError, entry.suppressed, uploading).drop(1)
        if (flags.isNotEmpty()) {
            if (LocalCompact.current) {
                Row(horizontalArrangement = Arrangement.spacedBy(TmDimens.space1)) { flags.forEach { BadgeMark(it) } }
            } else {
                FlowRow(
                    Modifier.padding(top = TmDimens.space0_5),
                    horizontalArrangement = Arrangement.spacedBy(TmDimens.space1),
                    verticalArrangement = Arrangement.spacedBy(TmDimens.space0_5),
                ) { flags.forEach { BadgeChip(it) } }
            }
        }
    }
}

/** Long names wrap to a second line instead of being cut off sideways. */
@Composable
private fun Name(text: String) {
    Text(
        text,
        style = MaterialTheme.typography.bodyMedium,
        fontWeight = FontWeight.Medium,
        color = Tm.colors.text,
        maxLines = 1,
        overflow = TextOverflow.Ellipsis,
    )
}

/** 56 dp square on `sunken` with a `line3` frame: thumbnails and placeholders. */
@Composable
private fun MediaSquare(selected: Boolean = false, content: @Composable BoxScope.() -> Unit) {
    Box(
        Modifier
            .size(if (LocalCompact.current) 40.dp else 56.dp)
            .border(
                if (selected) TmDimens.bw1 else TmDimens.bw3,
                if (selected) Tm.colors.selectLine else Tm.colors.line3,
                RectangleShape,
            )
            .background(Tm.colors.sunken),
        contentAlignment = Alignment.Center,
    ) { content() }
}

/** The Ring's thumbnail, the local image, or the extension on `sunken`. */
@Composable
fun Thumb(entry: Entry, name: String, selected: Boolean = false) {
    val kind = remember(entry.mime, name) { kindOf(entry.mime, name) }
    val model: Any? = remember(entry.ringId, entry.thumb, entry.localPath, entry.mtimeNs, kind) {
        when {
            entry.thumb != null -> RingThumb(entry.ringId, entry.thumb!!)
            entry.localPath != null && kind == MediaKind.IMAGE -> File(entry.localPath!!)
            entry.localPath != null && kind == MediaKind.VIDEO -> LocalVideoThumb(entry.localPath!!, entry.mtimeNs)
            else -> null
        }
    }
    MediaSquare(selected) {
        // The icon + extension stay visible underneath while loading or on failure.
        val icon = remember(entry.mime, name) { FileIcons.forFile(entry.mime, name) }
        val ext = remember(name) { extensionOf(name).take(4).uppercase() }
        Column(
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(2.dp),
        ) {
            Icon(icon, null, Modifier.size(22.dp), tint = Tm.colors.text2)
            if (ext.isNotEmpty()) {
                Text(ext, style = Tm.text.badge, color = Tm.colors.text3, maxLines = 1)
            }
        }
        if (model != null) {
            AsyncImage(model, null, Modifier.fillMaxSize(), contentScale = ContentScale.Crop)
        }
        if (kind == MediaKind.VIDEO && model != null) {
            Text(
                "▶",
                style = Tm.text.badge,
                color = Tm.colors.accentText,
                modifier = Modifier
                    .align(Alignment.BottomStart)
                    .background(Tm.colors.accent)
                    .padding(horizontal = TmDimens.space1),
            )
        }
    }
}

/**
 * The tags of a Ring folder: every file in it and below has them, also files that come later.
 * Its own can be removed; the ones from folders above are listed.
 */
@Composable
private fun FolderTagsDialog(
    dir: String,
    known: List<String>,
    load: suspend (String) -> List<TagRule>,
    onAdd: (String) -> Unit,
    onDelete: (TagRule) -> Unit,
    onDismiss: () -> Unit,
) {
    var adding by remember { mutableStateOf(false) }
    val rules by produceState<List<TagRule>?>(null, dir) {
        value = runCatching { load(dir) }.getOrDefault(emptyList())
    }
    if (adding) {
        TagDialog(
            title = "Tag this folder",
            text = "Every file in ${dir.substringAfterLast('/')} and below gets it, also files added later.",
            known = known,
            onTag = onAdd,
            onDismiss = onDismiss,
        )
        return
    }
    val own = rules.orEmpty().filter { it.dir == dir }
    val above = rules.orEmpty().filter { it.dir != dir }
    AlertDialog(
        onDismissRequest = onDismiss,
        modifier = Modifier
            .padding(end = TmDimens.shadowOverlay, bottom = TmDimens.shadowOverlay)
            .tmHardShadow(Tm.colors.shadowOverlay, TmDimens.shadowOverlay)
            .border(TmDimens.bw1, Tm.colors.line1, MaterialTheme.shapes.extraLarge),
        containerColor = Tm.colors.surface,
        tonalElevation = 0.dp,
        title = { Text("Folder tags") },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(TmDimens.space2)) {
                Text(
                    "Every file in $dir and below has these tags, also files added later.",
                    style = MaterialTheme.typography.bodyMedium,
                )
                when {
                    rules == null -> Text("Loading…", style = MaterialTheme.typography.bodySmall, color = Tm.colors.text2)
                    own.isEmpty() -> Text("None yet.", style = MaterialTheme.typography.bodySmall, color = Tm.colors.text2)
                    else -> FlowRow(
                        horizontalArrangement = Arrangement.spacedBy(TmDimens.space1_5),
                        verticalArrangement = Arrangement.spacedBy(TmDimens.space1_5),
                    ) {
                        own.forEach { r -> TagChip(r.tag, count = r.files.toLong(), onRemove = { onDelete(r) }) }
                    }
                }
                if (above.isNotEmpty()) {
                    Text(
                        "From folders above: " + above.joinToString { "${it.tag} (${it.dir})" },
                        style = MaterialTheme.typography.bodySmall,
                        color = Tm.colors.text2,
                    )
                }
            }
        },
        confirmButton = { SharpButton("Add a tag", primary = true, onClick = { adding = true }) },
        dismissButton = { SharpButton("Close", onClick = onDismiss) },
    )
}
