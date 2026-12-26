package com.autoparserasp

import android.app.job.JobInfo
import android.app.job.JobParameters
import android.app.job.JobScheduler
import android.app.job.JobService
import android.content.ComponentName
import android.content.Context
import java.util.concurrent.Executors

class CanteenWidgetRefreshJob : JobService() {

    private val executor = Executors.newSingleThreadExecutor()

    override fun onStartJob(params: JobParameters?): Boolean {
        val appCtx = applicationContext
        executor.execute {
            try {
                val todayIso = CanteenFetcher.todayIso()
                val fresh = CanteenFetcher.fetchForDate(appCtx, todayIso, forceRefresh = false)
                ScheduleStorage.saveCanteenMenu(appCtx, fresh)
                ScheduleWidgetProvider.updateAllWidgets(appCtx)
            } finally {
                jobFinished(params, false)
            }
        }
        return true
    }

    override fun onStopJob(params: JobParameters?): Boolean {
        executor.shutdownNow()
        return true
    }

    companion object {
        private const val JOB_ID = 7102

        fun schedule(context: Context) {
            val scheduler = context.getSystemService(Context.JOB_SCHEDULER_SERVICE) as? JobScheduler
                ?: return
            val component = ComponentName(context, CanteenWidgetRefreshJob::class.java)
            val info = JobInfo.Builder(JOB_ID, component)
                .setRequiredNetworkType(JobInfo.NETWORK_TYPE_ANY)
                .setOverrideDeadline(60_000L)
                .build()
            scheduler.schedule(info)
        }
    }
}
