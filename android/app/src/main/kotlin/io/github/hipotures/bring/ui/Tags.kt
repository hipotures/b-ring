package io.github.hipotures.bring.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.unit.dp
import io.github.hipotures.bring.ffi.TagVia
import io.github.hipotures.bring.bring
import androidx.compose.runtime.collectAsState
import themechanics.compose.Tm
import themechanics.compose.TmDimens
import themechanics.compose.tmHardShadow

/** The tag that hides files (bring_core::api::HIDDEN_TAG). */
const val HIDDEN_TAG = "Hidden"

/** Longest tag name the Ring takes. */
const val TAG_MAX_LEN = 120

/** Tags' colors as the Ring gave them (0..7, the first eight tags all differ), by lowercased name. */
private val tagColors = androidx.compose.runtime.mutableStateMapOf<String, Int>()

fun learnTagColors(colors: List<io.github.hipotures.bring.ffi.TagColor>) {
    colors.forEach { tagColors[it.name.lowercase()] = it.color.toInt() }
}

/**
 * A tag's color, one of the 8 chart colors: the Ring's, else (a tag it has not colored yet) one
 * from its name; the desktop page picks the same (String.hashCode there too).
 */
@Composable
fun tagColor(name: String): androidx.compose.ui.graphics.Color {
    val c = Tm.colors
    val palette = listOf(c.chart1, c.chart2, c.chart3, c.chart4, c.chart5, c.chart6, c.chart7, c.chart8)
    val key = name.lowercase()
    return palette[(tagColors[key] ?: Math.floorMod(key.hashCode(), 8)).coerceIn(0, 7)]
}

/** Where a file's tag comes from, for its chip: by hand shows nothing. */
fun TagVia.mark(): String = when (this) {
    TagVia.USER -> ""
    TagVia.FOLDER -> "▸ "
    TagVia.RULE -> "≈ "
    TagVia.SOURCE -> "↗ "
}

fun TagVia.describe(): String = when (this) {
    TagVia.USER -> "given by hand"
    TagVia.FOLDER -> "from a tagged folder"
    TagVia.RULE -> "from a rule"
    TagVia.SOURCE -> "from where the file came from"
}

/**
 * A tag: `surface` fill and a 2 dp frame, `ink` and `selectBg` when [selected]; [count]
 * in mono after the name; [onRemove] adds an ✕.
 */
@Composable
fun TagChip(
    name: String,
    modifier: Modifier = Modifier,
    mark: String = "",
    count: Long? = null,
    selected: Boolean = false,
    /** Picked to leave files with it out: "not name", struck through. */
    excluded: Boolean = false,
    onClick: (() -> Unit)? = null,
    onRemove: (() -> Unit)? = null,
    /** The tag's color mark; off for chips that are not tags ("+ Tag"). */
    dot: Boolean = true,
    /** The whole name whatever the "Tag groups" setting (picking a tag to give). */
    whole: Boolean = false,
) {
    val c = Tm.colors
    val groups by androidx.compose.ui.platform.LocalContext.current.bring.prefs.tagGroups.collectAsState()
    // Without groups a chip shows what comes after the last "/" (Anna in people/Anna).
    val label = if (groups || whole || !dot) name else name.substringAfterLast('/')
    Row(
        modifier
            .border(TmDimens.bw2, if (selected) c.ink else c.line2, ControlShape)
            .background(if (selected) c.selectBg else c.surface, ControlShape)
            .then(if (onClick != null) Modifier.clickable(onClick = onClick) else Modifier)
            .heightIn(min = 32.dp)
            .padding(start = TmDimens.space2, end = if (onRemove != null) 0.dp else TmDimens.space2),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (dot) {
            androidx.compose.foundation.layout.Box(
                Modifier.padding(end = TmDimens.space1_5).size(10.dp).background(tagColor(name)),
            )
        }
        if (mark.isNotEmpty()) Text(mark, style = MaterialTheme.typography.bodySmall, color = c.text3)
        Text(
            if (excluded) "not $label" else label,
            style = MaterialTheme.typography.bodySmall,
            color = c.text,
            maxLines = 1,
            textDecoration = if (excluded) androidx.compose.ui.text.style.TextDecoration.LineThrough else null,
        )
        if (count != null) {
            Text("  $count", style = Tm.text.numeric, color = c.text2, maxLines = 1)
        }
        if (onRemove != null) {
            Icon(
                Icons.Outlined.Close,
                "Take $name off",
                Modifier
                    .clickable(onClick = onRemove)
                    .padding(horizontal = TmDimens.space1_5, vertical = TmDimens.space1)
                    .size(16.dp),
                tint = c.text2,
            )
        }
    }
}

/**
 * Asks for a tag name: a field, and the Ring's [known] tags that match what is typed, to
 * pick from. [onTag] gets the trimmed name.
 */
@Composable
fun TagDialog(
    title: String,
    known: List<String>,
    onTag: (String) -> Unit,
    onDismiss: () -> Unit,
    text: String? = null,
    action: String = "Tag",
    /** Tags the picked items have already, each with how many of the [of] have it. */
    has: List<Pair<String, Int>> = emptyList(),
    of: Int = 0,
    /**
     * Editing the picked items' tags: taps and x only mark what changes, Save gives [onSave]
     * the tags to add and to take off (instead of [onTag]).
     */
    onSave: ((add: List<String>, remove: List<String>) -> Unit)? = null,
) {
    var value by remember { mutableStateOf("") }
    var gone by remember { mutableStateOf(emptySet<String>()) }
    var added by remember { mutableStateOf(emptyList<String>()) }
    val own = has.filter { it.first !in gone }.map { (t, n) -> t to if (t in added) of else n } +
        added.filter { a -> has.none { it.first == a } }.map { it to of }
    val onAll = own.filter { it.second >= of }.map { it.first }.toSet()
    val typed = value.trim()
    // "Hidden" hides files: picked only while hidden files show (they would vanish unseen).
    val hiddenUntil by androidx.compose.ui.platform.LocalContext.current.bring.prefs.hiddenUntil.collectAsState()
    val hiddenShown = hiddenUntil > System.currentTimeMillis()
    val hiddenTyped = typed.equals(HIDDEN_TAG, ignoreCase = true)
    // "Trash" is the Ring's Trash, not a tag.
    val reserved = typed.equals("trash", ignoreCase = true) || (hiddenTyped && !hiddenShown)
    val ok = typed.isNotEmpty() && typed.length <= TAG_MAX_LEN && !reserved &&
        typed.split('/').none { it.isBlank() }
    val changed = gone.isNotEmpty() || added.isNotEmpty()
    fun add(t: String) {
        gone = gone - t
        if (t !in added) added = added + t
        value = ""
    }
    fun save() = onSave?.invoke(added + listOfNotNull(typed.takeIf { ok && it !in added }), gone.toList())
    val matches = remember(known, typed, hiddenShown, onAll) {
        (if (hiddenShown) listOf(HIDDEN_TAG) else emptyList())
            .plus(known.filter { !it.equals(HIDDEN_TAG, ignoreCase = true) })
            .filter { typed.isEmpty() || it.contains(typed, ignoreCase = true) }
            .filter { !it.equals(typed, ignoreCase = true) }
            .filter { it !in onAll }
            .take(12)
    }
    androidx.compose.material3.AlertDialog(
        onDismissRequest = onDismiss,
        modifier = Modifier
            .padding(end = TmDimens.shadowOverlay, bottom = TmDimens.shadowOverlay)
            .tmHardShadow(Tm.colors.shadowOverlay, TmDimens.shadowOverlay)
            .border(TmDimens.bw1, Tm.colors.line1, MaterialTheme.shapes.extraLarge),
        containerColor = Tm.colors.surface,
        tonalElevation = 0.dp,
        title = { Text(title) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(TmDimens.space2)) {
                text?.let { Text(it, style = MaterialTheme.typography.bodyMedium) }
                if (own.isNotEmpty()) {
                    FlowRow(
                        horizontalArrangement = Arrangement.spacedBy(TmDimens.space1_5),
                        verticalArrangement = Arrangement.spacedBy(TmDimens.space1_5),
                    ) {
                        own.forEach { (t, n) ->
                            val all = n >= of
                            TagChip(
                                t,
                                whole = true,
                                selected = all,
                                // Some of them have it: shown as n/of, a tap gives it to all.
                                mark = if (all) "" else "$n/$of  ",
                                onClick = if (all) null else ({ add(t) }),
                                onRemove = {
                                    added = added - t
                                    if (has.any { it.first == t }) gone = gone + t
                                },
                            )
                        }
                    }
                    androidx.compose.material3.HorizontalDivider(color = Tm.colors.line2)
                }
                OutlinedTextField(
                    value = value,
                    onValueChange = { value = it.take(TAG_MAX_LEN) },
                    label = { Text("Tag") },
                    placeholder = { Text("holidays, people/Anna") },
                    singleLine = true,
                    colors = tmFieldColors(),
                    keyboardOptions = KeyboardOptions(
                        capitalization = KeyboardCapitalization.None,
                        imeAction = ImeAction.Done,
                    ),
                    keyboardActions = KeyboardActions(onDone = { if (ok) { if (onSave != null) add(typed) else onTag(typed) } }),
                    modifier = Modifier.fillMaxWidth(),
                )
                if (reserved) {
                    Text(
                        if (hiddenTyped) "Show hidden files in Settings first." else "“Trash” is the Ring's Trash; pick another name.",
                        style = MaterialTheme.typography.bodySmall,
                        color = Tm.colors.danger,
                    )
                } else if (matches.isNotEmpty()) {
                    FlowRow(
                        horizontalArrangement = Arrangement.spacedBy(TmDimens.space1_5),
                        verticalArrangement = Arrangement.spacedBy(TmDimens.space1_5),
                    ) {
                        matches.forEach { TagChip(it, onClick = { if (onSave != null) add(it) else value = it }, whole = true) }
                    }
                } else {
                    Text(
                        "A “/” groups tags: people/Anna, people/Tom.",
                        style = MaterialTheme.typography.bodySmall,
                        color = Tm.colors.text2,
                    )
                }
            }
        },
        confirmButton = {
            if (onSave != null) SharpButton("Save", primary = true, enabled = changed || ok, onClick = { save() })
            else SharpButton(action, primary = true, enabled = ok, onClick = { onTag(typed) })
        },
        dismissButton = { SharpButton("Cancel", onClick = onDismiss) },
    )
}

/** A tag outline in the Outlined icon style (icons-core has no tag). */
val TagGlyph: androidx.compose.ui.graphics.vector.ImageVector by lazy {
    androidx.compose.ui.graphics.vector.ImageVector.Builder("tag", 24.dp, 24.dp, 24f, 24f).apply {
        addPath(
            androidx.compose.ui.graphics.vector.PathParser().parsePathString(
                "M3 3h8.5L21 12.5 12.5 21 3 11.5z M7.5 7.5h0.01",
            ).toNodes(),
            stroke = androidx.compose.ui.graphics.SolidColor(androidx.compose.ui.graphics.Color.Black),
            strokeLineWidth = 2f,
            strokeLineJoin = androidx.compose.ui.graphics.StrokeJoin.Miter,
            strokeLineCap = androidx.compose.ui.graphics.StrokeCap.Square,
        )
    }.build()
}
