package com.autoparserasp

import android.content.Context
import org.json.JSONArray
import org.json.JSONObject

data class LessonItem(
    val number: Int,
    val subject: String,
    val room: String
)

data class ClassItem(
    val className: String,
    val lessons: List<LessonItem>
)

data class ParsedSchedulePage(
    val weekday: String?,
    val date: String?,
    val classes: List<ClassItem>
)

object ScheduleStorage {
    private const val PREFS_NAME = "autoparserasp_prefs"
    private const val KEY_PAGE_JSON = "parsed_page_json"
    private const val KEY_SELECTED_CLASS = "selected_class"

    fun saveParsedPage(context: Context, pageJson: String, selectedClass: String) {
        context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
            .edit()
            .putString(KEY_PAGE_JSON, pageJson)
            .putString(KEY_SELECTED_CLASS, selectedClass)
            .apply()
    }

    fun saveSelectedClass(context: Context, selectedClass: String) {
        context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
            .edit()
            .putString(KEY_SELECTED_CLASS, selectedClass)
            .apply()
    }

    fun getSelectedClass(context: Context): String {
        return context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
            .getString(KEY_SELECTED_CLASS, "7А") ?: "7А"
    }

    fun loadParsedPage(context: Context): ParsedSchedulePage? {
        val raw = context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
            .getString(KEY_PAGE_JSON, null) ?: return null
        return parsePageFromJson(raw)
    }

    fun parsePageFromJson(raw: String): ParsedSchedulePage? {
        return try {
            val obj = JSONObject(raw)
            val weekday = if (obj.isNull("weekday")) null else obj.optString("weekday")
            val date = if (obj.isNull("date")) null else obj.optString("date")
            val arr = obj.optJSONArray("classes") ?: JSONArray()
            val classes = mutableListOf<ClassItem>()
            for (i in 0 until arr.length()) {
                val cObj = arr.getJSONObject(i)
                val cName = cObj.getString("class_name")
                val lArr = cObj.optJSONArray("lessons") ?: JSONArray()
                val lessons = mutableListOf<LessonItem>()
                for (j in 0 until lArr.length()) {
                    val lObj = lArr.getJSONObject(j)
                    lessons.add(
                        LessonItem(
                            number = lObj.optInt("number", j + 1),
                            subject = lObj.optString("subject", ""),
                            room = lObj.optString("room", "")
                        )
                    )
                }
                classes.add(ClassItem(cName, lessons))
            }
            ParsedSchedulePage(weekday, date, classes)
        } catch (_: Exception) {
            null
        }
    }
}
