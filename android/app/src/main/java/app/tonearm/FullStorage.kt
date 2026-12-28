package app.tonearm

import android.content.Context
import coil3.intercept.Interceptor
import coil3.request.CachePolicy
import coil3.request.ErrorResult
import coil3.request.ImageResult
import java.io.File
import java.io.IOException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

/** With the phone's storage full, a picture can't be kept, which would fail
 *  it: it is loaded again without keeping it. */
class FullStorage(private val context: Context) : Interceptor {
    override suspend fun intercept(chain: Interceptor.Chain): ImageResult {
        val result = chain.proceed()
        if (result !is ErrorResult || result.throwable !is IOException || !Connection.online || !full()) return result
        val unkept = chain.request.newBuilder().diskCachePolicy(CachePolicy.DISABLED).build()
        return chain.withRequest(unkept).proceed()
    }

    private suspend fun full() = withContext(Dispatchers.IO) {
        val probe = File(context.cacheDir, "room")
        val fits = runCatching { probe.writeBytes(ByteArray(16 * 1024)) }.isSuccess
        probe.delete()
        !fits
    }
}
