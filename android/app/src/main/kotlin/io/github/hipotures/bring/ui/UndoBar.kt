package io.github.hipotures.bring.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.RectangleShape
import androidx.compose.ui.text.style.TextOverflow
import io.github.hipotures.bring.AppViewModel
import kotlinx.coroutines.delay
import themechanics.compose.Tm
import themechanics.compose.TmDimens
import themechanics.compose.tmHardShadow

/** How long Undo is offered. */
private const val UNDO_MS = 5_000L

/**
 * What was just done, with Undo, for a few seconds (like a mail app's "Undo"): an overlay
 * panel with a hard shadow at the bottom of the screen.
 */
@Composable
fun UndoBar(
    offer: AppViewModel.UndoOffer,
    onUndo: () -> Unit,
    onGone: () -> Unit,
    modifier: Modifier = Modifier,
) {
    LaunchedEffect(offer) {
        delay(UNDO_MS)
        onGone()
    }
    val c = Tm.colors
    Row(
        modifier
            .padding(TmDimens.panelPad)
            .padding(end = TmDimens.shadowOverlay, bottom = TmDimens.shadowOverlay)
            .tmHardShadow(c.shadowOverlay, TmDimens.shadowOverlay)
            .border(TmDimens.bw1, c.line1, RectangleShape)
            .background(c.chrome)
            .fillMaxWidth()
            .padding(start = TmDimens.regionPad, end = TmDimens.space2, top = TmDimens.space1, bottom = TmDimens.space1),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(TmDimens.space2),
    ) {
        Text(
            offer.text,
            style = MaterialTheme.typography.bodyMedium,
            color = c.text,
            maxLines = 2,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f),
        )
        if (offer.batch != null) SharpButton("Undo", onClick = onUndo)
    }
}
