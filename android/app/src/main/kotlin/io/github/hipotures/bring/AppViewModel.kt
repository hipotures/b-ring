package io.github.hipotures.bring

import io.github.hipotures.bring.ui.HIDDEN_TAG
import android.app.Application
import android.media.MediaScannerConnection
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import android.os.SystemClock
import android.util.Log
import android.widget.Toast
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import androidx.work.WorkInfo
import androidx.work.WorkManager
import coil3.SingletonImageLoader
import io.github.hipotures.bring.browser.Browse
import io.github.hipotures.bring.browser.TagFilter
import io.github.hipotures.bring.ffi.Entry
import io.github.hipotures.bring.ffi.FileQuery
import io.github.hipotures.bring.ffi.FileSort
import io.github.hipotures.bring.ffi.TagRule
import io.github.hipotures.bring.ffi.EntryState
import io.github.hipotures.bring.ffi.RingInfo
import io.github.hipotures.bring.ffi.VerifyReport
import io.github.hipotures.bring.ffi.WatchedFolder
import io.github.hipotures.bring.storage.StorageAccess
import io.github.hipotures.bring.sync.RouteStatus
import io.github.hipotures.bring.sync.SyncScheduler
import io.github.hipotures.bring.sync.SyncWorker
import io.github.hipotures.bring.sync.onUnmeteredWifi
import io.github.hipotures.bring.ui.ThemeChoice
import io.github.hipotures.bring.ui.learnTagColors
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.FlowPreview
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.conflate
import kotlinx.coroutines.flow.debounce
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.stateIn
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import java.io.File
import java.util.UUID

/** What the status bar shows about sync. */
data class SyncUi(
    val running: Boolean = false,
    val ringId: String? = null,
    val ringName: String? = null,
    val path: String? = null,
    val sent: Long = 0,
    val total: Long = 0,
    /** Files uploaded or uploading in this round. */
    val files: Int = 0,
    /** Bytes sent in this round, all files together. */
    val bytes: Long = 0,
)

/** App-wide state: multi-Ring pairing, routes, sync, storage and watched folders. */
@OptIn(FlowPreview::class)
class AppViewModel(app: Application) : AndroidViewModel(app) {
    private companion object {
        const val BROWSE_TAG = "BringBrowse"
    }

    private val bring = app.bring
    private val wm = WorkManager.getInstance(app)

    sealed interface Pairing {
        data object Loading : Pairing
        data object Unpaired : Pairing
        data class Paired(val rings: List<RingInfo>, val activeRingId: String) : Pairing {
            val active: RingInfo get() = rings.firstOrNull { it.ringId == activeRingId } ?: rings.first()
        }
    }

    private val _pairing = MutableStateFlow<Pairing>(Pairing.Loading)
    val pairing: StateFlow<Pairing> = _pairing.asStateFlow()

    /** Rings of the generated demo database (all shown as reachable over LAN). */
    private val demoDbRings = MutableStateFlow<Set<String>>(emptySet())

    val routes: StateFlow<Map<String, RouteStatus>> = combine(bring.prefs.demoMode, bring.routes, demoDbRings) { demo, real, db ->
        if (demo) DemoData.routes + db.associateWith { RouteStatus.LAN } else real
    }.stateIn(viewModelScope, SharingStarted.Eagerly, if (bring.prefs.demoMode.value) DemoData.routes else bring.routes.value)

    /** Route status of the currently selected Ring. */
    val route: StateFlow<RouteStatus> = combine(_pairing, routes) { p, map ->
        val id = (p as? Pairing.Paired)?.activeRingId ?: return@combine RouteStatus.UNKNOWN
        map[id] ?: RouteStatus.UNKNOWN
    }.stateIn(viewModelScope, SharingStarted.Eagerly, RouteStatus.UNKNOWN)

    private val _storageGranted = MutableStateFlow(StorageAccess.granted())
    val storageGranted: StateFlow<Boolean> = _storageGranted.asStateFlow()

    private val _folders = MutableStateFlow<List<WatchedFolder>>(emptyList())
    val folders: StateFlow<List<WatchedFolder>> = _folders.asStateFlow()

    private val _browse = MutableStateFlow<Browse?>(null)
    /** The folder the browser asked for, read from the index (not the whole index). */
    val browse: StateFlow<Browse?> = _browse.asStateFlow()

    private data class Want(
        val dir: String,
        val state: EntryState?,
        val limit: Int,
        val tags: TagFilter = TagFilter(),
        val trash: Boolean = false,
    )

    @Volatile private var want = Want("", null, 200)
    private var browseJob: Job? = null

    /**
     * The browser wants [dir] (a Ring path, "" for the root) filtered by [state], with [limit]
     * files; with [tags], the files that match them in [dir] and below; with [trash], the Ring's Trash.
     */
    fun showDir(dir: String, state: EntryState?, limit: Int, tags: TagFilter, trash: Boolean = false) {
        want = Want(dir, state, limit, tags, trash)
        reloadBrowse(withQueue = false)
    }

    /**
     * Re-reads what the browser last asked for, e.g. after a sync changed the index. The screen
     * gets the folder at once and each part as its query finishes: the folders, then the files,
     * then the counts and the queue. A folder already shown is kept while it refreshes, and
     * paging only fetches the files not shown yet.
     */
    private fun reloadBrowse(withQueue: Boolean = true) {
        val id = activeRingId() ?: return
        val w = want
        val requested = SystemClock.elapsedRealtime()
        browseJob?.cancel()
        browseJob = viewModelScope.launch(Dispatchers.IO) {
            val prev = _browse.value?.takeIf { it.ringId == id }
            val sameDir = prev != null && prev.dir == w.dir
            val same = sameDir && prev!!.state == w.state && prev.tagFilter == w.tags && prev.trash == w.trash && prev.ready
            // Anything else starts empty (but keeps what does not depend on the filter).
            var cur = if (same) prev!!.copy(limit = w.limit) else Browse(
                id, w.dir, w.state, w.limit,
                tagFilter = w.tags,
                trash = w.trash,
                trashCount = prev?.trashCount,
                counts = prev?.counts?.takeIf { sameDir },
                queued = prev?.queued,
                tags = prev?.tags,
            )
            fun publish(b: Browse, step: String) {
                ensureActive()
                if (activeRingId() != id) return
                cur = b
                _browse.value = b
                Log.d(BROWSE_TAG, "dir='${w.dir}' state=${w.state}: $step at +${SystemClock.elapsedRealtime() - requested} ms")
            }
            if (!same) publish(cur, "shown (loading)")

            val moon = if (isDemo()) bring.demoMoon() else bring.moon
            if (moon == null) {
                publish(DemoData.browse(id, w.dir, w.state, w.limit), "sample data")
                return@launch
            }
            val keep = same && !withQueue
            if (!keep || !cur.foldersReady) {
                val folders = if (!w.tags.isEmpty || w.trash) emptyList() else moon.foldersFor(id, w.dir, w.state)
                publish(cur.copy(folders = folders, foldersReady = true), "folders")
            }
            val have = if (keep) cur.files.size else 0
            if (!keep || !cur.filesReady || have < w.limit) {
                val more = (w.limit - have).coerceAtLeast(0).toUInt()
                val (page, total) = if (!w.tags.isEmpty || w.trash) {
                    val found = moon.findFilesFor(id, FileQuery(
                        dir = if (w.trash) "" else w.dir, deep = true, state = w.state, kind = null, ext = null, name = null,
                        tags = if (w.trash) emptyList() else w.tags.with,
                        withoutTags = if (w.trash) emptyList() else w.tags.without, trash = w.trash,
                        sort = FileSort.NEWEST, offset = have.toUInt(), limit = more,
                    ))
                    found.files to found.total
                } else {
                    moon.filesFor(id, w.dir, w.state, have.toUInt(), more).let { it.files to it.totalFiles }
                }
                publish(
                    cur.copy(files = (if (keep) cur.files else emptyList()) + page, total = total.toLong(), filesReady = true),
                    "files (${page.size}/$total)",
                )
            }
            if (withQueue || cur.tags == null) {
                runCatching { moon.tagColorsFor(id) }.getOrNull()?.let { learnTagColors(it) }
                publish(cur.copy(tags = runCatching { moon.tagsFor(id) }.getOrDefault(emptyList())), "tags")
            }
            if (withQueue || cur.trashCount == null) {
                publish(cur.copy(trashCount = runCatching { moon.trashCountFor(id).toLong() }.getOrDefault(0L)), "trash")
            }
            if (withQueue || !sameDir || cur.counts == null) {
                publish(cur.copy(counts = moon.dirCountsFor(id, w.dir)), "counts")
            }
            // The queue belongs to the Ring, not the folder; read it after a sync or a Ring change.
            if (withQueue || cur.queued == null) {
                publish(cur.copy(queued = moon.queuedFor(id)), "queued")
            }
        }
    }

    data class StatusMessage(val text: String, val isError: Boolean = false)

    private val _message = MutableStateFlow<StatusMessage?>(null)
    /** A one-line result of the last user action (errors flagged). */
    val message: StateFlow<StatusMessage?> = _message.asStateFlow()

    sealed interface VerifyState {
        data object Idle : VerifyState
        data object Running : VerifyState
        data class Done(val summary: String, val warning: Boolean = false) : VerifyState
        data class Failed(val error: String) : VerifyState
    }

    private val _verify = MutableStateFlow<VerifyState>(VerifyState.Idle)
    val verify: StateFlow<VerifyState> = _verify.asStateFlow()

    private val workInfos = wm.getWorkInfosByTagFlow(SyncScheduler.TAG)
        .stateIn(viewModelScope, SharingStarted.Eagerly, emptyList())

    val sync: StateFlow<SyncUi> = combine(bring.prefs.demoMode, bring.activeSync, workInfos) { demo, live, infos ->
        if (demo) SyncUi() else if (live.running) live else syncUi(infos)
    }
        .distinctUntilChanged()
        .stateIn(viewModelScope, SharingStarted.WhileSubscribed(5_000), SyncUi())

    private val _syncError = MutableStateFlow<String?>(null)
    /** Error of the last round that ended while the app watched, if it failed. */
    val syncError: StateFlow<String?> = _syncError.asStateFlow()

    /** Finished rounds, newest first, and the end of the last check. */
    val rounds = combine(bring.prefs.demoMode, app.bring.syncLog.rounds) { demo, real ->
        if (demo) DemoData.rounds() else real
    }.stateIn(viewModelScope, SharingStarted.Eagerly, app.bring.syncLog.rounds.value)

    val lastChecked = combine(bring.prefs.demoMode, app.bring.syncLog.lastChecked) { demo, real ->
        if (demo) System.currentTimeMillis() - 4 * 60_000L else real
    }.stateIn(viewModelScope, SharingStarted.Eagerly, app.bring.syncLog.lastChecked.value)

    /** Bumped when a sync round ends, so lists reload. */
    val syncFinished = MutableStateFlow(0)

    private val networkChanged = MutableSharedFlow<Unit>(extraBufferCapacity = 1)
    private val networkCallback = object : ConnectivityManager.NetworkCallback() {
        override fun onAvailable(network: Network) { networkChanged.tryEmit(Unit) }
        override fun onLost(network: Network) { networkChanged.tryEmit(Unit) }
        override fun onCapabilitiesChanged(network: Network, caps: NetworkCapabilities) {
            networkChanged.tryEmit(Unit)
        }
    }

    /**
     * Shows hidden files for the minutes set in Settings, or ([on] false) hides them now;
     * on every Ring, and the lists reload.
     */
    fun showHidden(on: Boolean) {
        val until = if (on) System.currentTimeMillis() + bring.prefs.hiddenMinutes * 60_000L else 0L
        bring.prefs.setHiddenUntil(until)
        viewModelScope.launch(Dispatchers.IO) {
            bring.moon.setHiddenShownUntil(until)
            bring.demoMoon()?.setHiddenShownUntil(until)
            reloadBrowse()
        }
    }

    init {
        refresh()
        app.getSystemService(ConnectivityManager::class.java)
            ?.registerDefaultNetworkCallback(networkCallback)
        viewModelScope.launch {
            networkChanged.debounce(1_000).collect { probeAllRoutes() }
        }
        viewModelScope.launch { trackRounds() }
        viewModelScope.launch {
            syncFinished.collect {
                loadEntries()
                loadFolders()
                reloadRings()
            }
        }
        // Reload once a round starts (so newly scanned local files appear while
        // large files are still hashing) and as uploads move from file to file.
        viewModelScope.launch {
            sync.map { it.running }.distinctUntilChanged().collect { running ->
                if (running) {
                    delay(1_000)
                    loadEntries()
                }
            }
        }
        viewModelScope.launch {
            sync.map { it.path }.distinctUntilChanged().conflate().collect { path ->
                if (path != null) {
                    loadEntries()
                    delay(1_500)
                }
            }
        }
    }

    override fun onCleared() {
        getApplication<Application>().getSystemService(ConnectivityManager::class.java)
            ?.unregisterNetworkCallback(networkCallback)
    }

    private fun activeRingId(): String? = (_pairing.value as? Pairing.Paired)?.activeRingId

    private fun isDemo(): Boolean = bring.prefs.demoMode.value

    fun setDemoMode(enabled: Boolean) {
        bring.prefs.setDemoMode(enabled)
        _verify.value = VerifyState.Idle
        _message.value = null
        refresh()
    }

    /**
     * Demo data: the generated `demo.db` when it is on the phone (read through its own
     * [Moon], like real data), otherwise the small hand-made [DemoData] sample.
     */
    private fun loadDemo(ringId: String?) {
        val moon = bring.demoMoon()
        if (moon == null) {
            demoDbRings.value = emptySet()
            val active = ringId ?: DemoData.RING_HOME_NAS
            _pairing.value = Pairing.Paired(DemoData.rings, active)
            _folders.value = DemoData.foldersFor(active)
            reloadBrowse()
            return
        }
        viewModelScope.launch(Dispatchers.IO) {
            val rings = runCatching { moon.rings() }.getOrDefault(emptyList())
            if (rings.isEmpty()) return@launch
            val active = ringId?.takeIf { id -> rings.any { it.ringId == id } } ?: rings.first().ringId
            val folders = runCatching { moon.watchedFoldersFor(active) }.getOrDefault(emptyList())
            if (!isDemo()) return@launch
            demoDbRings.value = rings.mapTo(HashSet()) { it.ringId }
            _pairing.value = Pairing.Paired(rings, active)
            _folders.value = folders
            reloadBrowse()
        }
    }

    fun refresh() {
        if (isDemo()) {
            loadDemo(null)
            return
        }
        viewModelScope.launch(Dispatchers.IO) {
            val all = runCatching { bring.moon.rings() }.getOrDefault(emptyList())
            if (all.size == 1) {
                bring.tokens.migrateLegacy(all.first().ringId)?.let {
                    bring.moon.setRingToken(all.first().ringId, it)
                }
            }
            val valid = all.filter { r ->
                val tok = bring.tokens.load(r.ringId)
                if (tok != null) bring.moon.setRingToken(r.ringId, tok)
                tok != null
            }
            if (valid.isNotEmpty()) {
                val chosen = bring.prefs.selectedRingId?.takeIf { id -> valid.any { it.ringId == id } }
                    ?: valid.first().ringId
                bring.prefs.selectedRingId = chosen
                _pairing.value = Pairing.Paired(valid, chosen)
                SyncScheduler.schedulePeriodic(getApplication())
                SyncScheduler.watchMedia(getApplication())
                loadFolders(chosen)
                loadEntries(chosen)
                probeAllRoutes()
            } else {
                _pairing.value = Pairing.Unpaired
                _folders.value = emptyList()
                _browse.value = null
            }
        }
    }

    /** Switches the active Ring across Browser and Settings. */
    fun selectRing(ringId: String) {
        val current = _pairing.value as? Pairing.Paired ?: return
        if (current.activeRingId == ringId) return
        if (current.rings.none { it.ringId == ringId }) return
        if (isDemo()) {
            _pairing.value = current.copy(activeRingId = ringId)
            _verify.value = VerifyState.Idle
            _message.value = null
            loadDemo(ringId)
            return
        }
        bring.prefs.selectedRingId = ringId
        _pairing.value = current.copy(activeRingId = ringId)
        _verify.value = VerifyState.Idle
        _message.value = null
        loadFolders(ringId)
        loadEntries(ringId)
        if ((bring.routes.value[ringId] ?: RouteStatus.UNKNOWN) == RouteStatus.UNKNOWN) {
            probeRoute(ringId)
        }
    }

    /** Called on resume: the user may have granted access in Settings. */
    fun onResume() {
        _storageGranted.value = StorageAccess.granted()
        if (isDemo()) return
        if (_pairing.value is Pairing.Paired) {
            networkChanged.tryEmit(Unit)
            loadEntries()
            if (System.currentTimeMillis() - bring.syncLog.lastChecked.value > 60_000) {
                SyncScheduler.syncSoon(getApplication())
            }
        }
    }

    fun onPaired(ring: RingInfo) {
        viewModelScope.launch(Dispatchers.IO) {
            val all = runCatching { bring.moon.rings() }.getOrDefault(listOf(ring))
                .filter { bring.tokens.load(it.ringId) != null }
            val list = all.ifEmpty { listOf(ring) }
            bring.prefs.selectedRingId = ring.ringId
            _pairing.value = Pairing.Paired(list, ring.ringId)
            _verify.value = VerifyState.Idle
            SyncScheduler.schedulePeriodic(getApplication())
            SyncScheduler.watchMedia(getApplication())
            loadFolders(ring.ringId)
            loadEntries(ring.ringId)
            // First listing of the newly paired Ring right away, over whichever route works.
            SyncScheduler.syncNow(getApplication(), ringId = ring.ringId)
            probeRoute(ring.ringId)
        }
    }

    fun renameRing(ringId: String, name: String) = action {
        val updated = bring.moon.renameRing(ringId, name)
        val cur = _pairing.value as? Pairing.Paired
        if (cur != null) {
            _pairing.value = cur.copy(
                rings = cur.rings.map { if (it.ringId == ringId) updated else it },
            )
        }
        null
    }

    fun renameDevice(ringId: String, name: String) = action {
        val updated = bring.moon.renameDeviceFor(ringId, name)
        val cur = _pairing.value as? Pairing.Paired
        if (cur != null) {
            _pairing.value = cur.copy(
                rings = cur.rings.map { if (it.ringId == ringId) updated else it },
            )
        }
        loadFolders(ringId)
        loadEntries(ringId)
        "Device renamed to ${updated.deviceSlug}"
    }

    /** Reloads the current folder view (the index may have changed). */
    @Suppress("UNUSED_PARAMETER")
    fun loadEntries(ringId: String? = null) = reloadBrowse()

    private fun reloadRings() {
        if (isDemo()) return
        viewModelScope.launch(Dispatchers.IO) {
            val cur = _pairing.value as? Pairing.Paired ?: return@launch
            val fresh = runCatching { bring.moon.rings() }.getOrDefault(emptyList())
                .filter { bring.tokens.load(it.ringId) != null }
            if (!isDemo() && fresh.isNotEmpty()) {
                val active = cur.activeRingId.takeIf { id -> fresh.any { it.ringId == id } }
                    ?: fresh.first().ringId
                _pairing.value = Pairing.Paired(fresh, active)
            }
        }
    }

    private fun probeAllRoutes() {
        if (isDemo()) return
        val rings = (_pairing.value as? Pairing.Paired)?.rings ?: return
        rings.forEach { probeRoute(it.ringId) }
    }

    private fun probeRoute(ringId: String) {
        viewModelScope.launch(Dispatchers.IO) {
            if (_pairing.value !is Pairing.Paired) return@launch
            val wifi = getApplication<Application>().onUnmeteredWifi()
            val t0 = SystemClock.elapsedRealtime()
            val result = runCatching { RouteStatus.of(bring.moon.selectRouteFor(ringId, wifi)) }
            Log.i(TAG, "route[$ringId]: unmeteredWifi=$wifi -> $result in ${SystemClock.elapsedRealtime() - t0} ms")
            bring.setRoute(ringId, result.getOrDefault(RouteStatus.OFFLINE))
        }
    }

    fun recheckRoute() {
        if (isDemo()) return
        val id = activeRingId() ?: return
        bring.setRoute(id, RouteStatus.UNKNOWN)
        probeRoute(id)
    }

    fun syncNow() {
        if (isDemo()) return
        _syncError.value = null
        SyncScheduler.syncNow(getApplication(), ringId = activeRingId())
    }

    /**
     * Full check & repair for the active Ring: asks the Ring to rescan missing
     * hashes/thumbnails, re-reads the Ring index from seq 0, rescans watched
     * folders, clears empty cached thumbnails and retries queued uploads.
     */
    fun verifySync() {
        if (isDemo()) {
            _message.value = StatusMessage("Demo mode is active")
            return
        }
        if (_verify.value is VerifyState.Running) return
        val id = activeRingId() ?: return
        _verify.value = VerifyState.Running
        viewModelScope.launch(Dispatchers.IO) {
            val app = getApplication<Application>()
            _verify.value = try {
                bring.syncMutex.withLock {
                    val route = bring.moon.selectRouteFor(id, app.onUnmeteredWifi())
                    bring.setRoute(id, RouteStatus.of(route))
                    if (route == null) {
                        VerifyState.Failed("Ring unreachable")
                    } else {
                        File(app.cacheDir, "thumbs").listFiles()
                            ?.filter { it.isFile && it.length() == 0L }
                            ?.forEach { it.delete() }
                        val r = bring.moon.verifySyncFor(id)
                        SingletonImageLoader.get(app).memoryCache?.clear()
                        reloadBrowse()
                        if (r.queued > 0u) SyncScheduler.syncNow(app, ringId = id)
                        VerifyState.Done(
                            summary = formatVerifyReport(r),
                            warning = r.missingThumbs > 0u || r.queued > 0u,
                        )
                    }
                }
            } catch (e: Exception) {
                VerifyState.Failed(e.describe())
            }
        }
    }

    private fun formatVerifyReport(r: VerifyReport): String = buildList {
        add("${r.totalEntries} files indexed")
        if (r.thumbsUpdated > 0u) add("${r.thumbsUpdated} thumbs refreshed")
        if (r.ringQueued > 0u) add("${r.ringQueued} queued on Ring")
        if (r.missingThumbs > 0u) add("${r.missingThumbs} thumbs still missing")
        val localChanges = r.scan.newFiles + r.scan.changed + r.scan.gone
        if (localChanges > 0u) add("$localChanges local changes found")
        if (r.retried > 0u) add("${r.retried} retries reset")
        if (r.queued > 0u) add("${r.queued} queued to upload")
        if (r.thumbsUpdated == 0u && r.missingThumbs == 0u && localChanges == 0u && r.queued == 0u) {
            add("everything in sync")
        }
    }.joinToString(" · ")

    /**
     * Detects the end of each round from state transitions seen in this
     * session: a one-time request reaching a final state, or the periodic
     * request going from RUNNING back to ENQUEUED.
     */
    private suspend fun trackRounds() {
        val active = mutableSetOf<UUID>()
        val running = mutableSetOf<UUID>()
        workInfos.collect { infos ->
            var ended = false
            for (i in infos) {
                when {
                    i.state == WorkInfo.State.RUNNING -> {
                        active += i.id
                        running += i.id
                    }
                    i.state.isFinished -> if (active.remove(i.id)) {
                        running.remove(i.id)
                        ended = true
                        _syncError.value = i.outputData.getString(SyncWorker.KEY_ERROR)
                    }
                    else -> {
                        if (running.remove(i.id)) ended = true
                        active += i.id
                    }
                }
            }
            if (ended) syncFinished.value++
        }
    }

    /**
     * Deletes the local copies of synced files; they stay on the Ring and
     * become remote-only. Skips files another Ring still needs to upload.
     */
    fun freeLocal(files: List<Entry>) {
        if (isDemo()) return
        viewModelScope.launch(Dispatchers.IO) {
            val text = try {
                val r = bring.moon.freeLocal(files.map { it.id })
                val paths = files.mapNotNull { it.localPath }.filter { !File(it).exists() }
                if (paths.isNotEmpty()) MediaScannerConnection.scanFile(getApplication(), paths.toTypedArray(), null, null)
                buildString {
                    val n = r.freed.toInt()
                    append("Removed $n ${if (n == 1) "file" else "files"} from the phone (${formatBytes(r.freedBytes)})")
                    if (r.skipped > 0u) append(" · ${r.skipped} skipped: changed, pending or needed by another Ring")
                }
            } catch (e: Exception) {
                e.describe()
            }
            loadEntries()
            withContext(Dispatchers.Main) { Toast.makeText(getApplication(), text, Toast.LENGTH_LONG).show() }
        }
    }

    /**
     * [tag] on (or off) [files]; then the list is read again. Files not on the Ring yet are
     * left out. The answer is shown as a toast.
     */
    fun tagFiles(files: List<Entry>, tag: String, add: Boolean, then: () -> Unit = {}) {
        if (isDemo() || files.isEmpty()) return
        val id = files.first().ringId
        tagCall(then) {
            val r = bring.moon.tagEntriesFor(id, files.map { it.id }, tag, add)
            buildString {
                val n = r.changed.toInt()
                append(if (add) "Tagged $n ${if (n == 1) "file" else "files"} “$tag”" else "“$tag” taken off $n ${if (n == 1) "file" else "files"}")
                if (r.notOnRing > 0u) append(" · ${r.notOnRing} not on the Ring yet")
            }
        }
    }

    /** Files and whole folders ([dirs], Ring paths) get [tag]; a folder's later files get it too. */
    fun tagItems(files: List<Entry>, dirs: List<String>, tag: String, then: () -> Unit = {}) {
        if (isDemo() || (files.isEmpty() && dirs.isEmpty())) return
        val id = activeRingId() ?: return
        tagCall(then) {
            val n = files.takeIf { it.isNotEmpty() }
                ?.let { bring.moon.tagEntriesFor(id, it.map { e -> e.id }, tag, true).changed.toInt() } ?: 0
            dirs.forEach { bring.moon.tagFolderFor(id, it, tag) }
            "Tagged “$tag”: ${itemsCount(n, dirs.size)}"
        }
    }

    /** The tags [files] and whole folders [dirs] have, each with how many of them have it. */
    suspend fun itemsTags(files: List<Entry>, dirs: List<String>): List<Pair<String, Int>> = withContext(Dispatchers.IO) {
        val id = activeRingId() ?: return@withContext emptyList()
        if (isDemo()) return@withContext emptyList()
        val n = mutableMapOf<String, Int>()
        if (files.isNotEmpty()) {
            bring.moon.tagsOfEntries(files.map { it.id }).forEach { n[it.value] = it.files.toInt() }
        }
        if (dirs.isNotEmpty()) {
            bring.moon.tagRulesFor(id).filter { it.folder && it.dir in dirs }
                .groupBy { it.tag }
                .forEach { (t, r) -> n[t] = (n[t] ?: 0) + r.map { it.dir }.distinct().size }
        }
        n.toList().sortedBy { it.first.lowercase() }
    }

    /**
     * Gives [add] to [files] and whole folders [dirs] and takes [remove] off them (a folder's
     * tag off the folder).
     */
    fun saveItemsTags(files: List<Entry>, dirs: List<String>, add: List<String>, remove: List<String>, then: () -> Unit = {}) {
        if (isDemo() || (files.isEmpty() && dirs.isEmpty()) || (add.isEmpty() && remove.isEmpty())) return
        val id = activeRingId() ?: return
        tagCall(then) {
            val ids = files.map { it.id }
            remove.forEach { t ->
                if (ids.isNotEmpty()) bring.moon.tagEntriesFor(id, ids, t, false)
                if (dirs.isNotEmpty()) bring.moon.tagRulesFor(id)
                    .filter { it.folder && it.tag == t && it.dir in dirs }
                    .forEach { bring.moon.deleteTagRuleFor(id, it.id) }
            }
            add.forEach { t ->
                if (ids.isNotEmpty()) bring.moon.tagEntriesFor(id, ids, t, true)
                dirs.forEach { bring.moon.tagFolderFor(id, it, t) }
            }
            listOfNotNull(
                add.takeIf { it.isNotEmpty() }?.joinToString(", ", "Tagged ") { "“$it”" },
                remove.takeIf { it.isNotEmpty() }?.joinToString(", ", "took off ") { "“$it”" },
            ).joinToString(" · ") + ": ${itemsCount(files.size, dirs.size)}"
        }
    }

    /** Something just done that can be undone for a few seconds (the Trash). */
    /** [batch] undoes the files' change; [back] what folders did (they are rules, not batches). */
    data class UndoOffer(val text: String, val ringId: String, val batch: Long?, val back: (() -> Unit)? = null)

    private val _undo = MutableStateFlow<UndoOffer?>(null)
    val undo: StateFlow<UndoOffer?> = _undo.asStateFlow()

    fun dismissUndo(offer: UndoOffer) {
        _undo.compareAndSet(offer, null)
    }

    /**
     * Moves [files] to the Ring's Trash (or back out of it): the Trash tag on or off, nothing
     * moves. Offers Undo; [then] runs when it is done.
     */
    fun trashFiles(files: List<Entry>, add: Boolean, then: () -> Unit = {}) {
        if (isDemo() || files.isEmpty()) return
        val id = files.first().ringId
        trashCall(id, then) {
            val r = bring.moon.tagEntriesFor(id, files.map { it.id }, TRASH_TAG, add)
            val name = files.singleOrNull()?.ringPath?.substringAfterLast('/')
            val what = name ?: "${r.changed} ${if (r.changed == 1uL) "file" else "files"}"
            UndoOffer(if (add) "Moved to the Trash: $what" else "Restored: $what", id, r.batch)
        }
    }

    /**
     * [tag] on Ring files by their Ring file ids (the map's files, listed here or not): Trash
     * and Hidden too. Offers Undo; [then] runs when it is done.
     */
    fun tagRingFiles(ringId: String, fileIds: List<Long>, tag: String, then: () -> Unit = {}) {
        if (isDemo() || fileIds.isEmpty()) return
        trashCall(ringId, then) {
            val r = bring.moon.tagRingFilesFor(ringId, fileIds, tag, true)
            val n = "${r.changed} ${if (r.changed == 1uL) "file" else "files"}"
            UndoOffer(
                when (tag) {
                    TRASH_TAG -> "Moved to the Trash: $n"
                    HIDDEN_TAG -> "Hidden: $n"
                    else -> "Tagged “$tag”: $n"
                },
                ringId,
                r.batch,
            )
        }
    }

    /** Takes every file out of the active Ring's Trash. */
    fun restoreAll(then: () -> Unit = {}) {
        val id = activeRingId() ?: return
        if (isDemo()) return
        trashCall(id, then) {
            val n = bring.moon.trashCountFor(id)
            val all = bring.moon.findFilesFor(id, FileQuery(
                dir = "", deep = true, state = null, kind = null, ext = null, name = null,
                tags = emptyList(), withoutTags = emptyList(), trash = true,
                sort = FileSort.NEWEST, offset = 0u, limit = n.toUInt(),
            )).files
            val r = bring.moon.tagEntriesFor(id, all.map { it.id }, TRASH_TAG, false)
            val folders = runCatching { bring.moon.trashedFoldersFor(id) }.getOrDefault(emptyList())
            folders.forEach { bring.moon.deleteTagRuleFor(id, it.id) }
            UndoOffer("Restored ${itemsCount(all.size, folders.size)}", id, r.batch,
                back = { folders.forEach { bring.moon.trashFolderFor(id, it.dir) } }.takeIf { folders.isNotEmpty() })
        }
    }

    fun undo(offer: UndoOffer) {
        _undo.compareAndSet(offer, null)
        if (offer.batch == null && offer.back == null) return
        tagCall {
            offer.batch?.let { bring.moon.undoTagsFor(offer.ringId, it) }
            offer.back?.invoke()
            "Undone"
        }
    }

    /**
     * Files and whole folders ([dirs], Ring paths) into the Trash: a folder with all in it,
     * also what comes into it later. One Undo for both.
     */
    fun trashItems(files: List<Entry>, dirs: List<String>, then: () -> Unit = {}) {
        if (isDemo() || (files.isEmpty() && dirs.isEmpty())) return
        val id = activeRingId() ?: return
        trashCall(id, then) {
            val batch = files.takeIf { it.isNotEmpty() }
                ?.let { bring.moon.tagEntriesFor(id, it.map { e -> e.id }, TRASH_TAG, true).batch }
            val rules = dirs.mapNotNull { bring.moon.trashFolderFor(id, it).rule }
            UndoOffer("Moved to the Trash: ${items(files.size, dirs.size, files.singleOrNull()?.ringPath ?: dirs.singleOrNull())}", id, batch,
                back = { rules.forEach { bring.moon.deleteTagRuleFor(id, it) } }.takeIf { rules.isNotEmpty() })
        }
    }

    /** Files and folders ([folders], from [trashedFolders]) out of the Trash. */
    fun restoreItems(files: List<Entry>, folders: List<TagRule>, then: () -> Unit = {}) {
        if (isDemo() || (files.isEmpty() && folders.isEmpty())) return
        val id = activeRingId() ?: return
        trashCall(id, then) {
            val batch = files.takeIf { it.isNotEmpty() }
                ?.let { bring.moon.tagEntriesFor(id, it.map { e -> e.id }, TRASH_TAG, false).batch }
            folders.forEach { bring.moon.deleteTagRuleFor(id, it.id) }
            UndoOffer("Restored: ${items(files.size, folders.size, files.singleOrNull()?.ringPath ?: folders.singleOrNull()?.dir)}", id, batch,
                back = { folders.forEach { bring.moon.trashFolderFor(id, it.dir) } }.takeIf { folders.isNotEmpty() })
        }
    }

    /** The active Ring's folders in the Trash; null when the Ring cannot say (offline). */
    suspend fun trashedFolders(): List<TagRule>? = withContext(Dispatchers.IO) {
        val id = activeRingId() ?: return@withContext null
        if (isDemo()) return@withContext emptyList()
        runCatching { bring.moon.trashedFoldersFor(id) }.getOrNull()
    }

    private fun items(files: Int, folders: Int, only: String?): String =
        if (files + folders == 1 && only != null) only.substringAfterLast('/') else itemsCount(files, folders)

    private fun trashCall(ringId: String, then: () -> Unit, call: () -> UndoOffer) {
        viewModelScope.launch(Dispatchers.IO) {
            val offer = try { call() } catch (e: Exception) { fail(e); null }
            reloadBrowse()
            withContext(Dispatchers.Main) {
                if (offer != null) _undo.value = offer
                then()
            }
        }
    }

    private suspend fun fail(e: Exception) = withContext(Dispatchers.Main) {
        Toast.makeText(getApplication(), e.describe(), Toast.LENGTH_LONG).show()
    }

    /** Turns what the active Ring shows on or off (for all its devices); null leaves one as it is. */
    fun setRingSettings(showTags: Boolean? = null, showTrash: Boolean? = null) = action {
        val id = activeRingId() ?: return@action null
        val info = bring.moon.setRingSettingsFor(id, showTags, showTrash)
        val cur = _pairing.value as? Pairing.Paired
        if (cur != null) {
            _pairing.value = cur.copy(rings = cur.rings.map { if (it.ringId == id) info else it })
        }
        reloadBrowse()
        null
    }

    /** Tags [dir] (a Ring folder): every file in it and below gets [tag], also later ones. */
    fun tagFolder(dir: String, tag: String) {
        val id = activeRingId() ?: return
        if (isDemo()) return
        tagCall {
            val r = bring.moon.tagFolderFor(id, dir, tag)
            "“$tag” on ${r.changed} ${if (r.changed == 1uL) "file" else "files"}; files added later get it too"
        }
    }

    /** The folder tags given to [dir] itself and to the folders above it. */
    suspend fun folderTags(dir: String): List<TagRule> = withContext(Dispatchers.IO) {
        val id = activeRingId() ?: return@withContext emptyList()
        if (isDemo()) return@withContext emptyList()
        bring.moon.tagRulesFor(id).filter { it.folder && (it.dir == dir || dir.startsWith("${it.dir}/")) }
    }

    fun deleteTagRule(rule: TagRule) {
        val id = activeRingId() ?: return
        tagCall {
            val r = bring.moon.deleteTagRuleFor(id, rule.id)
            "“${rule.tag}” removed from ${rule.dir}: ${r.changed} ${if (r.changed == 1uL) "file" else "files"} lost it"
        }
    }

    private fun tagCall(then: () -> Unit = {}, call: () -> String) {
        viewModelScope.launch(Dispatchers.IO) {
            val text = try { call() } catch (e: Exception) { e.describe() }
            reloadBrowse()
            withContext(Dispatchers.Main) {
                Toast.makeText(getApplication(), text, Toast.LENGTH_LONG).show()
                then()
            }
        }
    }

    fun cancelSync() {
        wm.cancelUniqueWork(SyncScheduler.MANUAL)
    }

    private fun loadFolders(ringId: String? = null) {
        if (isDemo()) return
        viewModelScope.launch(Dispatchers.IO) {
            val id = ringId ?: activeRingId() ?: return@launch
            val list = runCatching { bring.moon.watchedFoldersFor(id) }.getOrDefault(emptyList())
            if (!isDemo() && activeRingId() == id) _folders.value = list
        }
    }

    fun addFolder(localDir: String) = action {
        val id = activeRingId() ?: return@action null
        bring.moon.addWatchedFolderFor(id, localDir, null)
        val list = runCatching { bring.moon.watchedFoldersFor(id) }.getOrDefault(emptyList())
        if (activeRingId() == id) _folders.value = list
        // Scan right away (fast stat-only walk, no hashing) so the new folder
        // and its files appear on Home immediately before hashing/upload begins.
        if (!bring.syncMutex.isLocked) {
            runCatching { bring.moon.scanLocalFor(id) }
            reloadBrowse()
        }
        SyncScheduler.syncNow(getApplication(), queueAfter = true, ringId = id)
        "Watching $localDir"
    }

    fun removeFolder(folderId: Long) = action {
        val id = activeRingId() ?: return@action null
        bring.moon.removeWatchedFolder(folderId)
        val list = runCatching { bring.moon.watchedFoldersFor(id) }.getOrDefault(emptyList())
        if (activeRingId() == id) _folders.value = list
        loadEntries(id)
        null
    }

    fun setOffloadThreshold(bytes: ULong) = action {
        val id = activeRingId() ?: return@action null
        bring.moon.setRingOffloadThreshold(id, bytes)
        val cur = _pairing.value as? Pairing.Paired
        if (cur != null) {
            _pairing.value = cur.copy(
                rings = cur.rings.map { if (it.ringId == id) it.copy(offloadThresholdBytes = bytes) else it },
            )
        }
        null
    }

    fun setTheme(choice: ThemeChoice) = bring.prefs.setTheme(choice)

    /** Forgets the given Ring and its index; other Rings and local files are untouched. */
    fun forget(ringId: String) = action {
        bring.moon.forgetRingById(ringId)
        bring.tokens.remove(ringId)
        bring.removeRoute(ringId)
        val remaining = runCatching { bring.moon.rings() }.getOrDefault(emptyList())
            .filter { bring.tokens.load(it.ringId) != null }
        if (remaining.isEmpty()) {
            SyncScheduler.cancelAll(getApplication())
            bring.prefs.selectedRingId = null
            _folders.value = emptyList()
            _browse.value = null
            _pairing.value = Pairing.Unpaired
        } else {
            val next = remaining.first().ringId
            bring.prefs.selectedRingId = next
            _pairing.value = Pairing.Paired(remaining, next)
            _verify.value = VerifyState.Idle
            loadFolders(next)
            loadEntries(next)
        }
        null
    }

    fun clearMessage() {
        _message.value = null
    }

    /** Runs [block] on IO; its result (or error) becomes [message]. */
    private fun action(block: suspend () -> String?) {
        if (isDemo()) {
            _message.value = StatusMessage("Demo mode is active")
            return
        }
        viewModelScope.launch(Dispatchers.IO) {
            _message.value = try {
                block()?.let { StatusMessage(it, isError = false) }
            } catch (e: Exception) {
                StatusMessage(e.describe(), isError = true)
            }
        }
    }

    private fun syncUi(infos: List<WorkInfo>): SyncUi {
        val running = infos.filter { it.state == WorkInfo.State.RUNNING }
        val active = running.firstOrNull { it.progress.getString(SyncWorker.KEY_PATH) != null }
            ?: running.firstOrNull()
        val p = active?.progress
        return SyncUi(
            running = active != null,
            ringId = p?.getString(SyncWorker.KEY_RING_ID),
            ringName = p?.getString(SyncWorker.KEY_RING_NAME),
            path = p?.getString(SyncWorker.KEY_PATH),
            sent = p?.getLong(SyncWorker.KEY_SENT, 0) ?: 0,
            total = p?.getLong(SyncWorker.KEY_TOTAL, 0) ?: 0,
            files = p?.getInt(SyncWorker.KEY_FILES, 0) ?: 0,
            bytes = p?.getLong(SyncWorker.KEY_BYTES, 0) ?: 0,
        )
    }
}

private const val TAG = "bring"

/** The Ring's one Trash tag (its kind makes it the Trash). */
const val TRASH_TAG = "Trash"

/** "3 files", "1 folder and 2 files". */
fun itemsCount(files: Int, folders: Int): String = listOfNotNull(
    folders.takeIf { it > 0 }?.let { "$it ${if (it == 1) "folder" else "folders"}" },
    files.takeIf { it > 0 || folders == 0 }?.let { "$it ${if (it == 1) "file" else "files"}" },
).joinToString(" and ")
