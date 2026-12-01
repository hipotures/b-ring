package io.github.hipotures.bring

import android.content.Context
import androidx.core.content.edit
import io.github.hipotures.bring.pairing.MicSource
import io.github.hipotures.bring.pairing.SoundBands
import io.github.hipotures.bring.pairing.SoundDetection
import io.github.hipotures.bring.pairing.SoundSettings
import io.github.hipotures.bring.ui.ThemeChoice
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow

/** Small UI preferences. Sync state lives in the engine's database. */
class Prefs(context: Context) {
    private val sp = context.getSharedPreferences("prefs", Context.MODE_PRIVATE)

    private val _theme = MutableStateFlow(
        ThemeChoice.entries.firstOrNull { it.name == sp.getString(THEME, null) } ?: ThemeChoice.SYSTEM,
    )
    /** Follows the system (Light/Dark) by default. */
    val theme: StateFlow<ThemeChoice> = _theme.asStateFlow()

    fun setTheme(choice: ThemeChoice) {
        sp.edit {
            putString(THEME, choice.name)
            remove(LEGACY_DARK)
        }
        _theme.value = choice
    }

    private val _demoMode = MutableStateFlow(sp.getBoolean(DEMO_MODE, false))
    /** Shows synthetic sample Rings, folders and activity without touching real data. */
    val demoMode: StateFlow<Boolean> = _demoMode.asStateFlow()

    fun setDemoMode(enabled: Boolean) {
        sp.edit { putBoolean(DEMO_MODE, enabled) }
        _demoMode.value = enabled
    }

    private val _sound = MutableStateFlow(loadSound())
    /** Advanced settings of "Listen" (sound pairing). */
    val sound: StateFlow<SoundSettings> = _sound.asStateFlow()

    fun setSound(s: SoundSettings) {
        sp.edit {
            putString(SOUND_BANDS, s.bands.name)
            putInt(SOUND_CUSTOM_HZ, s.customHz)
            putString(SOUND_DETECTION, s.detection.name)
            putString(SOUND_SOURCE, s.source.name)
            putBoolean(SOUND_RAW, s.rawProcessing)
        }
        _sound.value = s
    }

    private fun loadSound(): SoundSettings {
        val d = SoundSettings()
        return SoundSettings(
            bands = SoundBands.entries.firstOrNull { it.name == sp.getString(SOUND_BANDS, null) } ?: d.bands,
            customHz = sp.getInt(SOUND_CUSTOM_HZ, d.customHz),
            detection = SoundDetection.entries.firstOrNull { it.name == sp.getString(SOUND_DETECTION, null) }
                ?: d.detection,
            source = MicSource.entries.firstOrNull { it.name == sp.getString(SOUND_SOURCE, null) } ?: d.source,
            rawProcessing = sp.getBoolean(SOUND_RAW, d.rawProcessing),
        )
    }

    /** User-chosen fallback offload threshold, or null for the engine default. */
    var offloadThresholdBytes: ULong?
        get() = if (sp.contains(OFFLOAD)) sp.getLong(OFFLOAD, 0).toULong() else null
        set(v) = sp.edit { if (v == null) remove(OFFLOAD) else putLong(OFFLOAD, v.toLong()) }

    /** Last selected Ring in the UI (hex ring_id). */
    var selectedRingId: String?
        get() = sp.getString(SELECTED_RING, null)
        set(v) = sp.edit { if (v == null) remove(SELECTED_RING) else putString(SELECTED_RING, v) }

    /** Last destination folder chosen in the Share Sheet. */
    var lastShareFolder: String?
        get() = sp.getString(LAST_SHARE_FOLDER, null)
        set(v) = sp.edit { if (v.isNullOrBlank()) remove(LAST_SHARE_FOLDER) else putString(LAST_SHARE_FOLDER, v) }

    /** The background-sync (battery) dialog was shown once; after that only Settings offers it. */
    var backgroundAsked: Boolean
        get() = sp.getBoolean(BACKGROUND_ASKED, false)
        set(v) = sp.edit { putBoolean(BACKGROUND_ASKED, v) }

    /** When moving files to the Trash asks first: never, from [trashMin] files, or always. */
    var trashAsk: TrashAsk
        get() = TrashAsk.entries.firstOrNull { it.name == sp.getString(TRASH_ASK, null) } ?: TrashAsk.MANY
        set(v) = sp.edit { putString(TRASH_ASK, v.name) }

    var trashMin: Int
        get() = sp.getInt(TRASH_MIN, 10)
        set(v) = sp.edit { putInt(TRASH_MIN, v.coerceAtLeast(1)) }

    /** Files closer than this (metres) are one spot on the map at any zoom; 0 = off. */
    var mapGroupM: Int
        get() = sp.getInt(MAP_GROUP_M, 30)
        set(v) = sp.edit { putInt(MAP_GROUP_M, v.coerceIn(0, 1000)) }

    /** Whether moving [n] files to the Trash asks first. */
    fun asksBeforeTrash(n: Int): Boolean = when (trashAsk) {
        TrashAsk.NEVER -> false
        TrashAsk.ALWAYS -> true
        TrashAsk.MANY -> n >= trashMin
    }

    private val _tagPick = MutableStateFlow(
        TagPick.entries.firstOrNull { it.name == sp.getString(TAG_PICK, null) } ?: TagPick.ONE,
    )
    /** How tag chips filter the list. */
    val tagPick: StateFlow<TagPick> = _tagPick.asStateFlow()

    private val _density = MutableStateFlow(
        runCatching { ListDensity.valueOf(sp.getString(DENSITY, null) ?: "") }.getOrDefault(ListDensity.STANDARD),
    )
    /** How many files a screen of the list shows. */
    val density: StateFlow<ListDensity> = _density.asStateFlow()

    fun setDensity(v: ListDensity) {
        sp.edit { putString(DENSITY, v.name) }
        _density.value = v
    }

    fun setTagPick(v: TagPick) {
        sp.edit { putString(TAG_PICK, v.name) }
        _tagPick.value = v
    }

    private val _tagGroups = MutableStateFlow(sp.getBoolean(TAG_GROUPS, true))
    /** Tag chips show a tag's group (people in people/Anna); off shows only Anna. */
    val tagGroups: StateFlow<Boolean> = _tagGroups.asStateFlow()

    fun setTagGroups(show: Boolean) {
        sp.edit { putBoolean(TAG_GROUPS, show) }
        _tagGroups.value = show
    }

    /** Minutes hidden files show once shown in Settings. */
    var hiddenMinutes: Int
        get() = sp.getInt(HIDDEN_MINUTES, 10)
        set(v) = sp.edit { putInt(HIDDEN_MINUTES, v.coerceAtLeast(1)) }

    private val _hiddenUntil = MutableStateFlow(sp.getLong(HIDDEN_UNTIL, 0L))
    /** Until when (unix ms) hidden files show, on every Ring; 0 or past: hidden. */
    val hiddenUntil: StateFlow<Long> = _hiddenUntil.asStateFlow()

    fun setHiddenUntil(v: Long) {
        sp.edit { putLong(HIDDEN_UNTIL, v) }
        _hiddenUntil.value = v
    }

    /** Whether hidden files show now. */
    fun hiddenShown(): Boolean = hiddenUntil.value > System.currentTimeMillis()

    private companion object {
        const val HIDDEN_MINUTES = "hidden_minutes"
        const val HIDDEN_UNTIL = "hidden_until"
        const val TAG_GROUPS = "tag_groups"
        const val TAG_PICK = "tag_pick"
        const val DENSITY = "list_density"
        const val TRASH_ASK = "trash_ask"
        const val TRASH_MIN = "trash_min"
        const val MAP_GROUP_M = "map_group_m"
        const val BACKGROUND_ASKED = "background_asked"
        const val THEME = "theme"
        const val LEGACY_DARK = "dark_theme" // before The Mechanics
        const val OFFLOAD = "offload_threshold"
        const val SELECTED_RING = "selected_ring_id"
        const val LAST_SHARE_FOLDER = "last_share_folder"
        const val DEMO_MODE = "demo_mode"
        const val SOUND_BANDS = "sound_bands"
        const val SOUND_CUSTOM_HZ = "sound_custom_hz"
        const val SOUND_DETECTION = "sound_detection"
        const val SOUND_SOURCE = "sound_source"
        const val SOUND_RAW = "sound_raw_processing"
    }
}

/**
 * How tag chips filter: [ONE] — a tap shows the files with that tag, a tap on another switches
 * to it; [COMBINE] — a tap: files with it, again: files without it, again: let it go; several
 * tags work together.
 */
/** The file list: Standard rows (56 dp thumbnail), or Compact ones (40 dp, the state as its mark only). */
enum class ListDensity(val label: String) {
    STANDARD("Standard"),
    COMPACT("Compact"),
}

enum class TagPick(val label: String) {
    ONE("One tag"),
    COMBINE("Combine tags"),
}

/** When moving files to the Trash asks first. */
enum class TrashAsk(val label: String) {
    NEVER("Never"),
    MANY("For many files"),
    ALWAYS("Always"),
}
