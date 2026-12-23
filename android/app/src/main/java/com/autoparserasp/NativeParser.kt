package com.autoparserasp

object NativeParser {
    init {
        System.loadLibrary("autoparserasp")
    }

    external fun parseScheduleJson(
        modelsDir: String,
        imagePath: String,
        weakMobile: Boolean
    ): String

    external fun normalizeClassName(rawClass: String): String
}
