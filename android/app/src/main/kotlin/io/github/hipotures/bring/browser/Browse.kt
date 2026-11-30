package io.github.hipotures.bring.browser

import io.github.hipotures.bring.ffi.Entry
import io.github.hipotures.bring.ffi.EntryState
import io.github.hipotures.bring.ffi.FacetCount
import io.github.hipotures.bring.ffi.FolderSummary
import io.github.hipotures.bring.ffi.QueuedSummary
import io.github.hipotures.bring.ffi.StateCounts

/**
 * What the browser shows: one folder of one Ring, read from the index (never the whole
 * index) and filled in step by step, so the screen is up at once and the numbers arrive as
 * their queries finish. [foldersReady] / [filesReady] say whether the lists are loaded;
 * [counts] and [queued] are null until read. [files] holds the first [limit] files directly
 * in [dir]; [total] is how many there are. With [tagFilter], [files] are the files that match them
 * in [dir] and below, and there are no [folders].
 */
data class Browse(
    val ringId: String,
    val dir: String,
    val state: EntryState?,
    val limit: Int,
    val folders: List<FolderSummary> = emptyList(),
    val foldersReady: Boolean = false,
    val files: List<Entry> = emptyList(),
    val total: Long = 0,
    val filesReady: Boolean = false,
    /** Counts under [dir] (subfolders included) per state, whatever [state] is. */
    val counts: StateCounts? = null,
    val queued: QueuedSummary? = null,
    /** The Ring's tags with their file counts, by name; null until read. */
    val tags: List<FacetCount>? = null,
    val tagFilter: TagFilter = TagFilter(),
    /** The Ring's Trash instead of [dir]: the files in it, from every folder. */
    val trash: Boolean = false,
    /** Files in the Trash; null until read. */
    val trashCount: Long? = null,
) {
    val ready: Boolean get() = foldersReady && filesReady
}

/** Tags the list is filtered by: files with all of [with] and none of [without]. */
data class TagFilter(val with: List<String> = emptyList(), val without: List<String> = emptyList()) {
    val isEmpty: Boolean get() = with.isEmpty() && without.isEmpty()

    /** For rememberSaveable: one tag a line, "+" with it, "-" without it. */
    fun encode(): String = (with.map { "+$it" } + without.map { "-$it" }).joinToString("\n")

    companion object {
        fun decode(s: String): TagFilter {
            val lines = s.lines().filter { it.length > 1 }
            return TagFilter(lines.filter { it[0] == '+' }.map { it.drop(1) }, lines.filter { it[0] == '-' }.map { it.drop(1) })
        }
    }
}

/**
 * [folders] plus the watched folders directly under [dir] that hold no files yet
 * (shown with `0` files), merged in name order like the index listing.
 */
fun withWatchedFolders(folders: List<FolderSummary>, dir: String, watched: List<String>): List<FolderSummary> {
    if (watched.isEmpty()) return folders
    val prefix = if (dir.isEmpty()) "" else "${dir.trimEnd('/')}/"
    val known = folders.mapTo(HashSet()) { it.name }
    val extra = mutableMapOf<String, FolderSummary>()
    for (path in watched) {
        val clean = path.trim('/')
        if (clean.isEmpty() || !clean.startsWith(prefix)) continue
        val name = clean.substring(prefix.length).substringBefore('/')
        if (name.isEmpty() || name in known || name in extra) continue
        extra[name] = FolderSummary(name, prefix + name, 0UL, 0UL, false)
    }
    if (extra.isEmpty()) return folders
    return (folders + extra.values).sortedWith(compareBy(String.CASE_INSENSITIVE_ORDER) { it.name })
}
