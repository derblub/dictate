// Copyright (C) 2026 Daniel Kurdoghlian
// Pushing Pixels, Vienna <https://pushingpixels.at>
// SPDX-License-Identifier: GPL-3.0-or-later

package at.pushingpixels.dictate.testrecorder

import android.os.Build
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.dynamicDarkColorScheme
import androidx.compose.material3.dynamicLightColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp

@Composable
fun RecorderTheme(content: @Composable () -> Unit) {
    val dark = isSystemInDarkTheme()
    val context = LocalContext.current
    val colors =
        when {
            Build.VERSION.SDK_INT >= Build.VERSION_CODES.S ->
                if (dark) dynamicDarkColorScheme(context) else dynamicLightColorScheme(context)
            dark -> darkColorScheme()
            else -> lightColorScheme()
        }
    MaterialTheme(colorScheme = colors, content = content)
}

private fun clock(ms: Long): String {
    val seconds = ms / 1000
    return "%d:%02d".format(seconds / 60, seconds % 60)
}

@Composable
fun RecorderScreen(
    model: RecorderModel,
    onStartRecording: () -> Unit,
) {
    // Keep the screen on while the microphone is open.
    val view = LocalView.current
    val recording = model.phase == Phase.Recording
    DisposableEffect(recording) {
        view.keepScreenOn = recording
        onDispose { view.keepScreenOn = false }
    }

    Surface(modifier = Modifier.fillMaxSize(), color = MaterialTheme.colorScheme.background) {
        BoxWithConstraints(
            modifier = Modifier.fillMaxSize().safeDrawingPadding(),
            contentAlignment = Alignment.TopCenter,
        ) {
            val wide = maxWidth >= 600.dp
            Column(
                modifier =
                    Modifier
                        .widthIn(max = 720.dp)
                        .fillMaxWidth()
                        .verticalScroll(rememberScrollState())
                        .padding(horizontal = if (wide) 32.dp else 16.dp, vertical = 12.dp),
                verticalArrangement = Arrangement.spacedBy(14.dp),
            ) {
                Header(model)
                val sentence = model.current
                when {
                    sentence == null && model.loading -> Loading()
                    sentence == null && model.loadError != null -> LoadError(model)
                    sentence == null -> Text("Noch keine Sätze geladen.", style = MaterialTheme.typography.bodyLarge)
                    else -> SentencePage(model, sentence, wide, onStartRecording)
                }
            }
        }
    }

    if (model.showSettings) SettingsDialog(model)
}

@Composable
private fun Header(model: RecorderModel) {
    Row(verticalAlignment = Alignment.CenterVertically) {
        Text(
            "Testdiktate",
            style = MaterialTheme.typography.titleLarge,
            modifier = Modifier.weight(1f),
        )
        TextButton(onClick = { model.showSettings = true }, enabled = !model.busy) { Text("Einstellungen") }
    }
}

@Composable
private fun Loading() {
    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
        CircularProgressIndicator(modifier = Modifier.size(24.dp))
        Text("Lade die Sätze vom Empfänger …", style = MaterialTheme.typography.bodyLarge)
    }
}

@Composable
private fun LoadError(model: RecorderModel) {
    ErrorCard(model.loadError ?: "") {
        Button(onClick = model::load, enabled = !model.loading) { Text("Erneut versuchen") }
    }
}

@Composable
private fun ErrorCard(
    message: String,
    actions: @Composable () -> Unit,
) {
    Card(
        colors =
            CardDefaults.cardColors(
                containerColor = MaterialTheme.colorScheme.errorContainer,
                contentColor = MaterialTheme.colorScheme.onErrorContainer,
            ),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(modifier = Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
            Text(message, style = MaterialTheme.typography.bodyLarge)
            actions()
        }
    }
}

@Composable
private fun SentencePage(
    model: RecorderModel,
    sentence: Sentence,
    wide: Boolean,
    onStartRecording: () -> Unit,
) {
    val total = model.sentences.size
    Row(verticalAlignment = Alignment.Bottom) {
        Text(
            "Satz ${model.index + 1} von $total",
            style = MaterialTheme.typography.titleMedium,
            fontWeight = FontWeight.SemiBold,
            modifier = Modifier.weight(1f),
        )
        Text(
            "${model.recorded.size} von $total aufgenommen",
            style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
    }

    Card(
        modifier = Modifier.fillMaxWidth(),
        colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surfaceContainerHigh),
    ) {
        Column(modifier = Modifier.padding(20.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(
                sentence.text,
                style = if (wide) MaterialTheme.typography.headlineMedium else MaterialTheme.typography.headlineSmall,
            )
            if (sentence.id in model.recorded) {
                Text(
                    "Schon aufgenommen. Eine neue Aufnahme ersetzt die alte.",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.primary,
                )
            }
        }
    }

    Text(
        "Sprich so, wie du sonst diktierst, und sprich die Befehle mit: Komma, Punkt, Fragezeichen, Neuer Absatz.",
        style = MaterialTheme.typography.bodyMedium,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
    )

    RecordingArea(model, onStartRecording)

    model.notice?.let {
        Text(it, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.error)
    }

    Row(verticalAlignment = Alignment.CenterVertically) {
        TextButton(onClick = model::previous, enabled = !model.busy && model.index > 0) { Text("Zurück") }
        Spacer(Modifier.weight(1f))
        if (model.phase == Phase.Idle || model.phase is Phase.Failed) {
            TextButton(onClick = model::next, enabled = model.index < total - 1) { Text("Überspringen") }
        }
    }

    SentenceGrid(model)
}

@Composable
private fun RecordingArea(
    model: RecorderModel,
    onStartRecording: () -> Unit,
) {
    val bigButton = Modifier.fillMaxWidth().height(88.dp)
    when (val phase = model.phase) {
        Phase.Idle ->
            Button(onClick = onStartRecording, modifier = bigButton, shape = RoundedCornerShape(20.dp)) {
                Text("Aufnahme starten", style = MaterialTheme.typography.titleLarge)
            }

        Phase.Recording -> {
            Button(
                onClick = model::stopRecording,
                modifier = bigButton,
                shape = RoundedCornerShape(20.dp),
                colors =
                    ButtonDefaults.buttonColors(
                        containerColor = MaterialTheme.colorScheme.error,
                        contentColor = MaterialTheme.colorScheme.onError,
                    ),
            ) {
                Text("Aufnahme stoppen", style = MaterialTheme.typography.titleLarge)
            }
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                Box(
                    Modifier
                        .size(12.dp)
                        .background(MaterialTheme.colorScheme.error, RoundedCornerShape(6.dp)),
                )
                Text(clock(model.elapsedMs), style = MaterialTheme.typography.titleLarge)
                LinearProgressIndicator(
                    progress = { model.level },
                    modifier = Modifier.weight(1f).height(12.dp),
                    drawStopIndicator = {},
                )
            }
        }

        Phase.Uploading ->
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                CircularProgressIndicator(modifier = Modifier.size(24.dp))
                Text("Aufnahme (${clock(model.elapsedMs)}) wird gesendet …", style = MaterialTheme.typography.bodyLarge)
            }

        Phase.Uploaded -> {
            Text(
                "Gespeichert (${clock(model.elapsedMs)}).",
                style = MaterialTheme.typography.titleMedium,
                color = MaterialTheme.colorScheme.primary,
            )
            AfterStopButtons(model, showNext = true)
        }

        is Phase.Failed -> {
            ErrorCard("Senden fehlgeschlagen. ${phase.message}\nDie Aufnahme bleibt auf dem Gerät, bis sie gesendet ist.") {
                Button(onClick = model::upload) { Text("Erneut senden") }
            }
            AfterStopButtons(model, showNext = false)
        }
    }
}

@Composable
private fun AfterStopButtons(
    model: RecorderModel,
    showNext: Boolean,
) {
    Row(horizontalArrangement = Arrangement.spacedBy(10.dp), modifier = Modifier.fillMaxWidth()) {
        OutlinedButton(onClick = model::togglePlayback, enabled = model.hasTake, modifier = Modifier.weight(1f)) {
            Text(if (model.playing) "Stopp" else "Anhören")
        }
        OutlinedButton(onClick = model::again, modifier = Modifier.weight(1f)) { Text("Nochmal") }
        if (showNext) {
            Button(
                onClick = model::next,
                enabled = model.index < model.sentences.size - 1,
                modifier = Modifier.weight(1f),
            ) { Text("Weiter") }
        }
    }
    if (showNext && model.index == model.sentences.size - 1) {
        val open = model.sentences.count { it.id !in model.recorded }
        Text(
            if (open == 0) "Alle Sätze sind aufgenommen. Danke!" else "Letzter Satz. Offen sind noch $open.",
            style = MaterialTheme.typography.bodyMedium,
        )
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun SentenceGrid(model: RecorderModel) {
    Text("Sätze", style = MaterialTheme.typography.titleSmall)
    FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        model.sentences.forEachIndexed { i, sentence ->
            val done = sentence.id in model.recorded
            val currentOne = i == model.index
            val colors = MaterialTheme.colorScheme
            Box(
                contentAlignment = Alignment.Center,
                modifier =
                    Modifier
                        .size(44.dp)
                        .background(if (done) colors.primary else colors.surfaceContainerHighest, RoundedCornerShape(10.dp))
                        .border(
                            if (currentOne) BorderStroke(3.dp, colors.tertiary) else BorderStroke(0.dp, colors.outline.copy(alpha = 0f)),
                            RoundedCornerShape(10.dp),
                        ).clickable(enabled = !model.busy) { model.goTo(i) },
            ) {
                Text(
                    "${i + 1}",
                    color = if (done) colors.onPrimary else colors.onSurface,
                    fontWeight = if (currentOne) FontWeight.Bold else FontWeight.Normal,
                    textAlign = TextAlign.Center,
                )
            }
        }
    }
    Text(
        "Gefüllt: aufgenommen. Umrandet: aktueller Satz. Antippen springt zum Satz.",
        style = MaterialTheme.typography.bodySmall,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
    )
}

@Composable
private fun SettingsDialog(model: RecorderModel) {
    var text by remember { mutableStateOf(model.receiverUrl.ifEmpty { "https://" }) }
    var error by remember { mutableStateOf<String?>(null) }
    AlertDialog(
        onDismissRequest = { if (model.receiverUrl.isNotEmpty()) model.showSettings = false },
        title = { Text("Einstellungen") },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(
                    "Adresse des Empfängers auf dem Rechner (über Tailscale), nur https.",
                    style = MaterialTheme.typography.bodyMedium,
                )
                OutlinedTextField(
                    value = text,
                    onValueChange = {
                        text = it
                        error = null
                    },
                    label = { Text("Empfänger-Adresse") },
                    singleLine = true,
                    isError = error != null,
                    supportingText = error?.let { { Text(it) } },
                    keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Uri, autoCorrectEnabled = false),
                    modifier = Modifier.fillMaxWidth(),
                )
            }
        },
        confirmButton = {
            Button(onClick = { error = model.saveReceiverUrl(text) }) { Text("Speichern") }
        },
        dismissButton = {
            if (model.receiverUrl.isNotEmpty()) {
                TextButton(onClick = { model.showSettings = false }) { Text("Abbrechen") }
            }
        },
    )
}
