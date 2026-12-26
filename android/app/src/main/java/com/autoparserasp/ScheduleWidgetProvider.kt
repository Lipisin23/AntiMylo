package com.autoparserasp

import android.app.PendingIntent
import android.appwidget.AppWidgetManager
import android.appwidget.AppWidgetProvider
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.view.View
import android.widget.RemoteViews
import kotlin.math.roundToInt

class ScheduleWidgetProvider : AppWidgetProvider() {

    override fun onUpdate(
        context: Context,
        appWidgetManager: AppWidgetManager,
        appWidgetIds: IntArray
    ) {
        for (widgetId in appWidgetIds) {
            updateWidget(context, appWidgetManager, widgetId)
        }
        val cached = ScheduleStorage.loadCanteenMenu(context)
        val todayIso = CanteenFetcher.todayIso()
        if (cached == null || cached.dateIso != todayIso || cached.sourceType == "unavailable") {
            CanteenWidgetRefreshJob.schedule(context.applicationContext)
        }
    }

    companion object {
        private val rowIds = intArrayOf(
            R.id.row_1, R.id.row_2, R.id.row_3, R.id.row_4,
            R.id.row_5, R.id.row_6, R.id.row_7, R.id.row_8, R.id.row_9
        )
        private val numIds = intArrayOf(
            R.id.num_1, R.id.num_2, R.id.num_3, R.id.num_4,
            R.id.num_5, R.id.num_6, R.id.num_7, R.id.num_8, R.id.num_9
        )
        private val subjIds = intArrayOf(
            R.id.subj_1, R.id.subj_2, R.id.subj_3, R.id.subj_4,
            R.id.subj_5, R.id.subj_6, R.id.subj_7, R.id.subj_8, R.id.subj_9
        )
        private val roomIds = intArrayOf(
            R.id.room_1, R.id.room_2, R.id.room_3, R.id.room_4,
            R.id.room_5, R.id.room_6, R.id.room_7, R.id.room_8, R.id.room_9
        )
        private val dishIds = intArrayOf(
            R.id.dish_1, R.id.dish_2, R.id.dish_3, R.id.dish_4
        )

        fun updateAllWidgets(context: Context) {
            val manager = AppWidgetManager.getInstance(context)
            val component = ComponentName(context, ScheduleWidgetProvider::class.java)
            val ids = manager.getAppWidgetIds(component)
            for (id in ids) {
                updateWidget(context, manager, id)
            }
        }

        private fun updateWidget(
            context: Context,
            appWidgetManager: AppWidgetManager,
            appWidgetId: Int
        ) {
            val views = RemoteViews(context.packageName, R.layout.widget_schedule)

            val launchIntent = Intent(context, MainActivity::class.java)
            val pendingIntent = PendingIntent.getActivity(
                context,
                0,
                launchIntent,
                PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
            )
            views.setOnClickPendingIntent(R.id.widget_root, pendingIntent)

            val selectedClass = ScheduleStorage.getSelectedClass(context)
            val page = ScheduleStorage.loadParsedPage(context)
            val extraParts = mutableListOf<String>()

            views.setTextViewText(R.id.widget_class_badge, selectedClass)

            if (page == null) {
                views.setTextViewText(R.id.widget_day_title, "Нет данных")
                views.setViewVisibility(R.id.widget_empty_hint, View.VISIBLE)
                views.setTextViewText(
                    R.id.widget_empty_hint,
                    "Нажмите, чтобы выбрать фото расписания"
                )
                for (id in rowIds) {
                    views.setViewVisibility(id, View.GONE)
                }
            } else {
                val wd = page.weekday ?: "День не определён"
                val dt = page.date?.let { " • $it" } ?: ""
                views.setTextViewText(R.id.widget_day_title, "$wd$dt")

                val matched = page.classes.firstOrNull { it.className == selectedClass }
                if (matched == null || matched.lessons.isEmpty()) {
                    views.setViewVisibility(R.id.widget_empty_hint, View.VISIBLE)
                    views.setTextViewText(
                        R.id.widget_empty_hint,
                        "Класс $selectedClass не найден на листе"
                    )
                    for (id in rowIds) {
                        views.setViewVisibility(id, View.GONE)
                    }
                } else {
                    views.setViewVisibility(R.id.widget_empty_hint, View.GONE)
                    for (i in rowIds.indices) {
                        if (i < matched.lessons.size) {
                            val l = matched.lessons[i]
                            views.setViewVisibility(rowIds[i], View.VISIBLE)
                            views.setTextViewText(numIds[i], "${l.number}.")
                            views.setTextViewText(subjIds[i], l.subject.ifBlank { "—" })
                            if (l.room.isBlank()) {
                                views.setViewVisibility(roomIds[i], View.GONE)
                            } else {
                                views.setViewVisibility(roomIds[i], View.VISIBLE)
                                views.setTextViewText(roomIds[i], l.room)
                            }
                        } else {
                            views.setViewVisibility(rowIds[i], View.GONE)
                        }
                    }
                    if (matched.lessons.size > rowIds.size) {
                        extraParts.add("+ ещё ${matched.lessons.size - rowIds.size} ур.")
                    }
                }
            }

            val todayIso = CanteenFetcher.todayIso()
            val canteen = ScheduleStorage.loadCanteenMenu(context)
            if (canteen == null || canteen.dateIso != todayIso) {
                views.setTextViewText(R.id.widget_canteen_kcal, "")
                views.setViewVisibility(R.id.widget_canteen_hint, View.VISIBLE)
                views.setTextViewText(
                    R.id.widget_canteen_hint,
                    if (canteen == null) "Откройте приложение для загрузки меню" else "Обновляем меню дня…"
                )
                for (id in dishIds) views.setViewVisibility(id, View.GONE)
            } else {
                views.setTextViewText(
                    R.id.widget_canteen_kcal,
                    if (canteen.totalKcal > 0f) "${canteen.totalKcal.roundToInt()} ккал" else ""
                )
                if (canteen.dishes.isEmpty()) {
                    views.setViewVisibility(R.id.widget_canteen_hint, View.VISIBLE)
                    views.setTextViewText(R.id.widget_canteen_hint, canteen.sourceDetail)
                    for (id in dishIds) views.setViewVisibility(id, View.GONE)
                } else {
                    views.setViewVisibility(R.id.widget_canteen_hint, View.GONE)
                    for (i in dishIds.indices) {
                        if (i < canteen.dishes.size) {
                            views.setViewVisibility(dishIds[i], View.VISIBLE)
                            views.setTextViewText(dishIds[i], "• ${canteen.dishes[i].name}")
                        } else {
                            views.setViewVisibility(dishIds[i], View.GONE)
                        }
                    }
                    if (canteen.dishes.size > dishIds.size) {
                        extraParts.add("+ ещё ${canteen.dishes.size - dishIds.size} блюд(а)")
                    }
                }
            }

            if (extraParts.isEmpty()) {
                views.setViewVisibility(R.id.widget_more_hint, View.GONE)
            } else {
                views.setViewVisibility(R.id.widget_more_hint, View.VISIBLE)
                views.setTextViewText(R.id.widget_more_hint, extraParts.joinToString(" • "))
            }

            appWidgetManager.updateAppWidget(appWidgetId, views)
        }
    }
}
