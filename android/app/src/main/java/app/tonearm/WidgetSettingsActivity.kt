package app.tonearm

import android.app.Activity
import android.appwidget.AppWidgetManager
import android.content.Intent
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Text
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.media3.common.util.UnstableApi

/**
 * The Now playing widget's settings, opened from the launcher's Customize
 * (or Settings) on the widget: which parts show over its cover. The cover
 * itself always does.
 */
@UnstableApi
class WidgetSettingsActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val id = intent?.extras?.getInt(AppWidgetManager.EXTRA_APPWIDGET_ID, AppWidgetManager.INVALID_APPWIDGET_ID)
            ?: AppWidgetManager.INVALID_APPWIDGET_ID
        if (id == AppWidgetManager.INVALID_APPWIDGET_ID) {
            finish()
            return
        }
        // Leaving any way keeps the widget, with what was set.
        setResult(Activity.RESULT_OK, Intent().putExtra(AppWidgetManager.EXTRA_APPWIDGET_ID, id))
        setContent {
            TonearmTheme {
                var parts by remember { mutableStateOf(WidgetParts.of(this, id)) }
                val change = { to: WidgetParts ->
                    parts = to
                    WidgetParts.save(this, id, to)
                    WidgetUpdater.refresh(this)
                }
                Box(Modifier.fillMaxSize().background(Tonearm.bg).safeDrawingPadding()) {
                    Column(
                        Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(horizontal = 16.dp),
                    ) {
                        Text(
                            "Now playing widget",
                            color = Tonearm.text,
                            fontSize = 28.sp,
                            fontWeight = FontWeight.Bold,
                            modifier = Modifier.padding(top = 24.dp, bottom = 6.dp),
                        )
                        Text(
                            "What shows over the album cover.",
                            color = Tonearm.dim,
                            fontSize = 15.sp,
                            modifier = Modifier.padding(bottom = 20.dp),
                        )
                        Card {
                            Column {
                                SwitchSetting("Song title and artist", parts.song, Modifier.padding(20.dp)) {
                                    change(parts.copy(song = it))
                                }
                                SettingsDivider()
                                SwitchSetting(
                                    "Playing on", parts.device, Modifier.padding(20.dp),
                                    subtitle = "The device the music plays on: this phone, or a Tonearm Connect or Cast device.",
                                ) { change(parts.copy(device = it)) }
                                SettingsDivider()
                                SwitchSetting("Progress bar", parts.progress, Modifier.padding(20.dp)) {
                                    change(parts.copy(progress = it))
                                }
                                SettingsDivider()
                                SwitchSetting("Control buttons", parts.controls, Modifier.padding(20.dp)) {
                                    change(parts.copy(controls = it))
                                }
                            }
                        }
                        Text(
                            "On a small widget, what doesn't fit is left out, the device first.",
                            color = Tonearm.dim,
                            fontSize = 13.sp,
                            modifier = Modifier.padding(start = 4.dp, top = 12.dp, bottom = 24.dp),
                        )
                        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.End) {
                            PillButton("Done", primary = true) { finish() }
                        }
                    }
                }
            }
        }
    }
}
