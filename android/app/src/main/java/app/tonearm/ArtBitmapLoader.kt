package app.tonearm

import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.net.Uri
import androidx.media3.common.util.BitmapLoader
import androidx.media3.common.util.UnstableApi
import com.google.common.util.concurrent.ListenableFuture
import com.google.common.util.concurrent.ListeningExecutorService
import com.google.common.util.concurrent.MoreExecutors
import java.util.concurrent.Executors

/**
 * The picture the session carries for the song: the notification, the lock
 * screen and a Galaxy Watch all draw the bitmap, and a watch can't fetch a
 * link or call a content provider itself. This loads the cover through the
 * same cache the car's covers use, scaled down so it travels well.
 */
@UnstableApi
class ArtBitmapLoader(private val context: Context) : BitmapLoader {
    private val work: ListeningExecutorService =
        MoreExecutors.listeningDecorator(Executors.newFixedThreadPool(2))

    override fun supportsMimeType(mimeType: String): Boolean = mimeType.startsWith("image/")

    override fun decodeBitmap(data: ByteArray): ListenableFuture<Bitmap> =
        work.submit<Bitmap> { decode(data) }

    override fun loadBitmap(uri: Uri): ListenableFuture<Bitmap> = work.submit<Bitmap> {
        val source = ArtProvider.source(uri) ?: throw IllegalArgumentException("no cover")
        trimFrame(source, decode(ArtProvider.file(context, source).readBytes()))
    }

    /** Square-ish and at most [SIZE] pixels across: plenty for a watch face. */
    private fun decode(data: ByteArray): Bitmap {
        val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
        BitmapFactory.decodeByteArray(data, 0, data.size, bounds)
        var sample = 1
        while (bounds.outWidth / (sample * 2) >= SIZE && bounds.outHeight / (sample * 2) >= SIZE) sample *= 2
        val options = BitmapFactory.Options().apply { inSampleSize = sample }
        return BitmapFactory.decodeByteArray(data, 0, data.size, options)
            ?: throw IllegalArgumentException("not an image")
    }

    private companion object {
        const val SIZE = 512
    }
}
