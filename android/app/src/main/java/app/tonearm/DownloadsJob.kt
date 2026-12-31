package app.tonearm

import android.app.job.JobInfo
import android.app.job.JobParameters
import android.app.job.JobScheduler
import android.app.job.JobService
import android.content.ComponentName
import android.content.Context
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import java.util.concurrent.TimeUnit

/**
 * Brings downloaded playlists and smart downloads up to date, and downloads
 * a new version of Tonearm, with the app closed: a few times a day Android runs it, on Wi-Fi and with battery to
 * spare. The core looks at each list once a day; what a run has no time to
 * finish, the next one goes on with.
 */
class DownloadsJob : JobService() {
    private var work: Job? = null

    override fun onStartJob(params: JobParameters): Boolean {
        Connection.start(applicationContext)
        work = CoroutineScope(Dispatchers.IO).launch {
            val core = tonearmCore
            Updater.fetchClosed(applicationContext)
            core.updateDownloads()
            while (core.downloadMarks().let { (it.busy.isNotEmpty() || it.finding > 0u) && it.waiting.isEmpty() }) delay(2000)
            jobFinished(params, false)
        }
        return true
    }

    override fun onStopJob(params: JobParameters): Boolean {
        work?.cancel()
        return true
    }

    companion object {
        private const val ID = 1

        fun schedule(context: Context) {
            val scheduler = context.getSystemService(JobScheduler::class.java)
            // Scheduled again, it would start its wait over.
            if (scheduler.getPendingJob(ID) != null) return
            scheduler.schedule(
                JobInfo.Builder(ID, ComponentName(context, DownloadsJob::class.java))
                    .setPeriodic(TimeUnit.HOURS.toMillis(6))
                    .setRequiredNetworkType(JobInfo.NETWORK_TYPE_UNMETERED)
                    .setRequiresBatteryNotLow(true)
                    .build(),
            )
        }
    }
}
