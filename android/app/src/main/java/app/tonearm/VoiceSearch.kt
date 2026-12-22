package app.tonearm

import android.app.SearchManager
import android.content.Intent
import android.os.Bundle
import android.provider.MediaStore
import androidx.media3.common.MediaItem
import uniffi.tonearm_android.VoiceAsked

/** What "play X on Tonearm" asked for: from a car it comes as an item to
 *  play that names nothing but the words heard. Null for any other item. */
fun voiceAsked(items: List<MediaItem>): VoiceAsked? {
    val item = items.singleOrNull()?.takeIf { it.mediaId.isEmpty() } ?: return null
    val request = item.requestMetadata.takeIf { it.mediaUri == null } ?: return null
    return voiceAsked(request.searchQuery, request.extras)
}

/** The same, asked of the app itself. */
fun voiceAsked(intent: Intent): VoiceAsked? =
    if (intent.action != MediaStore.INTENT_ACTION_MEDIA_PLAY_FROM_SEARCH) null
    else voiceAsked(intent.getStringExtra(SearchManager.QUERY), intent.extras)

private fun voiceAsked(query: String?, extras: Bundle?): VoiceAsked {
    fun said(key: String) = extras?.getString(key).orEmpty()
    return VoiceAsked(
        query = query.orEmpty(),
        focus = said(MediaStore.EXTRA_MEDIA_FOCUS),
        title = said(MediaStore.EXTRA_MEDIA_TITLE),
        artist = said(MediaStore.EXTRA_MEDIA_ARTIST),
        album = said(MediaStore.EXTRA_MEDIA_ALBUM),
        genre = said(MediaStore.EXTRA_MEDIA_GENRE),
        playlist = said("android.intent.extra.playlist"),
    )
}
