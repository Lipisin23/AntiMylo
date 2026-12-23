package com.autoparserasp

import android.app.Activity
import android.app.Dialog
import android.appwidget.AppWidgetManager
import android.content.ClipboardManager
import android.content.ComponentName
import android.content.Intent
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Color
import android.graphics.Outline
import android.graphics.Typeface
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.provider.OpenableColumns
import android.text.Editable
import android.text.TextWatcher
import android.util.TypedValue
import android.view.Gravity
import android.view.View
import android.view.ViewOutlineProvider
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputMethodManager
import android.widget.Button
import android.widget.EditText
import android.widget.HorizontalScrollView
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.Switch
import android.widget.TextView
import android.widget.Toast
import org.json.JSONObject
import java.io.File
import java.io.FileOutputStream
import java.util.Locale
import java.util.concurrent.Executors

class MainActivity : Activity() {

    private val executor = Executors.newSingleThreadExecutor()
    private var currentImagePath: String? = null
    private var currentFileTitle: String = "Фото"
    private var currentPage: ParsedSchedulePage? = null
    private var isBusy: Boolean = false
    private var ignoreTextChange: Boolean = false

    private lateinit var ivPreview: ImageView
    private lateinit var metaCol: LinearLayout
    private lateinit var tvSelectedFile: TextView
    private lateinit var tvParseMeta: TextView
    private lateinit var btnViewPhoto: Button
    private lateinit var etClass: EditText
    private lateinit var swWeakMobile: Switch
    private lateinit var btnPickPhoto: Button
    private lateinit var btnPastePhoto: Button
    private lateinit var btnParse: Button
    private lateinit var btnPinWidget: Button
    private lateinit var progressRow: LinearLayout
    private lateinit var tvStatus: TextView
    private lateinit var tvDayBanner: TextView
    private lateinit var tvDatePill: TextView
    private lateinit var chipsScroll: HorizontalScrollView
    private lateinit var chipsContainer: LinearLayout
    private lateinit var tvResultTitle: TextView
    private lateinit var tvWidgetSync: TextView
    private lateinit var tvResultEmpty: TextView
    private lateinit var lessonsContainer: LinearLayout

    companion object {
        private const val REQ_PICK_IMAGE = 1001
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        setContentView(R.layout.activity_main)

        ivPreview = findViewById(R.id.iv_preview)
        metaCol = findViewById(R.id.meta_col)
        tvSelectedFile = findViewById(R.id.tv_selected_file)
        tvParseMeta = findViewById(R.id.tv_parse_meta)
        btnViewPhoto = findViewById(R.id.btn_view_photo)
        etClass = findViewById(R.id.et_class)
        swWeakMobile = findViewById(R.id.sw_weak_mobile)
        btnPickPhoto = findViewById(R.id.btn_pick_photo)
        btnPastePhoto = findViewById(R.id.btn_paste_photo)
        btnParse = findViewById(R.id.btn_parse)
        btnPinWidget = findViewById(R.id.btn_pin_widget)
        progressRow = findViewById(R.id.progress_row)
        tvStatus = findViewById(R.id.tv_status)
        tvDayBanner = findViewById(R.id.tv_day_banner)
        tvDatePill = findViewById(R.id.tv_date_pill)
        chipsScroll = findViewById(R.id.chips_scroll)
        chipsContainer = findViewById(R.id.classes_chips_container)
        tvResultTitle = findViewById(R.id.tv_result_title)
        tvWidgetSync = findViewById(R.id.tv_widget_sync)
        tvResultEmpty = findViewById(R.id.tv_result_empty)
        lessonsContainer = findViewById(R.id.lessons_container)

        val previewRadiusPx = dp(10).toFloat()
        ivPreview.clipToOutline = true
        ivPreview.outlineProvider = object : ViewOutlineProvider() {
            override fun getOutline(view: View, outline: Outline) {
                outline.setRoundRect(0, 0, view.width, view.height, previewRadiusPx)
            }
        }

        val openViewerClick = View.OnClickListener {
            openImageViewer()
        }
        ivPreview.setOnClickListener(openViewerClick)
        btnViewPhoto.setOnClickListener(openViewerClick)

        ignoreTextChange = true
        etClass.setText(ScheduleStorage.getSelectedClass(this))
        ignoreTextChange = false

        etClass.addTextChangedListener(object : TextWatcher {
            override fun beforeTextChanged(s: CharSequence?, start: Int, count: Int, after: Int) {}
            override fun onTextChanged(s: CharSequence?, start: Int, before: Int, count: Int) {}
            override fun afterTextChanged(s: Editable?) {
                if (ignoreTextChange) return
                val normalized = normalizeSafe(s?.toString().orEmpty())
                if (normalized.isNotBlank()) {
                    ScheduleStorage.saveSelectedClass(this@MainActivity, normalized)
                    currentPage?.let { page ->
                        renderClassChips(page, normalized)
                        renderClassLessons(page, normalized)
                        ScheduleWidgetProvider.updateAllWidgets(this@MainActivity)
                    }
                }
            }
        })

        etClass.setOnEditorActionListener { v, actionId, _ ->
            if (actionId == EditorInfo.IME_ACTION_DONE) {
                val normalized = normalizeSafe(etClass.text.toString()).ifBlank { "7А" }
                setClassInputProgrammatic(normalized)
                ScheduleStorage.saveSelectedClass(this, normalized)
                currentPage?.let { page ->
                    renderClassChips(page, normalized)
                    renderClassLessons(page, normalized)
                    ScheduleWidgetProvider.updateAllWidgets(this)
                }
                val imm = getSystemService(INPUT_METHOD_SERVICE) as? InputMethodManager
                imm?.hideSoftInputFromWindow(v.windowToken, 0)
                v.clearFocus()
                true
            } else {
                false
            }
        }

        btnPickPhoto.setOnClickListener {
            if (isBusy) return@setOnClickListener
            val intent = Intent(Intent.ACTION_GET_CONTENT).apply {
                type = "image/*"
                addCategory(Intent.CATEGORY_OPENABLE)
            }
            startActivityForResult(Intent.createChooser(intent, "Выберите фото расписания"), REQ_PICK_IMAGE)
        }

        btnPastePhoto.setOnClickListener {
            if (isBusy) return@setOnClickListener
            pasteImageFromClipboard()
        }

        btnParse.setOnClickListener {
            if (isBusy) return@setOnClickListener
            startParse()
        }

        btnPinWidget.setOnClickListener {
            pinWidgetToHomeScreen()
        }

        ScheduleStorage.loadParsedPage(this)?.let { saved ->
            currentPage = saved
            renderPage(saved, null)
        }

        handleShareIntent(intent)
    }

    override fun onNewIntent(intent: Intent?) {
        super.onNewIntent(intent)
        if (intent != null) {
            handleShareIntent(intent)
        }
    }

    private fun handleShareIntent(intent: Intent) {
        if (intent.action == Intent.ACTION_SEND && intent.type?.startsWith("image/") == true) {
            @Suppress("DEPRECATION")
            val uri = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                intent.getParcelableExtra(Intent.EXTRA_STREAM, Uri::class.java)
            } else {
                intent.getParcelableExtra(Intent.EXTRA_STREAM)
            }
            if (uri != null) {
                loadImageFromUri(uri, resolveDisplayName(uri) ?: "Фото из Поделиться")
            }
        }
    }

    private fun pasteImageFromClipboard() {
        val clipboard = getSystemService(CLIPBOARD_SERVICE) as? ClipboardManager
        val clip = clipboard?.primaryClip
        if (clip == null || clip.itemCount == 0) {
            Toast.makeText(this, "Буфер обмена пуст", Toast.LENGTH_SHORT).show()
            return
        }

        for (i in 0 until clip.itemCount) {
            val item = clip.getItemAt(i)
            val uri = item.uri
            if (uri != null) {
                if (loadImageFromUri(uri, "Вставлено из буфера")) {
                    return
                }
            }
        }

        Toast.makeText(
            this,
            "В буфере нет изображения. Скопируйте фото/скриншот и нажмите «Вставить».",
            Toast.LENGTH_LONG
        ).show()
    }

    @Deprecated("Deprecated in Java")
    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        super.onActivityResult(requestCode, resultCode, data)
        if (requestCode == REQ_PICK_IMAGE && resultCode == RESULT_OK) {
            val uri: Uri = data?.data ?: return
            val name = resolveDisplayName(uri) ?: "Фото из галереи"
            loadImageFromUri(uri, name)
        }
    }

    private fun loadImageFromUri(uri: Uri, title: String): Boolean {
        return try {
            val outFile = File(cacheDir, "input_schedule.jpg")
            contentResolver.openInputStream(uri)?.use { input ->
                FileOutputStream(outFile).use { output ->
                    input.copyTo(output)
                }
            } ?: return false

            if (!outFile.exists() || outFile.length() == 0L) {
                return false
            }
            val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
            BitmapFactory.decodeFile(outFile.absolutePath, bounds)
            if (bounds.outWidth <= 0 || bounds.outHeight <= 0) {
                return false
            }

            currentImagePath = outFile.absolutePath
            currentFileTitle = title
            updatePreview(outFile, title, "Распознаём...")
            startParse()
            true
        } catch (e: Exception) {
            Toast.makeText(this, "Ошибка чтения фото: ${e.message}", Toast.LENGTH_LONG).show()
            false
        }
    }

    private fun resolveDisplayName(uri: Uri): String? {
        return try {
            contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { c ->
                if (c.moveToFirst()) c.getString(0) else null
            }
        } catch (_: Exception) {
            null
        }
    }

    private fun updatePreview(file: File, title: String, subtitle: String) {
        tvSelectedFile.text = title
        tvParseMeta.text = subtitle
        val bmp = decodeSampledBitmap(file.absolutePath, 240, 240)
        if (bmp != null) {
            ivPreview.setImageBitmap(bmp)
            ivPreview.visibility = View.VISIBLE
            btnViewPhoto.visibility = View.VISIBLE
            val lp = metaCol.layoutParams as LinearLayout.LayoutParams
            lp.marginStart = dp(12)
            metaCol.layoutParams = lp
        }
    }

    private fun openImageViewer() {
        val path = currentImagePath
        if (path == null || !File(path).exists()) {
            Toast.makeText(this, "Сначала выберите или вставьте фото", Toast.LENGTH_SHORT).show()
            return
        }
        val bmp = decodeSampledBitmap(path, 1600, 1600) ?: return
        val dialog = Dialog(this, android.R.style.Theme_Black_NoTitleBar_Fullscreen)
        dialog.setContentView(R.layout.image_viewer_dialog)
        dialog.findViewById<TextView>(R.id.tv_viewer_title).text = currentFileTitle
        dialog.findViewById<ImageView>(R.id.iv_viewer_full).setImageBitmap(bmp)
        dialog.findViewById<Button>(R.id.btn_close_viewer).setOnClickListener {
            dialog.dismiss()
        }
        dialog.findViewById<ImageView>(R.id.iv_viewer_full).setOnClickListener {
            dialog.dismiss()
        }
        dialog.show()
    }

    private fun decodeSampledBitmap(path: String, reqW: Int, reqH: Int): Bitmap? {
        val opts = BitmapFactory.Options().apply { inJustDecodeBounds = true }
        BitmapFactory.decodeFile(path, opts)
        var sample = 1
        while (opts.outWidth / sample > reqW * 2 || opts.outHeight / sample > reqH * 2) {
            sample *= 2
        }
        val decOpts = BitmapFactory.Options().apply { inSampleSize = sample }
        return BitmapFactory.decodeFile(path, decOpts)
    }

    private fun setUiBusy(busy: Boolean) {
        isBusy = busy
        val alpha = if (busy) 0.55f else 1.0f
        for (v in listOf(btnPickPhoto, btnPastePhoto, btnParse, swWeakMobile, etClass)) {
            v.isEnabled = !busy
            v.alpha = alpha
        }
        progressRow.visibility = if (busy) View.VISIBLE else View.GONE
    }

    private fun setClassInputProgrammatic(value: String) {
        ignoreTextChange = true
        etClass.setText(value)
        etClass.setSelection(value.length)
        ignoreTextChange = false
    }

    private fun normalizeSafe(raw: String): String {
        return try {
            NativeParser.normalizeClassName(raw)
        } catch (_: Throwable) {
            raw.trim().uppercase()
        }
    }

    private fun ensureModelsExtracted(): File {
        val modelsRoot = File(filesDir, "models")
        val filesToCopy = listOf(
            "models/det/inference.onnx",
            "models/det/inference.yml",
            "models/rec/inference.onnx",
            "models/rec/inference.yml"
        )
        for (rel in filesToCopy) {
            val target = File(filesDir, rel)
            if (!target.exists() || target.length() == 0L) {
                target.parentFile?.mkdirs()
                assets.open(rel).use { input ->
                    FileOutputStream(target).use { output ->
                        input.copyTo(output)
                    }
                }
            }
        }
        return modelsRoot
    }

    private fun startParse() {
        val imgPath = currentImagePath
        if (imgPath == null) {
            Toast.makeText(this, "Сначала выберите или вставьте фото", Toast.LENGTH_SHORT).show()
            return
        }

        val normalizedClass = normalizeSafe(etClass.text.toString()).ifBlank { "7А" }
        setClassInputProgrammatic(normalizedClass)
        ScheduleStorage.saveSelectedClass(this, normalizedClass)

        val weakMode = swWeakMobile.isChecked
        tvStatus.text = "Обрабатываем таблицу..."
        setUiBusy(true)

        val startNs = System.nanoTime()
        executor.execute {
            val resultStr = try {
                val modelsDir = ensureModelsExtracted()
                NativeParser.parseScheduleJson(modelsDir.absolutePath, imgPath, weakMode)
            } catch (t: Throwable) {
                JSONObject().put("ok", false).put("error", t.message ?: t.toString()).toString()
            }
            val elapsedSec = (System.nanoTime() - startNs) / 1_000_000_000.0

            runOnUiThread {
                setUiBusy(false)
                handleParseResponse(resultStr, normalizedClass, elapsedSec)
            }
        }
    }

    private fun handleParseResponse(jsonStr: String, selectedClass: String, elapsedSec: Double) {
        try {
            val root = JSONObject(jsonStr)
            if (!root.optBoolean("ok", false)) {
                val err = root.optString("error", "Неизвестная ошибка OCR")
                tvParseMeta.text = "Ошибка распознавания"
                tvDayBanner.text = "Ошибка: $err"
                tvDatePill.visibility = View.GONE
                return
            }
            val pageObj = root.getJSONObject("page")
            val pageJson = pageObj.toString()
            ScheduleStorage.saveParsedPage(this, pageJson, selectedClass)
            ScheduleWidgetProvider.updateAllWidgets(this)

            val parsed = ScheduleStorage.parsePageFromJson(pageJson) ?: return
            currentPage = parsed
            renderPage(parsed, elapsedSec)
        } catch (e: Exception) {
            tvParseMeta.text = "Ошибка разбора"
            tvDayBanner.text = "Ошибка ответа: ${e.message}"
        }
    }

    private fun renderPage(page: ParsedSchedulePage, elapsedSec: Double?) {
        val wd = page.weekday ?: "День не определён"
        tvDayBanner.text = wd
        if (!page.date.isNullOrBlank()) {
            tvDatePill.text = page.date
            tvDatePill.visibility = View.VISIBLE
        } else {
            tvDatePill.visibility = View.GONE
        }

        if (elapsedSec != null) {
            tvParseMeta.text = String.format(
                Locale.US,
                "Готово за %.2f с • классов: %d",
                elapsedSec,
                page.classes.size
            )
        }

        val selected = normalizeSafe(etClass.text.toString()).ifBlank { "7А" }
        renderClassChips(page, selected)
        renderClassLessons(page, selected)
    }

    private fun renderClassChips(page: ParsedSchedulePage, selected: String) {
        chipsContainer.removeAllViews()
        if (page.classes.isEmpty()) {
            chipsScroll.visibility = View.GONE
            return
        }
        chipsScroll.visibility = View.VISIBLE

        for ((idx, cls) in page.classes.withIndex()) {
            val active = cls.className == selected
            val chip = TextView(this).apply {
                text = cls.className
                setTextSize(TypedValue.COMPLEX_UNIT_SP, 13f)
                setTypeface(null, Typeface.BOLD)
                gravity = Gravity.CENTER
                isClickable = true
                isFocusable = true
                setBackgroundResource(if (active) R.drawable.chip_active_bg else R.drawable.chip_inactive_bg)
                setTextColor(Color.parseColor(if (active) "#FFFFFF" else "#CBD5E1"))
                setPadding(dp(16), dp(8), dp(16), dp(8))
                val lp = LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.WRAP_CONTENT,
                    dp(36)
                )
                if (idx > 0) lp.marginStart = dp(8)
                layoutParams = lp
                setOnClickListener {
                    if (isBusy) return@setOnClickListener
                    setClassInputProgrammatic(cls.className)
                    ScheduleStorage.saveSelectedClass(this@MainActivity, cls.className)
                    ScheduleWidgetProvider.updateAllWidgets(this@MainActivity)
                    renderClassChips(page, cls.className)
                    renderClassLessons(page, cls.className)
                }
            }
            chipsContainer.addView(chip)
        }
    }

    private fun renderClassLessons(page: ParsedSchedulePage, selectedClass: String) {
        lessonsContainer.removeAllViews()
        val cls = page.classes.firstOrNull { it.className == selectedClass }
        if (cls == null) {
            tvResultTitle.text = "Класс «$selectedClass»"
            tvWidgetSync.visibility = View.GONE
            tvResultEmpty.visibility = View.VISIBLE
            tvResultEmpty.text = "Класс «$selectedClass» не найден на листе. Выберите класс из списка выше."
            return
        }
        if (cls.lessons.isEmpty()) {
            tvResultTitle.text = "${cls.className} класс"
            tvWidgetSync.visibility = View.GONE
            tvResultEmpty.visibility = View.VISIBLE
            tvResultEmpty.text = "Для ${cls.className} уроков не найдено."
            return
        }

        tvResultTitle.text = "${cls.className} класс • ${cls.lessons.size} ур."
        tvWidgetSync.visibility = View.VISIBLE
        tvResultEmpty.visibility = View.GONE

        for ((idx, l) in cls.lessons.withIndex()) {
            val row = LinearLayout(this).apply {
                orientation = LinearLayout.HORIZONTAL
                gravity = Gravity.CENTER_VERTICAL
                setBackgroundResource(R.drawable.row_item_bg)
                setPadding(dp(12), dp(10), dp(12), dp(10))
                val lp = LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.MATCH_PARENT,
                    LinearLayout.LayoutParams.WRAP_CONTENT
                )
                if (idx > 0) lp.topMargin = dp(6)
                layoutParams = lp
            }

            val numView = TextView(this).apply {
                text = l.number.toString()
                setBackgroundResource(R.drawable.badge_num_bg)
                setTextColor(Color.parseColor("#60A5FA"))
                setTextSize(TypedValue.COMPLEX_UNIT_SP, 13f)
                setTypeface(null, Typeface.BOLD)
                gravity = Gravity.CENTER
                layoutParams = LinearLayout.LayoutParams(dp(28), dp(28))
            }

            val subjView = TextView(this).apply {
                text = l.subject.ifBlank { "—" }
                setTextColor(Color.parseColor("#F3F4F6"))
                setTextSize(TypedValue.COMPLEX_UNIT_SP, 14.5f)
                setTypeface(null, Typeface.BOLD)
                maxLines = 2
                val lp = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f)
                lp.marginStart = dp(12)
                lp.marginEnd = dp(8)
                layoutParams = lp
            }

            row.addView(numView)
            row.addView(subjView)

            if (l.room.isNotBlank()) {
                val roomView = TextView(this).apply {
                    text = l.room
                    setBackgroundResource(R.drawable.badge_room_bg)
                    setTextColor(Color.parseColor("#34D399"))
                    setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
                    setTypeface(null, Typeface.BOLD)
                    setPadding(dp(9), dp(4), dp(9), dp(4))
                }
                row.addView(roomView)
            }

            lessonsContainer.addView(row)
        }
    }

    private fun pinWidgetToHomeScreen() {
        val manager = getSystemService(AppWidgetManager::class.java)
        val provider = ComponentName(this, ScheduleWidgetProvider::class.java)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O && manager.isRequestPinAppWidgetSupported) {
            val ok = manager.requestPinAppWidget(provider, null, null)
            if (!ok) {
                Toast.makeText(
                    this,
                    "Добавьте виджет вручную: зажмите рабочий стол → Виджеты → «АнтиМыло»",
                    Toast.LENGTH_LONG
                ).show()
            }
        } else {
            Toast.makeText(
                this,
                "Откройте рабочий стол → Виджеты → «АнтиМыло»",
                Toast.LENGTH_LONG
            ).show()
        }
    }

    private fun dp(v: Int): Int {
        return TypedValue.applyDimension(
            TypedValue.COMPLEX_UNIT_DIP,
            v.toFloat(),
            resources.displayMetrics
        ).toInt()
    }
}
