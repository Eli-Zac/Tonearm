package app.tonearm

import uniffi.tonearm_android.goneCover
import android.graphics.Bitmap
import coil3.intercept.Interceptor
import coil3.request.ImageResult
import coil3.request.transformations
import coil3.size.Size
import coil3.transform.Transformation
import uniffi.tonearm_android.frameBars

/** The picture from `source` without the black bars of a YouTube 4:3 frame,
 *  by the core's rule. Every cover drawn goes through this. */
fun trimFrame(source: String, picture: Bitmap): Bitmap {
    val bars = frameBars(source, picture.width.toUInt(), picture.height.toUInt()).toInt()
    return if (bars == 0) picture else Bitmap.createBitmap(picture, 0, bars, picture.width, picture.height - 2 * bars)
}

/** A cover that went with its removed download comes from the web. */
class GoneCovers : Interceptor {
    override suspend fun intercept(chain: Interceptor.Chain): ImageResult {
        val source = chain.request.data as? String
        val web = source?.takeIf { it.startsWith("file:") }?.let(::goneCover) ?: return chain.proceed()
        return chain.withRequest(chain.request.newBuilder().data(web).build()).proceed()
    }
}

/** `trimFrame` on everything Coil loads from a video frame's link. */
class TrimFrames : Interceptor {
    override suspend fun intercept(chain: Interceptor.Chain): ImageResult {
        val source = chain.request.data.toString()
        // Only those links: a transformation costs the fast bitmap.
        if (!source.contains("ytimg.com/vi")) return chain.proceed()
        val trim = object : Transformation() {
            override val cacheKey = "trim-frame"
            override suspend fun transform(input: Bitmap, size: Size): Bitmap = trimFrame(source, input)
        }
        return chain.withRequest(chain.request.newBuilder().transformations(trim).build()).proceed()
    }
}
