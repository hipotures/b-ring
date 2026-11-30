package io.github.hipotures.bring.settings

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import io.github.hipotures.bring.bring
import io.github.hipotures.bring.ffi.RingInfo
import io.github.hipotures.bring.ffi.RingOverview
import io.github.hipotures.bring.ffi.coreVersion
import io.github.hipotures.bring.formatWhen
import io.github.hipotures.bring.ui.Group
import io.github.hipotures.bring.ui.Panel
import io.github.hipotures.bring.ui.PlateMark
import io.github.hipotures.bring.ui.SharpButton
import io.github.hipotures.bring.ui.StatusPlate
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.async
import kotlinx.coroutines.awaitAll
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.withContext
import themechanics.compose.Tm
import themechanics.compose.TmDimens

/**
 * Every Ring this device is paired with: where it is, whether it answers, its bringd version
 * (and whether it is older than this app), and its devices. Each Ring is asked when the panel
 * opens and on "Check again".
 */
@Composable
fun RingsPanel(rings: List<RingInfo>, demo: Boolean) {
    val context = LocalContext.current
    val seen = remember { mutableStateMapOf<String, RingOverview?>() }
    var round by remember { mutableIntStateOf(0) }
    LaunchedEffect(rings.map { it.ringId }, round, demo) {
        if (demo) return@LaunchedEffect
        rings.forEach { seen[it.ringId] = null }
        coroutineScope {
            rings.map { r ->
                async(Dispatchers.IO) {
                    val o = runCatching { context.bring.moon.ringOverviewFor(r.ringId) }.getOrNull()
                    withContext(Dispatchers.Main) { seen[r.ringId] = o }
                }
            }.awaitAll()
        }
    }
    Panel(
        title = "Rings",
        trailing = { if (!demo) SharpButton("Check again", onClick = { round++ }) },
    ) {
        Text(
            "The Rings this device is paired with. This app is ${coreVersion()}.",
            style = MaterialTheme.typography.bodySmall,
            color = Tm.colors.text2,
        )
        if (demo) {
            Text("Demo mode: sample Rings only.", style = MaterialTheme.typography.bodyMedium)
        }
        rings.forEach { r -> RingCard(r, seen[r.ringId], asked = !demo && seen.containsKey(r.ringId)) }
    }
}

@Composable
private fun RingCard(r: RingInfo, o: RingOverview?, asked: Boolean) {
    val c = Tm.colors
    Group(title = r.name) {
        Column(Modifier.padding(TmDimens.cellPadX), verticalArrangement = Arrangement.spacedBy(TmDimens.space1)) {
            Row(
                Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(TmDimens.space2),
            ) {
                when {
                    !asked -> {}
                    o == null -> StatusPlate("Asking…", PlateMark.PENDING, small = true)
                    !o.reachable -> StatusPlate("Not reachable", PlateMark.ERROR, small = true)
                    o.outdated -> StatusPlate("Update bringd", PlateMark.WARNING, small = true)
                    else -> StatusPlate("Up to date", PlateMark.COMPLETE, small = true)
                }
                o?.version?.let { Text("bringd $it", style = Tm.text.code, color = c.text2) }
            }
            Text("LAN ${r.lanUrl}", style = Tm.text.code, color = c.text2)
            r.wanUrl?.let { Text("WAN $it", style = Tm.text.code, color = c.text2) }
            Text(
                "This device: ${r.deviceSlug}" + (o?.let { " · ${it.filesOnRing} files on the Ring" } ?: ""),
                style = MaterialTheme.typography.bodySmall,
                color = c.text2,
            )
            if (o != null && o.outdated) {
                Text(
                    "Older than this app: new things (the Trash, this list of devices) may be missing. " +
                        "On the Ring's computer run ./dist/update-ring.sh --pull",
                    style = MaterialTheme.typography.bodySmall,
                    color = c.text,
                )
            }
            o?.error?.let { Text(it, style = MaterialTheme.typography.bodySmall, color = c.danger) }
            if (o != null && o.devices.isNotEmpty()) {
                Text("Devices", style = MaterialTheme.typography.labelMedium, color = c.text2)
                o.devices.forEach { d ->
                    Text(
                        buildString {
                            append(d.name)
                            if (d.you) append(" (this device)")
                            append(" · ")
                            append(d.lastSeenAt?.let { "seen ${formatWhen(it * 1000)}" } ?: "never seen")
                        },
                        style = MaterialTheme.typography.bodySmall,
                        color = c.text,
                    )
                }
            }
        }
    }
}
