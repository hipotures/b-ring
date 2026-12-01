package io.github.hipotures.bring.settings

import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.style.TextOverflow
import androidx.lifecycle.compose.LifecycleResumeEffect
import io.github.hipotures.bring.bring
import io.github.hipotures.bring.ui.Group
import io.github.hipotures.bring.ui.Panel
import io.github.hipotures.bring.ui.PlateMark
import io.github.hipotures.bring.ui.RowDivider
import io.github.hipotures.bring.ui.StatusPlate
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONObject
import themechanics.compose.Tm
import themechanics.compose.TmDimens
import java.text.NumberFormat

/** One background job of the Ring (`GET /jobs`). */
private data class JobRow(
    val id: String,
    val title: String,
    val state: String,
    val paused: Boolean,
    val pending: Long,
    val done: Long,
    val waiting: Long,
    val ignored: Long,
    val errors: Long,
    val perMinute: Long,
)

private data class JobsInfo(val jobs: List<JobRow>, val newSchemas: Long)

private fun parseJobs(text: String): JobsInfo {
    val o = JSONObject(text)
    val arr = o.getJSONArray("jobs")
    val jobs = (0 until arr.length()).map { i ->
        val j = arr.getJSONObject(i)
        JobRow(
            id = j.getString("id"),
            title = j.getString("title"),
            state = j.getString("state"),
            paused = j.optBoolean("paused"),
            pending = j.optLong("pending"),
            done = j.optLong("done"),
            waiting = j.optLong("waiting"),
            ignored = j.optLong("ignored"),
            errors = j.optLong("errors"),
            perMinute = j.optLong("per_minute"),
        )
    }
    return JobsInfo(jobs, o.optLong("new_schemas"))
}

private val nf: NumberFormat = NumberFormat.getIntegerInstance()

private fun JobRow.line(): String = buildList {
    if (id == "hash") {
        add("${nf.format(done)} done")
        if (pending > 0) add("${nf.format(pending)} queued")
    } else if (id == "library") {
        add("${nf.format(done)} ${if (done == 1L) "file" else "files"}")
        if (pending > 0) add("${nf.format(pending)} to scan")
    } else {
        add("${nf.format(done)} / ${nf.format(done + pending + waiting + ignored + errors)}")
        if (waiting > 0) add("${nf.format(waiting)} wait")
        if (ignored > 0) add("${nf.format(ignored)} ignored")
    }
    if (perMinute > 0) add("${nf.format(perMinute)}/min")
    if (errors > 0) add("${nf.format(errors)} ${if (errors == 1L) "error" else "errors"}")
}.joinToString(" · ")

/**
 * The Ring's background jobs (hashes, thumbnails, metadata): state and
 * progress, refreshed while the screen is on; pause and resume. Schemas
 * are decided in the browser, so a new one is only counted here.
 */
@Composable
fun RingJobsPanel(ringId: String) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var info by remember(ringId) { mutableStateOf<JobsInfo?>(null) }

    suspend fun call(method: String, path: String, body: String? = null): String? = withContext(Dispatchers.IO) {
        runCatching { context.bring.moon.ringJobsApi(ringId, method, path, body) }.getOrNull()
    }

    LifecycleResumeEffect(ringId) {
        val job = scope.launch {
            while (isActive) {
                val text = call("GET", "/jobs")
                val parsed = text?.let { runCatching { parseJobs(it) }.getOrNull() }
                if (parsed != null) info = parsed
                delay(if (parsed?.jobs?.any { it.state == "running" } == true) 2_000 else 6_000)
            }
        }
        onPauseOrDispose { job.cancel() }
    }

    // An old Ring, or one out of reach: nothing until it answers.
    val cur = info ?: return
    Panel(
        title = "Jobs",
        trailing = {
            if (cur.newSchemas > 0) {
                StatusPlate("${cur.newSchemas} new schema${if (cur.newSchemas == 1L) "" else "s"}", PlateMark.WARNING, small = true)
            }
        },
    ) {
        if (cur.newSchemas > 0) {
            Text(
                "Decide in the browser: Ring settings → Schemas.",
                style = Tm.text.code,
                color = Tm.colors.text2,
            )
        }
        Group {
            cur.jobs.forEachIndexed { i, j ->
                if (i > 0) RowDivider()
                Row(
                    Modifier.fillMaxWidth().padding(start = TmDimens.cellPadX),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    val (label, mark) = when (j.state) {
                        "running" -> "Running" to PlateMark.ACTIVE
                        "queued" -> "Queued" to PlateMark.PENDING
                        "paused" -> "Paused" to PlateMark.WARNING
                        else -> "Idle" to PlateMark.COMPLETE
                    }
                    StatusPlate(label, mark, Modifier.width(TmDimens.space3 * 7), small = true)
                    Column(Modifier.weight(1f).padding(start = TmDimens.space3, top = TmDimens.space2, bottom = TmDimens.space2)) {
                        Text(j.title, style = MaterialTheme.typography.bodyMedium, color = Tm.colors.text, maxLines = 1, overflow = TextOverflow.Ellipsis)
                        Text(
                            j.line(),
                            style = Tm.text.code,
                            color = if (j.errors > 0) Tm.colors.danger else Tm.colors.text2,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                    TextButton(onClick = {
                        scope.launch {
                            val body = JSONObject().put("jobs", JSONObject().put(j.id, JSONObject().put("paused", !j.paused)))
                            call("PUT", "/jobs", body.toString())?.let { t ->
                                runCatching { parseJobs(t) }.getOrNull()?.let { p -> info = p.copy(newSchemas = cur.newSchemas) }
                            }
                        }
                    }) { Text(if (j.paused) "Resume" else "Pause", color = Tm.colors.text) }
                }
            }
        }
    }
}
